//! What the tablet shows about Discord, and how events change it.
use super::voice::{to_percent, Voice};
use crate::{audio, procs};
use serde::Serialize;
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct State {
    pub connected: bool,
    pub error: Option<String>,
    pub mute: bool,
    pub deaf: bool,
    pub ping: Option<u32>,
    pub room: Option<Room>,
    pub me: Option<String>,
    /// Favourite servers; updated while not in a call. `None`: not checked yet.
    pub lobby: Option<Vec<Server>>,
    /// Allowed to know whether the camera or the screen are live.
    pub stream_access: bool,
    pub camera: bool,
    /// Name of what is being shared.
    pub sharing: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Server {
    pub id: String,
    pub name: String,
    pub icon: Option<String>,
    /// Rooms with people, busiest first. If nobody is around, only the main one.
    pub rooms: Vec<Room>,
}

impl Server {
    pub fn choose(mut rooms: Vec<Room>, main: Option<&str>) -> Vec<Room> {
        if rooms.iter().any(|r| !r.people.is_empty()) {
            rooms.retain(|r| !r.people.is_empty());
            rooms.sort_by_key(|r| std::cmp::Reverse(r.people.len()));
            return rooms;
        }
        let i = rooms.iter().position(|r| Some(r.id.as_str()) == main);
        rooms.into_iter().nth(i.unwrap_or(0)).into_iter().collect()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Room {
    pub id: String,
    pub name: String,
    pub guild_id: Option<String>,
    pub guild_name: String,
    pub guild_icon: Option<String>,
    pub people: Vec<Person>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub avatar: Option<String>,
    /// Percentage as Discord shows it, from 0 to 200.
    pub volume: u32,
    pub muted: bool,
    pub deaf: bool,
    /// Muted only for this PC's user.
    pub local_mute: bool,
    pub speaking: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum After {
    Nothing,
    ReloadRoom,
}

fn text(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(Into::into)
}

impl Person {
    pub fn parse(v: &Value) -> Option<Self> {
        let user = &v["user"];
        let vs = &v["voice_state"];
        let on = |k: &str| vs[k].as_bool().unwrap_or(false);
        let id = text(&user["id"])?;
        Some(Self {
            name: text(&v["nick"])
                .or_else(|| text(&user["global_name"]))
                .or_else(|| text(&user["username"]))
                .unwrap_or_default(),
            avatar: text(&user["avatar"])
                .map(|h| format!("https://cdn.discordapp.com/avatars/{id}/{h}.png?size=256")),
            volume: to_percent(v["volume"].as_f64().unwrap_or(100.0)).round() as u32,
            muted: on("mute") || on("self_mute") || on("suppress"),
            deaf: on("deaf") || on("self_deaf"),
            local_mute: v["mute"].as_bool().unwrap_or(false),
            speaking: false,
            id,
        })
    }
}

impl Room {
    /// `null` means there is no call.
    pub fn parse(v: &Value) -> Option<Self> {
        Some(Self {
            id: text(&v["id"])?,
            name: text(&v["name"]).unwrap_or_default(),
            guild_id: text(&v["guild_id"]),
            guild_name: String::new(),
            guild_icon: None,
            people: v["voice_states"]
                .as_array()
                .map(|a| a.iter().filter_map(Person::parse).collect())
                .unwrap_or_default(),
        })
    }
}

impl State {
    pub fn voice(&self) -> Voice {
        Voice {
            mute: self.mute,
            deaf: self.deaf,
        }
    }

    pub fn set_voice(&mut self, v: &Value) {
        if let Some(m) = v["mute"].as_bool() {
            self.mute = m;
        }
        if let Some(d) = v["deaf"].as_bool() {
            self.deaf = d;
        }
    }

    pub fn apply(&mut self, event: &str, data: &Value) -> After {
        match event {
            "VOICE_SETTINGS_UPDATE" => self.set_voice(data),
            "VOICE_CHANNEL_SELECT" => return After::ReloadRoom,
            "VOICE_CONNECTION_STATUS" => {
                self.ping = data["last_ping"]
                    .as_f64()
                    .or_else(|| data["average_ping"].as_f64())
                    .filter(|p| *p > 0.0)
                    .map(|p| p.round() as u32)
            }
            "SPEAKING_START" | "SPEAKING_STOP" => {
                if let Some(p) = self.person(&data["user_id"]) {
                    p.speaking = event == "SPEAKING_START";
                }
            }
            "VOICE_STATE_CREATE" | "VOICE_STATE_UPDATE" => {
                let (Some(room), Some(mut new)) = (&mut self.room, Person::parse(data)) else {
                    return After::Nothing;
                };
                match room.people.iter_mut().find(|p| p.id == new.id) {
                    Some(old) => {
                        new.speaking = old.speaking && !new.muted;
                        *old = new;
                    }
                    None => room.people.push(new),
                }
            }
            "VOICE_STATE_DELETE" => {
                if let Some(room) = &mut self.room {
                    room.people
                        .retain(|p| Some(p.id.as_str()) != data["user"]["id"].as_str());
                }
            }
            "VIDEO_STATE_UPDATE" => self.camera = data["active"].as_bool().unwrap_or(false),
            "SCREENSHARE_STATE_UPDATE" => {
                let app = || audio::app_name(&procs::path_of(data["pid"].as_u64()? as u32)?).into();
                let name = text(&data["application"]["name"])
                    .or_else(app)
                    .unwrap_or_else(|| "your screen".into());
                self.sharing = (data["active"] == true).then_some(name);
            }
            _ => {}
        }
        After::Nothing
    }

    fn person(&mut self, id: &Value) -> Option<&mut Person> {
        let id = id.as_str()?;
        self.room.as_mut()?.people.iter_mut().find(|p| p.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn who(id: &str, muted: bool) -> Value {
        json!({"nick": format!("n{id}"), "mute": false, "volume": 100,
               "voice_state": {"self_mute": muted}, "user": {"id": id, "username": "u", "avatar": "abc"}})
    }
    fn in_room() -> State {
        let room = json!({"id": "9", "name": "Room", "guild_id": "1", "voice_states": [who("1", false), who("2", true)]});
        State {
            room: Room::parse(&room),
            ..Default::default()
        }
    }

    #[test]
    fn reads_the_room() {
        let r = in_room().room.unwrap();
        assert_eq!((r.name.as_str(), r.people.len()), ("Room", 2));
        assert_eq!(r.people[0].volume, 100);
        assert!(r.people[1].muted);
        assert!(Room::parse(&Value::Null).is_none());
    }

    #[test]
    fn shows_where_people_are_or_the_main_room() {
        let room = |id: &str, n: usize| Room {
            id: id.into(),
            people: vec![Person::default(); n],
            ..Default::default()
        };
        let ids = |r: Vec<Room>| r.into_iter().map(|r| r.id).collect::<Vec<_>>();
        let some = vec![room("a", 0), room("b", 1), room("c", 3)];
        assert_eq!(ids(Server::choose(some, Some("a"))), ["c", "b"]);
        let none = vec![room("a", 0), room("b", 0)];
        assert_eq!(ids(Server::choose(none.clone(), Some("b"))), ["b"]);
        assert_eq!(ids(Server::choose(none.clone(), None)), ["a"]);
        assert_eq!(ids(Server::choose(none, Some("deleted"))), ["a"]);
        assert!(Server::choose(vec![], None).is_empty());
    }

    #[test]
    fn marks_who_is_speaking() {
        let mut s = in_room();
        s.apply("SPEAKING_START", &json!({"user_id": "1"}));
        assert!(s.room.as_ref().unwrap().people[0].speaking);
        s.apply("SPEAKING_STOP", &json!({"user_id": "1"}));
        assert!(!s.room.as_ref().unwrap().people[0].speaking);
        s.apply("SPEAKING_START", &json!({"user_id": "missing"}));
    }

    #[test]
    fn people_join_change_and_leave() {
        let mut s = in_room();
        s.apply("VOICE_STATE_CREATE", &who("3", false));
        s.apply("VOICE_STATE_UPDATE", &who("3", true));
        let r = s.room.as_ref().unwrap();
        assert_eq!(r.people.len(), 3);
        assert!(r.people[2].muted);
        s.apply("VOICE_STATE_DELETE", &who("3", true));
        assert_eq!(s.room.unwrap().people.len(), 2);
    }

    #[test]
    fn knows_if_sharing() {
        let mut s = in_room();
        s.apply(
            "SCREENSHARE_STATE_UPDATE",
            &json!({"active": true, "application": {"name": "CS2"}}),
        );
        assert_eq!(s.sharing.as_deref(), Some("CS2"));
        s.apply("SCREENSHARE_STATE_UPDATE", &json!({"active": false}));
        assert_eq!(s.sharing, None);
    }

    #[test]
    fn changing_rooms_asks_for_a_reload() {
        assert_eq!(
            in_room().apply("VOICE_CHANNEL_SELECT", &json!({"channel_id": null})),
            After::ReloadRoom
        );
    }
}
