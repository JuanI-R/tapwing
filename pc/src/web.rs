//! Server for the tablet and settings page on the PC.
use crate::{
    audio, desktop,
    discord::{
        session::{Command as DiscordCommand, Request as DiscordRequest},
        state::State as Discord,
    },
    games::{self, Game},
    gate::Gate,
    media, picker,
    secret::protect,
    settings::{DiscordAccount, Favorite, OutputChoice, Pairing, Settings, Store, CODE_LIFE},
    spotify::Spotify,
    stats::Stats,
    Notices,
};
use anyhow::Result;
use axum::{
    body::Bytes,
    extract::{
        ws::{Message, WebSocket},
        ConnectInfo, DefaultBodyLimit, Path, Query, Request, State, WebSocketUpgrade,
    },
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc as std_mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, oneshot, watch};

pub struct App {
    pub store: Arc<Store>,
    pub spotify: Arc<Spotify>,
    pub gate: Gate,
    pub notices: Notices,
    pub discord: watch::Receiver<Discord>,
    pub discord_tx: mpsc::Sender<DiscordRequest>,
    pub stats: watch::Receiver<Stats>,
    pub games: watch::Receiver<Vec<Game>>,
    pub media: watch::Receiver<Option<media::Playing>>,
    pub media_tx: std_mpsc::Sender<media::Command>,
    pub cover: media::Cover,
    pub mixer: watch::Receiver<audio::Mixer>,
    pub levels: watch::Receiver<audio::Levels>,
    pub audio_tx: std_mpsc::Sender<audio::Command>,
    /// The tablet app, if it has been built.
    pub apk: PathBuf,
    pub pairing: Pairing,
    /// Last list sent to the tablet: only windows from here are accepted.
    pub windows: Mutex<Vec<desktop::Window>>,
    pub viewers: AtomicUsize,
    /// Different on every start.
    pub boot: String,
}

type Shared = State<Arc<App>>;

const COOKIE: &str = "tapwing";
const MAX_VIEWERS: usize = 8;

pub async fn serve(listener: tokio::net::TcpListener, app: App) -> Result<()> {
    let service = router(Arc::new(app)).into_make_service_with_connect_info::<SocketAddr>();
    Ok(axum::serve(listener, service).await?)
}

fn router(app: Arc<App>) -> Router {
    let tablet = Router::new()
        .route("/ws", get(socket))
        .route("/art/{id}/{kind}", get(art))
        .route("/cover/{n}", get(cover))
        .route("/window/{id}", get(window_image))
        .route_layer(middleware::from_fn_with_state(app.clone(), only_paired));
    let pc = Router::new()
        .route("/pc", get(|| page(include_str!("../web/pc.html"))))
        .route("/pc/state", get(pc_state))
        .route("/pc/servers", get(pc_guilds))
        .route("/pc/rooms/{guild}", get(pc_channels))
        .route("/pc/code", post(pc_code))
        .route("/pc/settings", post(pc_settings))
        .route("/pc/unpair", post(pc_unpair))
        .route("/pc/authorize", post(pc_authorize))
        .route("/pc/quit", post(pc_quit))
        .route("/pc/discord", post(pc_discord))
        .route("/pc/spotify", get(pc_spotify_back).post(pc_spotify))
        .route("/pc/spotify/disconnect", post(pc_spotify_off))
        .route("/pc/startup", post(pc_startup))
        .route_layer(middleware::from_fn(only_this_pc));
    Router::new()
        .route("/", get(home))
        .route("/pair", post(pair))
        .route("/app", get(apk))
        .route("/web/{file}", get(asset))
        .merge(tablet)
        .merge(pc)
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn(same_origin))
        .with_state(app)
}

// ---- Protections ----

