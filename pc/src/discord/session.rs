//! Live session: keeps the state current and runs what the tablet asks.
use super::{
    auth::{self, Credentials},
    client::{Client, Event},
    state::{After, Room, Server, State},
    voice,
};
use crate::{
    gate::Gate,
    settings::{Favorite, Store},
    Notices,
};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, oneshot, watch};

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Command {
    Mic,
    Deafen,
    Join {
        room: String,
    },
    Leave,
    Volume {
        user: String,
        percent: f64,
    },
    LocalMute {
        user: String,
        on: bool,
    },
    Camera,
    /// Shares a program. The process is chosen by the PC, never by the tablet.
    #[serde(skip_deserializing)]
    ShareProgram {
        pid: u32,
    },
    ShareStop,
}

pub enum Request {
    Do(Command),
    Guilds(oneshot::Sender<Vec<Guild>>),
    Channels(String, oneshot::Sender<Vec<Channel>>),
    /// Asks, in Discord, for permission to see camera and screen.
    Authorize,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Guild {
    pub id: String,
    pub name: String,
    pub icon: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Channel {
    pub id: String,
    pub name: String,
}

const ROOM_EVENTS: [&str; 5] = [
    "VOICE_STATE_CREATE",
    "VOICE_STATE_UPDATE",
    "VOICE_STATE_DELETE",
    "SPEAKING_START",
    "SPEAKING_STOP",
];

pub struct Session {
    pub client: Client,
    state: State,
    out: watch::Sender<State>,
    guilds: Vec<Guild>,
    /// Voice rooms of each server, to avoid asking for the list every round.
    rooms: HashMap<String, (Instant, Vec<String>)>,
}

const ROOMS_LIFE: Duration = Duration::from_secs(60);
const ROOMS_MAX: usize = 60;

impl Session {
    pub async fn start(client: Client, out: watch::Sender<State>, stream: bool) -> Result<Self> {
        let state = State {
            connected: true,
            me: client.me.clone(),
            stream_access: stream,
            ..Default::default()
        };
        let mut s = Self {
            client,
            state,
            out,
            guilds: Vec::new(),
            rooms: HashMap::new(),
        };
        for e in [
            "VOICE_SETTINGS_UPDATE",
            "VOICE_CHANNEL_SELECT",
            "VOICE_CONNECTION_STATUS",
        ] {
            s.client.subscribe(e, json!({})).await?;
        }
        if stream {
            for e in ["VIDEO_STATE_UPDATE", "SCREENSHARE_STATE_UPDATE"] {
                s.client.subscribe(e, json!({})).await?;
            }
        }
        let v = s.client.request("GET_VOICE_SETTINGS", json!({})).await?;
        s.state.set_voice(&v);
        let v = s.client.request("GET_GUILDS", json!({})).await?;
        let text = |v: &Value| v.as_str().map(String::from);
        s.guilds = v["guilds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|g| {
                Some(Guild {
                    id: text(&g["id"])?,
                    name: text(&g["name"])?,
                    icon: text(&g["icon_url"]),
                })
            })
            .collect();
        s.reload_room().await?;
        s.publish();
        Ok(s)
    }

    /// Checks a server's rooms. Discord only reports people room by room.
    async fn look(&mut self, fav: &Favorite) -> Server {
        let fresh = |t: &Instant| t.elapsed() < ROOMS_LIFE;
        if !self.rooms.get(&fav.id).is_some_and(|(t, _)| fresh(t)) {
            if let Ok(c) = self.channels(&fav.id).await {
                let ids = c.into_iter().take(ROOMS_MAX).map(|c| c.id).collect();
                self.rooms.insert(fav.id.clone(), (Instant::now(), ids));
            }
        }
        let ids = self.rooms.get(&fav.id).map(|(_, ids)| ids.clone());
        let mut rooms = Vec::new();
        for id in ids.unwrap_or_default() {
            // A deleted or off-limits room simply does not show up.
            let v = self
                .client
                .request("GET_CHANNEL", json!({ "channel_id": id }))
                .await;
            rooms.extend(v.ok().as_ref().and_then(Room::parse));
        }
        let guild = self.guilds.iter().find(|g| g.id == fav.id);
        Server {
            id: fav.id.clone(),
            name: guild.map_or(&fav.name, |g| &g.name).clone(),
            icon: guild.and_then(|g| g.icon.clone()),
            rooms: Server::choose(rooms, fav.main.as_deref()),
        }
    }

    /// Servers with people first; otherwise, in the chosen order.
    fn set_lobby(&mut self, mut found: Vec<Server>) {
        found.sort_by_key(|s| s.rooms.iter().all(|r| r.people.is_empty()));
        self.state.lobby = Some(found);
        self.publish();
    }

    /// Only voice (2) and stage (13) channels.
    pub async fn channels(&self, guild: &str) -> Result<Vec<Channel>> {
        let v = self
            .client
            .request("GET_CHANNELS", json!({ "guild_id": guild }))
            .await?;
        Ok(v["channels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| c["type"] == 2 || c["type"] == 13)
            .filter_map(|c| {
                Some(Channel {
                    id: c["id"].as_str()?.into(),
                    name: c["name"].as_str()?.into(),
                })
            })
            .collect())
    }

    fn with_guild(&self, mut r: Room) -> Room {
        if let Some(g) = self
            .guilds
            .iter()
            .find(|g| Some(&g.id) == r.guild_id.as_ref())
        {
            r.guild_name = g.name.clone();
            r.guild_icon = g.icon.clone();
        }
        r
    }

    pub async fn on_event(&mut self, e: Event) -> Result<()> {
        if self.state.apply(&e.name, &e.data) == After::ReloadRoom {
            self.reload_room().await?;
        }
        self.publish();
        Ok(())
    }

    pub async fn run(&mut self, cmd: Command) -> Result<()> {
        let c = &self.client;
        match cmd {
            Command::Mic => self.set_voice(voice::tap_mic(self.state.voice())).await?,
            Command::Deafen => self.set_voice(voice::tap_deaf(self.state.voice())).await?,
            // `force` allows moving between rooms without leaving first.
            Command::Join { room } => {
                let args = json!({"channel_id": room, "force": true});
                c.request_slow("SELECT_VOICE_CHANNEL", args, Duration::from_secs(15))
                    .await?;
            }
            Command::Leave => {
                c.request("SELECT_VOICE_CHANNEL", json!({ "channel_id": null }))
                    .await?;
            }
            Command::Volume { user, percent } => {
                let args = json!({"user_id": user, "volume": voice::to_amplitude(percent)});
                c.request("SET_USER_VOICE_SETTINGS", args).await?;
            }
            Command::LocalMute { user, on } => {
                c.request(
                    "SET_USER_VOICE_SETTINGS",
                    json!({"user_id": user, "mute": on}),
                )
                .await?;
            }
            Command::Camera | Command::ShareProgram { .. } | Command::ShareStop
                if !self.state.stream_access =>
            {
                bail!("camera and screen are not authorized yet: open localhost:3301/pc on the PC")
            }
            // Without this, "stop sharing" could start sharing a game.
            Command::ShareStop if self.state.sharing.is_none() => {}
            Command::Camera => c.fire("TOGGLE_VIDEO", json!({}))?,
            Command::ShareProgram { pid } => c.fire("TOGGLE_SCREENSHARE", json!({ "pid": pid }))?,
            Command::ShareStop => c.fire("TOGGLE_SCREENSHARE", json!({}))?,
        }
        Ok(())
    }

    async fn set_voice(&mut self, args: Value) -> Result<()> {
        let mut now = self
            .client
            .request("SET_VOICE_SETTINGS", args.clone())
            .await?;
        // If the mic was turned back on but audio stayed off, turn audio on separately.
        if args["mute"] == false && now["deaf"] == true {
            now = self
                .client
                .request("SET_VOICE_SETTINGS", json!({ "deaf": false }))
                .await?;
        }
        self.state.set_voice(&now);
        self.publish();
        Ok(())
    }

    async fn reload_room(&mut self) -> Result<()> {
        let new = Room::parse(
            &self
                .client
                .request("GET_SELECTED_VOICE_CHANNEL", json!({}))
                .await?,
        );
        let new = new.map(|r| self.with_guild(r));
        let old_id = self.state.room.as_ref().map(|r| r.id.clone());
        let new_id = new.as_ref().map(|r| r.id.clone());
        self.state.room = new;
        if old_id == new_id {
            return Ok(());
        }
        if new_id.is_none() {
            self.state.ping = None;
            self.state.sharing = None;
            self.state.camera = false;
        }
        for e in ROOM_EVENTS {
            if let Some(id) = &old_id {
                // The old room may no longer exist; that is fine.
                let _ = self
                    .client
                    .unsubscribe(e, json!({ "channel_id": id }))
                    .await;
            }
            if let Some(id) = &new_id {
                self.client
                    .subscribe(e, json!({ "channel_id": id }))
                    .await?;
            }
        }
        Ok(())
    }

    fn publish(&self) {
        self.out.send_if_modified(|s| {
            let changed = *s != self.state;
            if changed {
                s.clone_from(&self.state);
            }
            changed
        });
    }
}

/// What the session needs from the rest of the program.
pub struct Links {
    /// From `config.json`, if present. The ones entered on the page win.
    pub file: Option<Credentials>,
    pub out: watch::Sender<State>,
    pub requests: mpsc::Receiver<Request>,
    pub store: Arc<Store>,
    pub gate: Gate,
    pub notices: Notices,
}

/// Keeps the connection forever: if Discord closes, waits and retries.
pub async fn supervise(mut l: Links) {
    let mut ask = true;
    let mut wait = RETRY_MIN;
    let mut settings = l.store.watch();
    loop {
        settings.mark_unchanged();
        let Some(cred) = l.credentials() else {
            l.out.send_replace(State {
                error: Some("Not set up yet. On the PC, open localhost:3301/pc".into()),
                ..Default::default()
            });
            tokio::select! {
                _ = settings.changed() => {}
                r = l.requests.recv() => if r.is_none() { return },
            }
            continue;
        };
        let error = match once(&mut l, &cred, &mut ask).await {
            Ok(End::Finished) => return,
            Ok(End::NewCredentials) => {
                ask = true;
                wait = RETRY_MIN;
                continue;
            }
            Ok(End::Reconnect) => "Waiting for your permission in Discord".to_string(),
            Err(e) => e.to_string(),
        };
        // Discord stops answering if you reconnect too often.
        wait = next_wait(wait, l.out.borrow().connected);
        l.out.send_replace(State {
            error: Some(error),
            ..Default::default()
        });
        // If the credentials change there is no need to wait.
        let changed = async {
            while l.credentials().as_ref() == Some(&cred) {
                if settings.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        };
        if tokio::time::timeout(wait, changed).await.is_ok() {
            ask = true;
            wait = RETRY_MIN;
        }
        // Taps made while disconnected must not run later.
        while l.requests.try_recv().is_ok() {}
    }
}

impl Links {
    fn credentials(&self) -> Option<Credentials> {
        Credentials::saved(&self.store.get().discord).or_else(|| self.file.clone())
    }
}

enum End {
    NewCredentials,
    /// Nobody can send requests any more.
    Finished,
    Reconnect,
}

async fn once(l: &mut Links, cred: &Credentials, ask: &mut bool) -> Result<End> {
    let (client, mut events) = Client::connect(&cred.client_id).await?;
    let stream = l.store.get().stream_access;
    // The permission window appears at most once per start or request.
    if let Err(e) = auth::login(&client, cred, std::mem::take(ask), stream).await {
        if stream {
            // Without the extra permission, everything else must keep working.
            l.store.update(|s| s.stream_access = false)?;
        }
        return Err(e);
    }
    let mut s = Session::start(client, l.out.clone(), stream).await?;
    let mut settings = l.store.watch();
    let mut lobby = tokio::time::interval(Duration::from_secs(5));
    lobby.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // One server at a time, so a tap on the tablet never waits for all of them.
    let mut todo = VecDeque::new();
    let mut found = Vec::new();
    loop {
        tokio::select! {
            e = events.recv() => match e {
                Some(e) => {
                    let was_in = s.state.room.is_some();
                    s.on_event(e).await?;
                    if was_in && s.state.room.is_none() {
                        lobby.reset_immediately();
                    }
                }
                None => bail!("Discord was closed"),
            },
            _ = lobby.tick(), if todo.is_empty() => {
                if l.gate.is_open() && s.state.room.is_none() {
                    todo.extend(l.store.get().servers.iter().cloned());
                    found.clear();
                    if todo.is_empty() {
                        s.set_lobby(Vec::new());
                    }
                }
            }
            _ = settings.changed() => {
                if l.credentials().as_ref() != Some(cred) {
                    return Ok(End::NewCredentials);
                }
                todo.clear();
                lobby.reset_immediately();
            }
            _ = std::future::ready(()), if !todo.is_empty() => {
                if let Some(f) = todo.pop_front() {
                    found.push(s.look(&f).await);
                }
                if todo.is_empty() {
                    s.set_lobby(std::mem::take(&mut found));
                }
            }
            r = l.requests.recv() => match r {
                None => return Ok(End::Finished),
                Some(Request::Do(c)) => if let Err(e) = s.run(c).await {
                    let _ = l.notices.send(format!("Discord: {e}"));
                },
                Some(Request::Guilds(to)) => drop(to.send(s.guilds.clone())),
                Some(Request::Channels(guild, to)) => match s.channels(&guild).await {
                    Ok(c) => drop(to.send(c)),
                    Err(e) => drop(l.notices.send(format!("Discord: {e}"))),
                },
                Some(Request::Authorize) => {
                    l.store.update(|s| s.stream_access = true)?;
                    *ask = true;
                    return Ok(End::Reconnect);
                }
            },
        }
    }
}

const RETRY_MIN: Duration = Duration::from_secs(5);
const RETRY_MAX: Duration = Duration::from_secs(60);

fn next_wait(last: Duration, was_connected: bool) -> Duration {
    if was_connected {
        RETRY_MIN
    } else {
        (last * 2).min(RETRY_MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::super::frame;
    use super::*;
    use std::sync::Mutex;
    use tokio::io::{split, AsyncWriteExt, DuplexStream};

    type Log = Arc<Mutex<Vec<Value>>>;

    /// Fake Discord: answers like the real one and records what it receives.
    async fn fake(stream: DuplexStream, log: Log, mut push: mpsc::Receiver<Value>) {
        let (mut rd, mut wr) = split(stream);
        assert_eq!(frame::read(&mut rd).await.unwrap().0, frame::HANDSHAKE);
        frame::write(&mut wr, frame::FRAME, &json!({"evt": "READY"}))
            .await
            .unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok(m) = frame::read(&mut rd).await {
                let _ = tx.send(m.1);
            }
        });
        let (mut mute, mut deaf, mut room) = (false, false, json!(null));
        loop {
            tokio::select! {
                m = rx.recv() => {
                    let Some(m) = m else { return };
                    log.lock().unwrap().push(m.clone());
                    let a = &m["args"];
                    let data = match m["cmd"].as_str().unwrap() {
                        "SET_VOICE_SETTINGS" => {
                            if let Some(d) = a["deaf"].as_bool() { deaf = d }
                            if let Some(want) = a["mute"].as_bool() {
                                if want != (mute || deaf) { mute = !deaf && !mute; if !mute { deaf = false } }
                            }
                            json!({"mute": mute || deaf, "deaf": deaf})
                        }
                        "GET_VOICE_SETTINGS" => json!({"mute": mute || deaf, "deaf": deaf}),
                        "GET_SELECTED_VOICE_CHANNEL" => room.clone(),
                        "GET_CHANNELS" => json!({"channels": [{"id": "text", "name": "t", "type": 0}, {"id": "public", "name": "Public", "type": 2}, {"id": "other", "name": "Other", "type": 2}]}),
                        "GET_CHANNEL" => {
                            let people = if a["channel_id"] == "other" && deaf { json!([{"user": {"id": "1"}}]) } else { json!([]) };
                            json!({"id": a["channel_id"], "name": "x", "voice_states": people})
                        }
                        "SELECT_VOICE_CHANNEL" if a["channel_id"] == "forbidden" => {
                            frame::write(&mut wr, 1, &json!({"evt": "ERROR", "nonce": m["nonce"], "data": {"message": "no permission"}})).await.unwrap();
                            continue;
                        }
                        _ => json!({}),
                    };
                    frame::write(&mut wr, 1, &json!({"nonce": m["nonce"], "data": data})).await.unwrap();
                }
                p = push.recv() => match p {
                    Some(p) => {
                        if p["evt"] == "VOICE_CHANNEL_SELECT" { room = p["room"].clone() }
                        frame::write(&mut wr, 1, &p).await.unwrap();
                    }
                    None => { let _ = wr.shutdown().await; return }
                },
            }
        }
    }

    async fn setup(
        stream: bool,
    ) -> (
        Session,
        mpsc::UnboundedReceiver<Event>,
        watch::Receiver<State>,
        Log,
        mpsc::Sender<Value>,
    ) {
        let (a, b) = tokio::io::duplex(4096);
        let log = Log::default();
        let (push, push_rx) = mpsc::channel(8);
        tokio::spawn(fake(b, log.clone(), push_rx));
        let (client, events) = Client::over(a, "x").await.unwrap();
        let (tx, rx) = watch::channel(State::default());
        (
            Session::start(client, tx, stream).await.unwrap(),
            events,
            rx,
            log,
            push,
        )
    }

    #[tokio::test]
    async fn mic_and_headphones_through_the_pipe() {
        let (mut s, _e, rx, log, _p) = setup(false).await;
        for c in [Command::Mic, Command::Deafen, Command::Deafen] {
            s.run(c).await.unwrap();
        }
        assert_eq!((rx.borrow().mute, rx.borrow().deaf), (true, false));
        s.run(Command::Mic).await.unwrap();
        assert!(!rx.borrow().mute);
        // Both values are never sent together: that was the bug in v1.
        assert!(log
            .lock()
            .unwrap()
            .iter()
            .all(|m| m["args"]["mute"].is_null() || m["args"]["deaf"].is_null()));
    }

    #[tokio::test]
    async fn follows_room_and_voice_changes() {
        let (mut s, mut e, rx, log, push) = setup(false).await;
        let room = json!({"id": "7", "name": "Ranked", "voice_states": [{"user": {"id": "1", "username": "a"}, "voice_state": {}}]});
        push.send(json!({"evt": "VOICE_CHANNEL_SELECT", "room": room, "data": {}}))
            .await
            .unwrap();
        s.on_event(e.recv().await.unwrap()).await.unwrap();
        assert_eq!(rx.borrow().room.as_ref().unwrap().name, "Ranked");
        let subs = log
            .lock()
            .unwrap()
            .iter()
            .filter(|m| m["cmd"] == "SUBSCRIBE" && m["args"]["channel_id"] == "7")
            .count();
        assert_eq!(subs, ROOM_EVENTS.len());
        push.send(json!({"evt": "SPEAKING_START", "data": {"user_id": "1"}}))
            .await
            .unwrap();
        s.on_event(e.recv().await.unwrap()).await.unwrap();
        assert!(rx.borrow().room.as_ref().unwrap().people[0].speaking);
        push.send(json!({"evt": "VOICE_CHANNEL_SELECT", "room": null, "data": {}}))
            .await
            .unwrap();
        s.on_event(e.recv().await.unwrap()).await.unwrap();
        assert!(rx.borrow().room.is_none());
    }

    #[tokio::test]
    async fn without_credentials_it_waits_and_says_so() {
        let path = std::env::temp_dir().join(format!("tapwing-none-{}.json", std::process::id()));
        let store = Arc::new(Store::open(path).unwrap());
        let (out, mut state) = watch::channel(State::default());
        let (tx, requests) = mpsc::channel(4);
        let links = Links {
            file: None,
            out,
            requests,
            store,
            gate: Gate::default(),
            notices: tokio::sync::broadcast::channel(4).0,
        };
        let run = tokio::spawn(supervise(links));
        let s = state.wait_for(|s| s.error.is_some()).await.unwrap().clone();
        assert!(!s.connected && s.error.unwrap().contains("Not set up yet"));
        // When the program closes, it does not hang.
        drop(tx);
        let end = tokio::time::timeout(Duration::from_secs(2), run).await;
        end.expect("still waiting").unwrap();
    }

    #[tokio::test]
    async fn finds_the_room_with_people() {
        let (mut s, _e, _rx, log, _p) = setup(false).await;
        let fav = Favorite {
            id: "g".into(),
            name: "Friends".into(),
            main: None,
        };
        let ids = |s: &Server| s.rooms.iter().map(|r| r.id.clone()).collect::<Vec<_>>();
        let v = s.look(&fav).await;
        assert_eq!(
            (v.name.as_str(), ids(&v)),
            ("Friends", vec!["public".into()])
        );
        // In the fake, deafening makes someone appear in the other room.
        s.run(Command::Deafen).await.unwrap();
        assert_eq!(ids(&s.look(&fav).await), ["other"]);
        let lists = log
            .lock()
            .unwrap()
            .iter()
            .filter(|m| m["cmd"] == "GET_CHANNELS")
            .count();
        assert_eq!(lists, 1);
    }

    #[tokio::test]
    async fn reports_errors_and_drops() {
        let (mut s, mut e, _rx, _log, push) = setup(false).await;
        let err = s
            .run(Command::Join {
                room: "forbidden".into(),
            })
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "no permission");
        drop(push);
        assert!(e.recv().await.is_none());
        assert!(s.run(Command::Mic).await.is_err());
    }

    #[tokio::test]
    async fn never_starts_sharing_by_mistake() {
        let sent = |log: &Log| {
            log.lock()
                .unwrap()
                .iter()
                .filter(|m| m["cmd"] == "TOGGLE_SCREENSHARE")
                .count()
        };
        let (mut s, _e, _rx, log, _p) = setup(false).await;
        assert!(s.run(Command::ShareProgram { pid: 5 }).await.is_err());
        let (mut s, mut e, rx, log2, push) = setup(true).await;
        s.run(Command::ShareStop).await.unwrap();
        s.run(Command::Mic).await.unwrap();
        assert_eq!((sent(&log), sent(&log2)), (0, 0));
        push.send(json!({"evt": "SCREENSHARE_STATE_UPDATE", "data": {"active": true, "pid": 5}}))
            .await
            .unwrap();
        s.on_event(e.recv().await.unwrap()).await.unwrap();
        assert!(rx.borrow().sharing.is_some());
        s.run(Command::ShareStop).await.unwrap();
        s.run(Command::Mic).await.unwrap();
        assert_eq!(sent(&log2), 1);
        assert!(
            serde_json::from_value::<Command>(json!({"do": "share_program", "pid": 5})).is_err()
        );
    }

    #[test]
    fn retries_back_off() {
        let mut w = RETRY_MIN;
        let seen: Vec<u64> = (0..5)
            .map(|_| {
                w = next_wait(w, false);
                w.as_secs()
            })
            .collect();
        assert_eq!(seen, [10, 20, 40, 60, 60]);
        assert_eq!(next_wait(w, true), RETRY_MIN);
    }

    #[test]
    fn reads_the_tablets_commands() {
        let c: Command =
            serde_json::from_value(json!({"do": "volume", "user": "1", "percent": 120})).unwrap();
        assert_eq!(
            c,
            Command::Volume {
                user: "1".into(),
                percent: 120.0
            }
        );
        assert!(serde_json::from_value::<Command>(json!({"do": "exec"})).is_err());
    }
}
