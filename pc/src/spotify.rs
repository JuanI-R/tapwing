//! Choose Spotify music from the tablet. The session stays on this PC only.
//!
//! Uses the PKCE flow: no password or secret key involved. Spotify grants
//! it for 6 months; after that it must be connected again.
use crate::{
    desktop,
    secret::{protect, unprotect},
    settings::{random_hex, SpotifyAccount, Store},
};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const SCOPES: &str = "playlist-read-private user-read-recently-played user-read-playback-state user-modify-playback-state";
const EXPIRED: &str = "The Spotify permission expired. Connect it again on the PC.";

pub struct Spotify {
    store: Arc<Store>,
    redirect: String,
    agent: ureq::Agent,
    pending: Mutex<Option<Pending>>,
    access: Mutex<Option<(String, Instant)>>,
}

struct Pending {
    client_id: String,
    state: String,
    verifier: String,
}

/// To test against a fake Spotify; release builds always use the real one.
fn base(real: &str) -> String {
    if cfg!(debug_assertions) {
        if let Ok(b) = std::env::var("TAPWING_SPOTIFY") {
            return b;
        }
    }
    real.into()
}

impl Spotify {
    pub fn new(store: Arc<Store>, port: u16) -> Result<Self> {
        Ok(Self {
            store,
            // Spotify accepts the address 127.0.0.1, but not "localhost".
            redirect: format!("http://127.0.0.1:{port}/pc/spotify"),
            agent: ureq::AgentBuilder::new()
                .tls_connector(Arc::new(native_tls::TlsConnector::new()?))
                .timeout(Duration::from_secs(10))
                .build(),
            pending: Mutex::default(),
            access: Mutex::default(),
        })
    }

    pub fn redirect(&self) -> &str {
        &self.redirect
    }