/// Rejects requests from another web page open in a browser on the network.
async fn same_origin(req: Request, next: Next) -> Response {
    let h = req.headers();
    let text = |n: header::HeaderName| h.get(n).and_then(|v| v.to_str().ok());
    let host = text(header::HOST).unwrap_or("");
    let is_ws = h.contains_key(header::UPGRADE);
    let safe = matches!(*req.method(), Method::GET | Method::HEAD) && !is_ws;
    let origin_ok = match text(header::ORIGIN) {
        Some(o) => o.strip_prefix("http://") == Some(host),
        None => safe && !h.contains_key(header::ORIGIN),
    };
    if !known_host(host) || !origin_ok {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut r = next.run(req).await;
    let h = r.headers_mut();
    let csp = "default-src 'self'; img-src 'self' https://cdn.discordapp.com https://*.scdn.co https://*.spotifycdn.com data:; \
               style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'";
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(csp),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    r
}

/// Only by IP or localhost: a foreign domain pointing at this PC will not do.
fn known_host(host: &str) -> bool {
    let name = match host.rsplit_once(':') {
        Some((n, port)) if port.bytes().all(|b| b.is_ascii_digit()) => n,
        _ => host,
    };
    name == "localhost" || name.trim_matches(['[', ']']).parse::<IpAddr>().is_ok()
}

#[derive(Deserialize)]
struct Startup {
    on: bool,
}

async fn pc_startup(Json(s): Json<Startup>) -> Response {
    match crate::startup::set(s.on) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

/// With no window, Tapwing is closed from its settings.
async fn pc_quit() -> StatusCode {
    tokio::spawn(async {
        // A moment for the answer to reach the browser.
        tokio::time::sleep(Duration::from_millis(300)).await;
        std::process::exit(0);
    });
    StatusCode::NO_CONTENT
}

async fn only_this_pc(
    ConnectInfo(from): ConnectInfo<SocketAddr>,
    req: Request,
    next: Next,
) -> Response {
    if from.ip().to_canonical().is_loopback() {
        next.run(req).await
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

async fn only_paired(State(app): Shared, req: Request, next: Next) -> Response {
    match device(&app, req.headers()) {
        Some(_) => next.run(req).await,
        None => StatusCode::UNAUTHORIZED.into_response(),
    }
}

fn token(h: &HeaderMap) -> Option<&str> {
    h.get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('='))
}

fn device(app: &App, h: &HeaderMap) -> Option<String> {
    app.store.device(token(h)?)
}

fn set_cookie(r: &mut Response, token: &str) {
    // 400 days is the most browsers accept; it renews on each visit.
    let c = format!("{COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age=34560000");
    if let Ok(v) = HeaderValue::from_str(&c) {
        r.headers_mut().insert(header::SET_COOKIE, v);
    }
}

// ---- Pages ----

async fn page(html: &'static str) -> Response {
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], html).into_response()
}

async fn home(State(app): Shared, h: HeaderMap) -> Response {
    if device(&app, &h).is_none() {
        return page(include_str!("../web/pair.html")).await;
    }
    let mut r = page(include_str!("../web/index.html")).await;
    set_cookie(&mut r, token(&h).unwrap_or_default());
    r
}

async fn asset(Path(file): Path<String>) -> Response {
    let (kind, body): (&str, &'static [u8]) = match file.as_str() {
        "app.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("../web/app.js"),
        ),
        "app.css" => ("text/css; charset=utf-8", include_bytes!("../web/app.css")),
        "pair.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("../web/pair.js"),
        ),
        "pc.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("../web/pc.js"),
        ),
        "page.css" => ("text/css; charset=utf-8", include_bytes!("../web/page.css")),
        "base.css" => ("text/css; charset=utf-8", include_bytes!("../web/base.css")),
        "icons.svg" => ("image/svg+xml", include_bytes!("../web/icons.svg")),
        "latin.woff2" => (
            "font/woff2",
            include_bytes!("../web/red-hat-display-latin.woff2"),
        ),
        "latin-ext.woff2" => (
            "font/woff2",
            include_bytes!("../web/red-hat-display-latin-ext.woff2"),
        ),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    ([(header::CONTENT_TYPE, kind)], body).into_response()
}

