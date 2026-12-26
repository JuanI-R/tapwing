// Runs in the background, no console. Errors are shown in a dialog.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod beacon;
mod desktop;
mod discord;
mod games;
mod gate;
mod media;
mod picker;
mod procs;
mod secret;
mod settings;
mod spotify;
mod startup;
mod stats;
mod web;

use anyhow::{bail, Context, Result};
use discord::{session, state::State};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::{broadcast, mpsc, watch};

/// Short notices to show on the tablet.
pub type Notices = broadcast::Sender<String>;

const PORT: u16 = 3301;

/// Usage: tapwing [local]
/// With `local` it can only be reached from this PC.
/// If one is already running, opens its settings in the browser.
fn main() {
    if let Err(e) = run() {
        desktop::alert(&format!("{e:#}"));
        std::process::exit(1);
    }
}

#[tokio::main(flavor = "current_thread")]
async fn run() -> Result<()> {
    let host = match std::env::args().nth(1).as_deref() {
        None => "0.0.0.0",
        Some("local") => "127.0.0.1",
        Some(_) => bail!("usage: tapwing [local]"),
    };
    // Another port and data file let you try a build without closing the one in use.
    let port = std::env::var("TAPWING_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(PORT);
    // Port first: if Tapwing is already running, this one touches nothing.
    let listener = match tokio::net::TcpListener::bind((host, port)).await {
        Ok(l) => l,
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            desktop::open_url(&format!("http://localhost:{port}/pc"));
            return Ok(());
        }
        Err(e) => return Err(e).context(format!("could not use port {port}")),
    };

    let home = home()?;
    let config =
        std::env::var("TAPWING_CONFIG").map_or_else(|_| home.join("config.json"), PathBuf::from);
    let data = std::env::var("TAPWING_DATA");
    if data.is_err() && !home.join("settings.json").exists() {
        // First run: otherwise it would look like nothing happened.
        desktop::open_url(&format!("http://localhost:{port}/pc"));
    }
    let store = Arc::new(settings::Store::open(
        data.map_or_else(|_| home.join("settings.json"), PathBuf::from),
    )?);
    tokio::spawn(beacon::run(host, port, store.clone()));
    let gate = gate::Gate::default();
    let notices = broadcast::channel(16).0;

    let (discord_out, discord) = watch::channel(State::default());
    let (discord_tx, requests) = mpsc::channel(32);
    // Everything else works the same without Discord.
    tokio::spawn(session::supervise(session::Links {
        file: credentials(&config),
        out: discord_out,
        requests,
        store: store.clone(),
        gate: gate.clone(),
        notices: notices.clone(),
    }));

    let (stats_out, stats) = watch::channel(Default::default());
    stats::spawn(gate.clone(), stats_out);
    let (games_out, games) = watch::channel(Vec::new());
    games::spawn(gate.clone(), games_out);
    let (media_out, media) = watch::channel(None);
    let cover = media::Cover::default();
    let media_tx = media::spawn(gate.clone(), media_out, cover.clone(), notices.clone());
    let (mixer_out, mixer) = watch::channel(Default::default());
    let (levels_out, levels) = watch::channel(Default::default());
    let audio_tx = audio::spawn(gate.clone(), mixer_out, levels_out, notices.clone());

    println!("Tapwing is ready. On this PC: http://localhost:{port}/pc");
    let app = web::App {
        spotify: Arc::new(spotify::Spotify::new(store.clone(), port)?),
        store,
        gate,
        notices,
        discord,
        discord_tx,
        stats,
        games,
        media,
        media_tx,
        cover,
        mixer,
        levels,
        audio_tx,
        apk: apk(&home),
        pairing: Default::default(),
        windows: Default::default(),
        viewers: Default::default(),
        boot: settings::random_hex(8)?,
    };
    web::serve(listener, app).await
}

/// Where the data lives. Next to the program or further up, if it already exists;
/// otherwise the user's folder. The current folder is no good: Windows changes it.
fn home() -> Result<PathBuf> {
    let exe = std::env::current_exe().unwrap_or_default();
    let used = |d: &&Path| {
        d.join("settings.json").is_file() || credentials(&d.join("config.json")).is_some()
    };
    if let Some(d) = exe.ancestors().skip(1).find(used) {
        return Ok(d.into());
    }
    let base =
        std::env::var_os("LOCALAPPDATA").context("Windows did not say where to store data")?;
    let d = Path::new(&base).join("Tapwing");
    std::fs::create_dir_all(&d).with_context(|| format!("could not create {}", d.display()))?;
    Ok(d)
}

/// The tablet app: next to the program or next to the data.
fn apk(home: &Path) -> PathBuf {
    let beside = std::env::current_exe()
        .unwrap_or_default()
        .with_file_name("tapwing.apk");
    if beside.is_file() {
        beside
    } else {
        home.join("tapwing.apk")
    }
}

fn credentials(path: &Path) -> Option<discord::auth::Credentials> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}
