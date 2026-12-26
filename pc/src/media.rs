//! What is playing, through the Windows media controls.
use crate::{gate::Gate, Notices};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::{
    sync::{mpsc, Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::watch;
use windows::{
    Media::Control::{
        GlobalSystemMediaTransportControlsSession as Session,
        GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    },
    Storage::Streams::DataReader,
    Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED},
};

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Playing {
    pub app: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub position: u32,
    pub duration: u32,
    /// Changes when the cover changes; 0 if there is none.
    pub cover: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Command {
    PlayPause,
    Next,
    Previous,
    Seek { seconds: u32 },
}

/// Bytes of the current cover and its number.
pub type Cover = Arc<Mutex<(u64, Vec<u8>)>>;

const MAX_COVER: u64 = 8 * 1024 * 1024;

pub fn spawn(
    gate: Gate,
    out: watch::Sender<Option<Playing>>,
    cover: Cover,
    notices: Notices,
) -> mpsc::Sender<Command> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let mut manager: Option<Manager> = None;
        let mut track = String::new();
        gate.wait();
        loop {
            if manager.is_none() {
                manager = Manager::RequestAsync().and_then(|r| r.join()).ok();
            }
            let session = manager.as_ref().and_then(best);
            let now = session
                .as_ref()
                .and_then(|s| read(s, &mut track, &cover).ok())
                .filter(|p| !p.title.is_empty());
            out.send_if_modified(|old| {
                let changed = *old != now;
                if changed {
                    old.clone_from(&now);
                }
                changed
            });
            // A tap is handled at once; otherwise it checks once a second.
            match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(c) => {
                    if let Some(s) = &session {
                        match run(s, c) {
                            Ok(true) => {}
                            Ok(false) => {
                                drop(notices.send("That program did not accept the request".into()))
                            }
                            Err(e) => drop(notices.send(format!("Music: {e}"))),
                        }
                    }
                    std::thread::sleep(Duration::from_millis(150));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
            gate.wait();
        }
    });
    tx
}

/// Whatever is playing wins and, on a tie, Spotify.
fn rank(app: &str, playing: bool) -> u8 {
    u8::from(playing) * 2 + u8::from(app.to_lowercase().contains("spotify"))
}

fn playing(s: &Session) -> bool {
    s.GetPlaybackInfo()
        .and_then(|i| i.PlaybackStatus())
        .is_ok_and(|p| p == Status::Playing)
}

fn best(m: &Manager) -> Option<Session> {
    let all = m.GetSessions().ok()?;
    all.into_iter().max_by_key(|s| {
        rank(
            &s.SourceAppUserModelId()
                .unwrap_or_default()
                .to_string_lossy(),
            playing(s),
        )
    })
}

fn read(s: &Session, track: &mut String, cover: &Cover) -> Result<Playing> {
    let props = s.TryGetMediaPropertiesAsync()?.join()?;
    let time = s.GetTimelineProperties()?;
    let playing = playing(s);
    let secs = |t: i64| t as f64 / 1e7;
    let duration = secs(time.EndTime()?.duration - time.StartTime()?.duration).max(0.0);
    let position = advance(
        secs(time.Position()?.duration),
        secs(time.LastUpdatedTime()?.universal_time),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs_f64(),
        playing,
        duration,
    );
    let mut p = Playing {
        app: s.SourceAppUserModelId()?.to_string_lossy(),
        title: props.Title()?.to_string_lossy(),
        artist: props.Artist()?.to_string_lossy(),
        playing,
        position: position as u32,
        duration: duration as u32,
        cover: 0,
    };
    let key = format!("{}\n{}\n{}", p.app, p.title, p.artist);
    let mut current = cover.lock().unwrap();
    // The cover usually arrives a bit after the title: keep trying until it does.
    if key != *track || current.1.is_empty() {
        *track = key;
        let bytes = thumbnail(&props).unwrap_or_default();
        if bytes != current.1 {
            *current = (current.0 + 1, bytes);
        }
    }
    if !current.1.is_empty() {
        p.cover = current.0;
    }
    Ok(p)
}

/// Windows reports the position now and then; the rest is computed.
/// `updated` comes in seconds since 1601.
fn advance(position: f64, updated: f64, now_unix: f64, playing: bool, duration: f64) -> f64 {
    let passed = now_unix + 11_644_473_600.0 - updated;
    let p = if playing && updated > 0.0 && (0.0..86_400.0).contains(&passed) {
        position + passed
    } else {
        position
    };
    if duration > 0.0 {
        p.min(duration)
    } else {
        p
    }
}

fn thumbnail(
    props: &windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties,
) -> Result<Vec<u8>> {
    let stream = props.Thumbnail()?.OpenReadAsync()?.join()?;
    let size = stream.Size()?;
    if size > MAX_COVER {
        bail!("cover too large");
    }
    let reader = DataReader::CreateDataReader(&stream)?;
    let n = reader.LoadAsync(size as u32)?.join()?;
    let mut bytes = vec![0; n as usize];
    reader.ReadBytes(&mut bytes)?;
    Ok(bytes)
}

fn run(s: &Session, c: Command) -> Result<bool> {
    Ok(match c {
        Command::PlayPause => s.TryTogglePlayPauseAsync()?.join()?,
        Command::Next => s.TrySkipNextAsync()?.join()?,
        Command::Previous => s.TrySkipPreviousAsync()?.join()?,
        Command::Seek { seconds } => s
            .TryChangePlaybackPositionAsync(seconds as i64 * 10_000_000)?
            .join()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chooses_what_to_show() {
        assert!(rank("Spotify.exe", true) > rank("Brave", true));
        assert!(rank("Brave", true) > rank("SpotifyAB.SpotifyMusic", false));
        assert!(rank("SpotifyAB.SpotifyMusic", false) > rank("Brave", false));
    }

    #[test]
    fn computes_the_position() {
        let t0 = 11_644_473_600.0;
        assert_eq!(advance(10.0, t0 + 100.0, 105.0, true, 200.0), 15.0);
        assert_eq!(advance(10.0, t0 + 100.0, 105.0, false, 200.0), 10.0);
        assert_eq!(advance(198.0, t0 + 100.0, 105.0, true, 200.0), 200.0);
        assert_eq!(advance(10.0, 0.0, 105.0, true, 200.0), 10.0);
    }
}