/// Needs no pairing: the app contains no data.
async fn apk(State(app): Shared) -> Response {
    let path = app.apk.clone();
    match tokio::task::spawn_blocking(move || std::fs::read(path)).await {
        Ok(Ok(b)) => {
            let kind = "application/vnd.android.package-archive";
            let name = "attachment; filename=\"tapwing.apk\"";
            (
                [
                    (header::CONTENT_TYPE, kind),
                    (header::CONTENT_DISPOSITION, name),
                ],
                b,
            )
                .into_response()
        }
        _ => (
            StatusCode::NOT_FOUND,
            "The app has not been built on this PC yet",
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct Typed {
    code: String,
}

async fn pair(State(app): Shared, h: HeaderMap, Json(t): Json<Typed>) -> Response {
    if let Err(e) = app.pairing.redeem(t.code.trim()) {
        return (StatusCode::FORBIDDEN, e.to_string()).into_response();
    }
    let agent = h
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let name = match agent {
        a if a.contains("Android") => "Android tablet or phone",
        // Samsung tablets introduce themselves as a Linux PC.
        a if a.contains("Linux") => "Android tablet",
        a if a.contains("Windows") => "Windows browser",
        a if a.contains("iPad") || a.contains("iPhone") => "iPad or iPhone",
        _ => "Other device",
    };
    match app.store.add_device(name) {
        Ok(token) => {
            let mut r = StatusCode::NO_CONTENT.into_response();
            set_cookie(&mut r, &token);
            r
        }
        Err(e) => failed(e),
    }
}

fn failed(e: anyhow::Error) -> Response {
    (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response()
}

// ---- Images ----

fn image(bytes: Vec<u8>, seconds: u32) -> Response {
    let kind = match bytes.as_slice() {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [0xff, 0xd8, ..] => "image/jpeg",
        [b'B', b'M', ..] => "image/bmp",
        [0, 0, 1, 0, ..] => "image/x-icon",
        [b'R', b'I', b'F', b'F', ..] => "image/webp",
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let cache = format!("private, max-age={seconds}");
    (
        [
            (header::CONTENT_TYPE, kind.to_string()),
            (header::CACHE_CONTROL, cache),
        ],
        bytes,
    )
        .into_response()
}

async fn art(State(app): Shared, Path((id, kind)): Path<(String, String)>) -> Response {
    // The path comes from the game list, never from what the tablet sends.
    let path = app
        .games
        .borrow()
        .iter()
        .find(|g| g.id == id)
        .and_then(|g| match kind.as_str() {
            "hero" => g.art.hero.clone(),
            "logo" => g.art.logo.clone(),
            "cover" => g.art.cover.clone(),
            _ => None,
        });
    let bytes = match path {
        Some(p) => tokio::task::spawn_blocking(move || std::fs::read(p).ok())
            .await
            .ok()
            .flatten(),
        None => None,
    };
    bytes.map_or_else(
        || StatusCode::NOT_FOUND.into_response(),
        |b| image(b, 86400),
    )
}

async fn cover(State(app): Shared, Path(_n): Path<u64>) -> Response {
    let bytes = app.cover.lock().unwrap().1.clone();
    // The number restarts with the program, so it is not cached.
    image(bytes, 0)
}

async fn window_image(State(app): Shared, Path(id): Path<u64>) -> Response {
    if !app.windows.lock().unwrap().iter().any(|w| w.id == id) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let bytes = tokio::task::spawn_blocking(move || desktop::thumbnail(id))
        .await
        .ok()
        .flatten();
    bytes.map_or_else(|| StatusCode::NOT_FOUND.into_response(), |b| image(b, 0))
}

// ---- What the tablet sees ----

fn games_view(all: &[Game], s: &Settings) -> Value {
    let mut ids: Vec<&str> = match &s.games {
        Some(l) => l.iter().map(String::as_str).collect(),
        // Until some are chosen on the PC, the last ones played.
        None => all.iter().take(5).map(|g| g.id.as_str()).collect(),
    };
    ids.retain(|id| all.iter().any(|g| g.id == *id));
    // A running game shows up even if it was not chosen.
    ids.extend(
        all.iter()
            .filter(|g| g.running && !ids.contains(&g.id.as_str()))
            .map(|g| g.id.as_str())
            .collect::<Vec<_>>(),
    );
    ids.iter()
        .filter_map(|id| all.iter().find(|g| g.id == *id))
        .map(|g| {
            json!({"id": g.id, "name": g.name, "running": g.running,
                   "hero": g.art.hero.is_some(), "logo": g.art.logo.is_some(), "cover": g.art.cover.is_some()})
        })
        .collect()
}

fn sound_view(m: &audio::Mixer, games: &[Game], s: &Settings) -> Value {
    let mut apps: Vec<(u8, Value)> = m
        .apps
        .iter()
        .map(|a| {
            let path = a.path.to_lowercase();
            let (order, kind) = match a.id.as_str() {
                _ if games.iter().any(|g| games::inside(&path, &g.dir)) => (0, "game"),
                "discord" => (1, "discord"),
                "spotify" => (2, "spotify"),
                "brave" | "chrome" | "edge" | "firefox" | "opera" | "vivaldi" => (3, "browser"),
                "steam" => (4, "steam"),
                _ => (5, "other"),
            };
            (order, json!({"id": a.id, "name": a.name, "volume": a.volume, "muted": a.muted, "kind": kind}))
        })
        .collect();
    apps.sort_by_key(|a| a.0);
    let outputs: Vec<Value> = m
        .outputs
        .iter()
        .filter_map(|o| {
            let (name, hidden) = output_choice(o, s);
            // The one in use is always shown.
            (!hidden || o.current).then(|| json!({"id": o.id, "name": name, "current": o.current}))
        })
        .collect();
    json!({"volume": m.volume, "muted": m.muted, "outputs": outputs,
           "apps": apps.into_iter().map(|a| a.1).collect::<Vec<_>>()})
}

fn output_choice(o: &audio::Output, s: &Settings) -> (String, bool) {
    match s.outputs.get(&o.id) {
        Some(c) if !c.name.is_empty() => (c.name.clone(), c.hidden),
        Some(c) => (short_name(&o.name), c.hidden),
        None => (short_name(&o.name), o.name.contains("Steam Streaming")),
    }
}

/// Windows builds names like "Speakers (Brand Model)".
fn short_name(full: &str) -> String {
    let Some((kind, rest)) = full.split_once(" (") else {
        return full.into();
    };
    let generic = [
        "Headphones",
        "Auriculares",
        "Altavoces",
        "Speakers",
        "Headset",
    ];
    if generic.contains(&kind) {
        rest.strip_suffix(')').unwrap_or(rest).into()
    } else {
        kind.into()
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "to", rename_all = "snake_case")]
enum FromTablet {
    Discord(DiscordCommand),
    Audio(audio::Command),
    Media(media::Command),
    Game {
        id: String,
    },
    Windows,
    /// Opens Spotify on the PC.
    Spotify,
    /// Playlists and what played last.
    Library,
    Search {
        q: String,
    },
    Play {
        uri: String,
        #[serde(default, rename = "in")]
        within: Option<String>,
    },
    Share {
        window: u64,
    },
    /// First monitor.
    ShareScreen,
    /// Discord's picker on the PC.
    SharePick,
    /// Nobody is using the tablet: only the essentials are sent.
    Rest {
        on: bool,
    },
}

/// Counts who is watching; with nobody, measuring stops.
struct Viewer(Arc<App>);

impl Viewer {
    fn new(app: Arc<App>) -> Self {
        app.viewers.fetch_add(1, Ordering::SeqCst);
        app.gate.set(true);
        Self(app)
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        if self.0.viewers.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.0.gate.set(false);
        }
    }
}

async fn socket(State(app): Shared, h: HeaderMap, up: WebSocketUpgrade) -> Response {
    let Some(device) = device(&app, &h) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if app.viewers.load(Ordering::SeqCst) >= MAX_VIEWERS {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    up.max_message_size(4096).on_upgrade(move |ws| async move {
        let viewer = Viewer::new(app.clone());
        let _ = talk(ws, app, device).await;
        drop(viewer);
    })
}

/// Answer for the tablet that asked: topic and data.
type Reply = (&'static str, Value);

async fn send(ws: &mut WebSocket, topic: &str, data: Value) -> Result<()> {
    Ok(ws
        .send(Message::Text(
            json!({"t": topic, "d": data}).to_string().into(),
        ))
        .await?)
}

/// Ends with an error when the connection drops.
async fn talk(mut ws: WebSocket, app: Arc<App>, device: String) -> Result<()> {
    let mut discord = app.discord.clone();
    let mut stats = app.stats.clone();
    let mut games = app.games.clone();
    let mut media = app.media.clone();
    let mut mixer = app.mixer.clone();
    let mut levels = app.levels.clone();
    let mut settings = app.store.watch();
    let mut notices = app.notices.subscribe();
    let (reply, mut replies) = mpsc::channel::<Reply>(4);
    // Everything is sent once on entry.
    discord.mark_changed();
    stats.mark_changed();
    games.mark_changed();
    media.mark_changed();
    mixer.mark_changed();

    send(&mut ws, "boot", app.boot.clone().into()).await?;
    let mut spotify = app.store.get().spotify.token.is_some();
    send(&mut ws, "spotify", spotify.into()).await?;

    let mut beat = tokio::time::interval(Duration::from_secs(10));
    let mut heard = Instant::now();
    let mut resting = false;
    let mut last_stats = Instant::now();
    loop {
        tokio::select! {
            m = ws.recv() => {
                let Some(m) = m else { return Ok(()) };
                heard = Instant::now();
                match m? {
                    Message::Text(t) => match serde_json::from_str(&t) {
                        Ok(FromTablet::Rest { on }) => resting = on,
                        Ok(m) => act(&app, m, &reply),
                        Err(_) => send(&mut ws, "notice", "The PC did not understand that request".into()).await?,
                    },
                    Message::Close(_) => return Ok(()),
                    _ => {}
                }
            }
            // A tablet that lost WiFi says nothing: silence gives it away.
            _ = beat.tick() => {
                if heard.elapsed() > Duration::from_secs(35) {
                    return Ok(());
                }
                ws.send(Message::Ping(Bytes::new())).await?;
            }
            _ = settings.changed() => {
                if !settings.borrow_and_update().devices.iter().any(|d| d.id == device) {
                    return Ok(());
                }
                games.mark_changed();
                mixer.mark_changed();
                let on = app.store.get().spotify.token.is_some();
                if on != spotify {
                    spotify = on;
                    send(&mut ws, "spotify", on.into()).await?;
                }
            }
            _ = discord.changed() => { let v = json!(&*discord.borrow_and_update()); send(&mut ws, "discord", v).await? }
            _ = stats.changed(), if !resting || last_stats.elapsed() > Duration::from_secs(9) => { last_stats = Instant::now(); let v = json!(&*stats.borrow_and_update()); send(&mut ws, "stats", v).await? }
            _ = media.changed() => { let v = json!(&*media.borrow_and_update()); send(&mut ws, "media", v).await? }
            _ = levels.changed(), if !resting => { let v = json!(&*levels.borrow_and_update()); send(&mut ws, "levels", v).await? }
            _ = games.changed() => {
                let v = games_view(&games.borrow_and_update(), &app.store.get());
                send(&mut ws, "games", v).await?
            }
            _ = mixer.changed() => {
                let v = sound_view(&mixer.borrow_and_update(), &app.games.borrow(), &app.store.get());
                send(&mut ws, "sound", v).await?
            }
            Ok(n) = notices.recv() => send(&mut ws, "notice", n.into()).await?,
            Some((topic, v)) = replies.recv() => send(&mut ws, topic, v).await?,
        }
    }
}

/// Uses Discord's picker. With `starts` it waits for confirmation of the start.
fn share(app: &Arc<App>, run: impl FnOnce() -> Result<()> + Send + 'static, starts: bool) {
    let notices = app.notices.clone();
    let problem = match &*app.discord.borrow() {
        d if !d.connected => Some("Discord is not connected"),
        d if !d.stream_access => Some("Camera and screen are not authorized yet on the PC"),
        d if d.room.is_none() => Some("Join a room first"),
        d if d.sharing.is_some() => Some("You are already sharing"),
        _ => None,
    };
    if let Some(p) = problem {
        let _ = notices.send(p.into());
        return;
    }
    let mut state = app.discord.clone();
    tokio::spawn(async move {
        let text = match tokio::task::spawn_blocking(run).await {
            Ok(Ok(())) if !starts => "Choose what to share on the PC".into(),
            Ok(Ok(())) => {
                let started = state.wait_for(|d| d.sharing.is_some());
                match tokio::time::timeout(Duration::from_secs(8), started).await {
                    Ok(Ok(_)) => return,
                    _ => "Discord did not confirm it is sharing. Check the PC.".to_string(),
                }
            }
            Ok(Err(e)) => format!("Share: {e}"),
            Err(_) => "Share: the picker failed".into(),
        };
        let _ = notices.send(text);
    });
}

/// Asks Spotify without holding up the rest.
fn ask(
    app: &Arc<App>,
    reply: &mpsc::Sender<Reply>,
    topic: &'static str,
    f: impl FnOnce(&Spotify) -> Result<Value> + Send + 'static,
) {
    let (s, reply) = (app.spotify.clone(), reply.clone());
    tokio::task::spawn_blocking(move || {
        let v = f(&s).unwrap_or_else(|e| json!({"error": e.to_string()}));
        let _ = reply.blocking_send((topic, v));
    });
}

fn act(app: &Arc<App>, m: FromTablet, reply: &mpsc::Sender<Reply>) {
    let notices = app.notices.clone();
    let discord = |c: DiscordCommand| {
        let down = !app.discord.borrow().connected;
        if down || app.discord_tx.try_send(DiscordRequest::Do(c)).is_err() {
            let _ = app.notices.send("Discord is not connected".into());
        }
    };
    match m {
        FromTablet::Discord(c) => discord(c),
        FromTablet::Audio(c) => drop(app.audio_tx.send(c)),
        FromTablet::Media(c) => drop(app.media_tx.send(c)),
        FromTablet::Share { window } => {
            let found = app
                .windows
                .lock()
                .unwrap()
                .iter()
                .find(|w| w.id == window)
                .map(|w| (w.pid, w.game.is_some()));
            match found {
                Some((pid, true)) => discord(DiscordCommand::ShareProgram { pid }),
                Some(_) => share(app, move || picker::share_window(window), true),
                None => drop(notices.send("That window is no longer open".into())),
            }
        }
        FromTablet::Spotify => drop(tokio::task::spawn_blocking(move || {
            if !desktop::spotify() {
                let _ = notices.send("Spotify was not found on the PC".into());
            }
        })),
        FromTablet::Library => ask(app, reply, "library", |s| s.library()),
        FromTablet::Search { q } => {
            let q: String = q.trim().chars().take(80).collect();
            if !q.is_empty() {
                ask(app, reply, "found", move |s| s.search(&q));
            }
        }
        FromTablet::Play { uri, within } => {
            let s = app.spotify.clone();
            tokio::task::spawn_blocking(move || {
                if let Err(e) = s.play(&uri, within.as_deref()) {
                    let _ = notices.send(e.to_string());
                }
            });
        }
        FromTablet::ShareScreen => share(app, picker::share_first_screen, true),
        FromTablet::SharePick => share(app, picker::open, false),
        FromTablet::Game { id } => {
            let dir = app
                .games
                .borrow()
                .iter()
                .find(|g| g.id == id && g.running)
                .map(|g| g.dir.clone());
            tokio::task::spawn_blocking(move || {
                let open = dir.and_then(|d| {
                    desktop::list()
                        .into_iter()
                        .find(|w| games::inside(&w.path.to_lowercase(), &d))
                });
                match open {
                    Some(w) => desktop::focus(w.id),
                    None => {
                        if let Err(e) = games::launch(&id) {
                            let _ = notices.send(format!("Could not open it: {e}"));
                        }
                    }
                }
            });
        }
        // Each connection handles it, in `talk`.
        FromTablet::Rest { .. } => {}
        FromTablet::Windows => {
            let (app, reply) = (app.clone(), reply.clone());
            tokio::task::spawn_blocking(move || {
                let mut all = desktop::list();
                let games = app.games.borrow().clone();
                for w in &mut all {
                    let path = w.path.to_lowercase();
                    if let Some(g) = games.iter().find(|g| games::inside(&path, &g.dir)) {
                        w.game = Some(g.id.clone());
                        w.app = g.name.clone();
                    }
                }
                all.sort_by_key(|w| w.game.is_none());
                all.truncate(12);
                let v = json!(all);
                *app.windows.lock().unwrap() = all;
                let _ = reply.try_send(("windows", v));
            });
        }
    }
}

// ---- Settings, only from the PC ----

async fn pc_state(State(app): Shared) -> Response {
    // With the tablet off the lists may be empty: they are read for a moment.
    let _awake = Viewer::new(app.clone());
    let mut games = app.games.clone();
    let mut mixer = app.mixer.clone();
    let _ = tokio::time::timeout(Duration::from_secs(3), async {
        let _ = games.wait_for(|g| !g.is_empty()).await;
        let _ = mixer.wait_for(|m| !m.outputs.is_empty()).await;
    })
    .await;
    let s = app.store.get().clone();
    let all = app.games.borrow().clone();
    let shown = games_view(
        &all,
        &Settings {
            games: s.games.clone(),
            ..Default::default()
        },
    );
    let shown: Vec<&str> = shown
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|g| g["id"].as_str())
        .collect();
    let mixer = app.mixer.borrow().clone();
    let outputs: Vec<Value> = mixer
        .outputs
        .iter()
        .map(|o| {
            let (name, hidden) = output_choice(o, &s);
            json!({"id": o.id, "full": o.name, "name": name, "hidden": hidden})
        })
        .collect();
    let d = app.discord.borrow().clone();
    Json(json!({
        "ip": local_ip(),
        "apk": app.apk.is_file(),
        "startup": crate::startup::enabled(),
        "spotify": {"on": s.spotify.token.is_some(), "client": s.spotify.client_id, "redirect": app.spotify.redirect()},
        "devices": s.devices.iter().map(|d| json!({"id": d.id, "name": d.name})).collect::<Vec<_>>(),
        "games": all.iter().map(|g| json!({"id": g.id, "name": g.name})).collect::<Vec<_>>(),
        "shown": shown,
        "outputs": outputs,
        "servers": s.servers,
        "discord": {"connected": d.connected, "error": d.error, "stream": d.stream_access},
    }))
    .into_response()
}

/// The address this PC uses to reach the network. No data is sent.
fn local_ip() -> Option<String> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    Some(s.local_addr().ok()?.ip().to_string())
}

async fn pc_code(State(app): Shared) -> Response {
    match app.pairing.create() {
        Ok(code) => Json(json!({"code": code, "seconds": CODE_LIFE.as_secs()})).into_response(),
        Err(e) => failed(e),
    }
}

async fn pc_guilds(State(app): Shared) -> Response {
    let (tx, rx) = oneshot::channel();
    let _ = app.discord_tx.try_send(DiscordRequest::Guilds(tx));
    answer(rx).await
}

async fn pc_channels(State(app): Shared, Path(guild): Path<String>) -> Response {
    let (tx, rx) = oneshot::channel();
    let _ = app.discord_tx.try_send(DiscordRequest::Channels(guild, tx));
    answer(rx).await
}

async fn answer<T: serde::Serialize>(rx: oneshot::Receiver<T>) -> Response {
    match tokio::time::timeout(Duration::from_secs(8), rx).await {
        Ok(Ok(v)) => Json(v).into_response(),
        _ => (StatusCode::SERVICE_UNAVAILABLE, "Discord did not answer").into_response(),
    }
}

#[derive(Deserialize)]
struct Changes {
    games: Option<Vec<String>>,
    outputs: Option<BTreeMap<String, OutputChoice>>,
    servers: Option<Vec<Favorite>>,
}

async fn pc_settings(State(app): Shared, Json(c): Json<Changes>) -> Response {
    saved(app.store.update(|s| {
        if c.games.is_some() {
            s.games = c.games;
        }
        if let Some(o) = c.outputs {
            s.outputs = o;
        }
        if let Some(mut f) = c.servers {
            f.truncate(8);
            s.servers = f;
        }
    }))
}

#[derive(Deserialize)]
struct DeviceId {
    id: String,
}

async fn pc_unpair(State(app): Shared, Json(d): Json<DeviceId>) -> Response {
    saved(app.store.update(|s| s.devices.retain(|x| x.id != d.id)))
}

async fn pc_authorize(State(app): Shared) -> Response {
    match app.discord_tx.try_send(DiscordRequest::Authorize) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(_) => (StatusCode::SERVICE_UNAVAILABLE, "Discord is not connected").into_response(),
    }
}

#[derive(Deserialize)]
struct DiscordApp {
    client: String,
    secret: String,
}

async fn pc_discord(State(app): Shared, Json(d): Json<DiscordApp>) -> Response {
    let (id, secret) = (d.client.trim(), d.secret.trim());
    let bad = if !(17..=20).contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_digit()) {
        Some("The Client ID is 17 to 20 digits. Copy it from the Discord page.")
    } else if !(20..=100).contains(&secret.len()) || !secret.is_ascii() {
        Some("The Client Secret does not look right. Copy it from the Discord page.")
    } else {
        None
    };
    if let Some(t) = bad {
        return (StatusCode::BAD_REQUEST, t).into_response();
    }
    saved(protect(secret).and_then(|p| {
        app.store.update(|s| {
            s.discord = DiscordAccount {
                client_id: id.into(),
                secret: Some(p),
            };
            // The permissions belonged to the previous access.
            s.stream_access = false;
        })
    }))
}

#[derive(Deserialize)]
struct SpotifyClient {
    client: String,
}

async fn pc_spotify(State(app): Shared, Json(c): Json<SpotifyClient>) -> Response {
    match app.spotify.begin(c.client.trim()) {
        Ok(url) => Json(json!({"url": url})).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct SpotifyBack {
    code: Option<String>,
    #[serde(default)]
    state: String,
}

/// Spotify sends the user back here after accepting or cancelling.
async fn pc_spotify_back(State(app): Shared, Query(b): Query<SpotifyBack>) -> Response {
    let s = app.spotify.clone();
    let r = tokio::task::spawn_blocking(move || match b.code {
        Some(code) => s.finish(&code, &b.state),
        None => Err(anyhow::anyhow!("You did not accept the Spotify permission")),
    })
    .await;
    match r {
        Ok(Ok(())) => Redirect::to("/pc#spotify").into_response(),
        Ok(Err(e)) => (
            StatusCode::BAD_REQUEST,
            format!("{e}\n\nGo back to the Tapwing settings and try again."),
        )
            .into_response(),
        Err(e) => failed(e.into()),
    }
}

async fn pc_spotify_off(State(app): Shared) -> Response {
    saved(app.spotify.disconnect())
}

fn saved(r: Result<()>) -> Response {
    r.map_or_else(failed, |()| StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_ip_or_localhost() {
        for ok in [
            "localhost:3301",
            "127.0.0.1:3301",
            "192.168.0.5:3301",
            "[::1]:3301",
        ] {
            assert!(known_host(ok), "{ok}");
        }
        for bad in [
            "",
            "evil.com",
            "evil.com:3301",
            "192.168.0.5.evil.com:3301",
            "localhost.evil.com",
        ] {
            assert!(!known_host(bad), "{bad}");
        }
    }

    #[test]
    fn shortens_output_names() {
        assert_eq!(short_name("Headphones (Brand Model 3)"), "Brand Model 3");
        assert_eq!(
            short_name("Realtek Digital Output (Realtek(R) Audio)"),
            "Realtek Digital Output"
        );
        assert_eq!(short_name("Desk speakers"), "Desk speakers");
    }

    #[test]
    fn understands_only_known_requests() {
        let ok = |j: Value| serde_json::from_value::<FromTablet>(j).is_ok();
        assert!(ok(json!({"to": "discord", "do": "mic"})));
        assert!(ok(
            json!({"to": "discord", "do": "volume", "user": "1", "percent": 120})
        ));
        assert!(ok(
            json!({"to": "audio", "do": "app", "app": "spotify", "percent": 40})
        ));
        assert!(ok(json!({"to": "media", "do": "next"})));
        assert!(ok(json!({"to": "windows"})));
        assert!(ok(json!({"to": "share_screen"})));
        assert!(ok(json!({"to": "spotify"})));
        assert!(ok(json!({"to": "library"})));
        assert!(ok(json!({"to": "search", "q": "jazz"})));
        assert!(ok(json!({"to": "play", "uri": "x", "in": null})));
        assert!(ok(json!({"to": "rest", "on": true})));
        assert!(!ok(
            json!({"to": "discord", "do": "share_program", "pid": 4})
        ));
        assert!(!ok(json!({"to": "exec", "cmd": "calc"})));
    }

    #[test]
    fn shows_chosen_and_running_games() {
        let g = |id: &str, running| Game {
            id: id.into(),
            running,
            ..Default::default()
        };
        let all = [g("a", false), g("b", true), g("c", false)];
        let ids = |s: Option<Vec<String>>| -> Vec<String> {
            let v = games_view(
                &all,
                &Settings {
                    games: s,
                    ..Default::default()
                },
            );
            v.as_array()
                .unwrap()
                .iter()
                .map(|g| g["id"].as_str().unwrap().into())
                .collect()
        };
        assert_eq!(ids(None), ["a", "b", "c"]);
        assert_eq!(ids(Some(vec!["c".into(), "deleted".into()])), ["c", "b"]);
    }
}