    /// Spotify address where the user accepts the permission.
    pub fn begin(&self, client_id: &str) -> Result<String> {
        if client_id.len() != 32 || !client_id.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("The Client ID is 32 letters and numbers. Copy it from the Spotify page.");
        }
        let p = Pending {
            client_id: client_id.into(),
            state: random_hex(16)?,
            verifier: random_hex(32)?,
        };
        let url = format!(
            "{}/authorize?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&code_challenge_method=S256&code_challenge={}",
            base("https://accounts.spotify.com"),
            p.client_id,
            escape(&self.redirect),
            escape(SCOPES),
            p.state,
            challenge(&p.verifier),
        );
        *self.pending.lock().unwrap() = Some(p);
        Ok(url)
    }

    /// Return from Spotify. `state` proves the request started here.
    pub fn finish(&self, code: &str, state: &str) -> Result<()> {
        let p = {
            let mut slot = self.pending.lock().unwrap();
            if slot.as_ref().is_none_or(|p| p.state != state) {
                bail!("That permission was not requested from here. Press Connect again.");
            }
            slot.take().context("no request")?
        };
        let v = self.token(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", &self.redirect),
            ("client_id", &p.client_id),
            ("code_verifier", &p.verifier),
        ])?;
        let refresh = v["refresh_token"]
            .as_str()
            .context("Spotify did not return the permission")?;
        let token = Some(protect(refresh)?);
        let mut access = self.access.lock().unwrap();
        self.store.update(|s| {
            s.spotify = SpotifyAccount {
                client_id: p.client_id,
                token,
            }
        })?;
        *access = read_access(&v);
        Ok(())
    }

    pub fn disconnect(&self) -> Result<()> {
        let mut access = self.access.lock().unwrap();
        *access = None;
        self.store.update(|s| s.spotify.token = None)
    }

    fn token(&self, form: &[(&str, &str)]) -> Result<Value> {
        let url = format!("{}/api/token", base("https://accounts.spotify.com"));
        match self.agent.post(&url).send_form(form) {
            Ok(r) => Ok(r.into_json()?),
            Err(ureq::Error::Status(_, r)) => {
                let v: Value = r.into_json().unwrap_or_default();
                match v["error"].as_str() {
                    Some("invalid_grant") => bail!(EXPIRED),
                    Some("invalid_client") => bail!("Spotify does not recognize that Client ID"),
                    _ => bail!("Spotify had a problem. Try again in a while."),
                }
            }
            Err(_) => bail!("Could not reach Spotify"),
        }
    }

    /// One-hour access; it renews itself.
    fn access(&self, renew: bool) -> Result<String> {
        let mut slot = self.access.lock().unwrap();
        if let Some((t, until)) = slot.as_ref() {
            if !renew && Instant::now() < *until {
                return Ok(t.clone());
            }
        }
        let account = self.store.get().spotify.clone();
        let saved = account
            .token
            .context("Spotify is not connected yet. On the PC, open localhost:3301/pc")?;
        let r = unprotect(&saved).context(EXPIRED).and_then(|t| {
            self.token(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", &t),
                ("client_id", &account.client_id),
            ])
        });
        let v = match r {
            Ok(v) => v,
            Err(e) => {
                if e.to_string() == EXPIRED {
                    self.store.update(|s| s.spotify.token = None)?;
                }
                return Err(e);
            }
        };
        // Sometimes it sends a new one and the old one stops working.
        if let Some(t) = v["refresh_token"].as_str() {
            let t = protect(t)?;
            self.store.update(|s| s.spotify.token = Some(t))?;
        }
        *slot = read_access(&v);
        slot.as_ref()
            .map(|s| s.0.clone())
            .context("Spotify did not return the permission")
    }

    fn call(
        &self,
        method: &str,
        path: &str,
        query: &[(&str, &str)],
        body: Option<Value>,
    ) -> Result<Value> {
        let url = format!("{}/v1/{path}", base("https://api.spotify.com"));
        for renew in [false, true] {
            let auth = format!("Bearer {}", self.access(renew)?);
            let mut r = self.agent.request(method, &url).set("Authorization", &auth);
            for (k, v) in query {
                r = r.query(k, v);
            }
            let r = match &body {
                Some(b) => r.send_json(b),
                None => r.call(),
            };
            match r {
                // Commands answer with nothing inside.
                Ok(r) => {
                    return Ok(serde_json::from_str(&r.into_string()?).unwrap_or(Value::Null))
                }
                Err(ureq::Error::Status(401, _)) if !renew => {}
                Err(ureq::Error::Status(403, _)) => bail!("Spotify did not allow it. Check that the account is Premium and the same one that created the app."),
                Err(ureq::Error::Status(429, _)) => bail!("Too many requests to Spotify. Wait a moment."),
                Err(ureq::Error::Status(c, _)) => bail!("Spotify could not do it (error {c})"),
                Err(_) => bail!("Could not reach Spotify"),
            }
        }
        bail!(EXPIRED)
    }

    /// The user's playlists and what played last.
    pub fn library(&self) -> Result<Value> {
        let lists = self.call("GET", "me/playlists", &[("limit", "50")], None)?;
        let recent = self.call("GET", "me/player/recently-played", &[("limit", "30")], None)?;
        let mut tracks: Vec<Value> = Vec::new();
        for i in items(&recent) {
            if let Some(t) = track(&i["track"]) {
                if !tracks.iter().any(|x| x["uri"] == t["uri"]) {
                    tracks.push(t);
                }
            }
        }
        tracks.truncate(12);
        Ok(json!({"lists": collections(&lists), "recent": tracks}))
    }

    pub fn search(&self, q: &str) -> Result<Value> {
        let v = self.call(
            "GET",
            "search",
            &[
                ("q", q),
                ("type", "track,artist,album,playlist"),
                ("limit", "6"),
            ],
            None,
        )?;
        let tracks: Vec<Value> = items(&v["tracks"]).iter().filter_map(track).collect();
        Ok(
            json!({"q": q, "tracks": tracks, "artists": collections(&v["artists"]),
                  "albums": collections(&v["albums"]), "lists": collections(&v["playlists"])}),
        )
    }

    /// Plays something on this PC's Spotify. `within` is the track's album, so it carries on.
    pub fn play(&self, uri: &str, within: Option<&str>) -> Result<()> {
        let body = body(uri, within).context("That cannot be played")?;
        let pc = std::env::var("COMPUTERNAME").unwrap_or_default();
        for n in 0..15 {
            let v = self.call("GET", "me/player/devices", &[], None)?;
            if let Some(id) = pick(&v, &pc) {
                self.call("PUT", "me/player/play", &[("device_id", &id)], Some(body))?;
                return Ok(());
            }
            // Closed: open it and wait for it to show up.
            if n == 0 && !desktop::spotify() {
                bail!("Spotify was not found on the PC");
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        bail!("Spotify is taking a while to open. Try again in a moment.")
    }
}

fn read_access(v: &Value) -> Option<(String, Instant)> {
    let secs = v["expires_in"].as_u64().unwrap_or(3600).saturating_sub(60);
    Some((
        v["access_token"].as_str()?.into(),
        Instant::now() + Duration::from_secs(secs),
    ))
}

fn items(v: &Value) -> &[Value] {
    v["items"].as_array().map_or(&[], Vec::as_slice)
}

/// The smallest image that still looks good on the tablet.
fn image(v: &Value) -> Option<&str> {
    let all = v.as_array()?;
    all.iter()
        .rev()
        .find(|i| i["width"].as_u64().is_some_and(|w| w >= 200))
        .or(all.first())?["url"]
        .as_str()
}

fn names(v: &Value) -> String {
    let all = v.as_array().into_iter().flatten();
    all.filter_map(|a| a["name"].as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn track(t: &Value) -> Option<Value> {
    Some(
        json!({"uri": t["uri"].as_str()?, "in": t["album"]["uri"], "name": t["name"],
                "by": names(&t["artists"]), "img": image(&t["album"]["images"])}),
    )
}

/// Playlists, albums and artists. Spotify sometimes sends gaps in the list.
fn collections(v: &Value) -> Vec<Value> {
    items(v)
        .iter()
        .filter_map(|c| {
            let by = c["owner"]["display_name"]
                .as_str()
                .map_or_else(|| names(&c["artists"]), Into::into);
            Some(json!({"uri": c["uri"].as_str()?, "name": c["name"], "by": by, "img": image(&c["images"])}))
        })
        .collect()
}

/// The computer with this name; otherwise any computer. Never a phone or speaker.
fn pick(v: &Value, pc: &str) -> Option<String> {
    let all: Vec<&Value> = v["devices"]
        .as_array()?
        .iter()
        .filter(|d| {
            d["id"].is_string()
                && d["is_restricted"] != true
                && d["type"]
                    .as_str()
                    .is_some_and(|t| t.eq_ignore_ascii_case("computer"))
        })
        .collect();
    let same = |d: &&&Value| {
        d["name"]
            .as_str()
            .is_some_and(|n| n.eq_ignore_ascii_case(pc))
    };
    let d = all.iter().find(same).or(all.first())?;
    d["id"].as_str().map(Into::into)
}

fn kind(uri: &str) -> Option<&str> {
    let (kind, id) = uri.strip_prefix("spotify:")?.split_once(':')?;
    let ok = id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric());
    ok.then_some(kind)
}

fn body(uri: &str, within: Option<&str>) -> Option<Value> {
    match kind(uri)? {
        "playlist" | "album" | "artist" => Some(json!({"context_uri": uri})),
        "track" => Some(match within.filter(|w| kind(w) == Some("album")) {
            Some(w) => json!({"context_uri": w, "offset": {"uri": uri}}),
            None => json!({"uris": [uri]}),
        }),
        _ => None,
    }
}

fn escape(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// URL-safe base64 SHA-256, without padding.
fn challenge(verifier: &str) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let hash = Sha256::digest(verifier.as_bytes());
    let mut out = String::new();
    for c in hash.chunks(3) {
        let n = c
            .iter()
            .chain([0, 0].iter())
            .take(3)
            .fold(0u32, |n, b| n << 8 | u32::from(*b));
        for i in 0..=c.len() {
            out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "spotify:playlist:37i9dQZF1DXcBWIGoYBM5M";
    const SONG: &str = "spotify:track:4iV5W9uYEdYUVa79Axb7Rh";
    const DISC: &str = "spotify:album:1ATL5GLyefJaxhQzSPVrLX";

    #[test]
    fn the_challenge_matches_the_standard() {
        // Example from RFC 7636.
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn plays_only_spotify_things() {
        assert_eq!(body(LIST, None).unwrap(), json!({"context_uri": LIST}));
        assert_eq!(body(SONG, None).unwrap(), json!({"uris": [SONG]}));
        assert_eq!(body(SONG, Some("x")).unwrap(), json!({"uris": [SONG]}));
        let inside = json!({"context_uri": DISC, "offset": {"uri": SONG}});
        assert_eq!(body(SONG, Some(DISC)).unwrap(), inside);
        for bad in ["", "spotify:track:../x", "https://x.com", "spotify:show:1"] {
            assert!(body(bad, None).is_none(), "{bad}");
        }
    }

    #[test]
    fn picks_this_pc_and_never_the_phone() {
        let d = |id: &str, name: &str, kind: &str| json!({"id": id, "name": name, "type": kind, "is_restricted": false});
        let phone = d("1", "PC", "Smartphone");
        let v = json!({"devices": [phone, d("2", "OTHER", "Computer"), d("3", "pc", "Computer")]});
        assert_eq!(pick(&v, "PC").unwrap(), "3");
        assert_eq!(pick(&v, "NONE").unwrap(), "2");
        assert!(pick(&json!({"devices": [d("1", "PC", "Smartphone")]}), "PC").is_none());
    }

    #[test]
    fn tolerates_gaps_and_missing_data() {
        let v = json!({"items": [null, {"uri": LIST, "name": "A", "owner": {"display_name": null}, "images": null}]});
        let c = collections(&v);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0]["by"], "");
        assert!(track(&Value::Null).is_none());
    }
}
