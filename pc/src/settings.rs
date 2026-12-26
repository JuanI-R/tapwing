//! What is chosen on the PC: paired tablets, games, outputs and servers.
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio::sync::watch;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub devices: Vec<Device>,
    /// `None`: chosen automatically.
    pub games: Option<Vec<String>>,
    pub outputs: BTreeMap<String, OutputChoice>,
    /// Discord servers shown while not in a call.
    pub servers: Vec<Favorite>,
    /// The user accepted, in Discord, the permissions to see camera and screen.
    pub stream_access: bool,
    pub spotify: SpotifyAccount,
    pub discord: DiscordAccount,
}

/// Access each person creates on Discord's developer page.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscordAccount {
    pub client_id: String,
    /// Encrypted by Windows. `None`: not connected.
    pub secret: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpotifyAccount {
    pub client_id: String,
    /// Encrypted by Windows. `None`: not connected.
    pub token: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// Only the hash of the token is stored.
    pub hash: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputChoice {
    pub name: String,
    pub hidden: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Favorite {
    pub id: String,
    pub name: String,
    /// Room shown when nobody is around; the first one if missing.
    #[serde(default)]
    pub main: Option<String>,
}

pub struct Store {
    path: PathBuf,
    now: watch::Sender<Settings>,
}

impl Store {
    pub fn open(path: PathBuf) -> Result<Self> {
        let s = match std::fs::read(&path) {
            Ok(b) => serde_json::from_slice(&b)
                .with_context(|| format!("{} is damaged", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Settings::default(),
            Err(e) => return Err(e).with_context(|| format!("could not read {}", path.display())),
        };
        Ok(Self {
            path,
            now: watch::channel(s).0,
        })
    }

    pub fn get(&self) -> watch::Ref<'_, Settings> {
        self.now.borrow()
    }

    pub fn watch(&self) -> watch::Receiver<Settings> {
        self.now.subscribe()
    }

    /// Saves first, publishes after; if saving failed, nothing changes.
    pub fn update(&self, f: impl FnOnce(&mut Settings)) -> Result<()> {
        let mut new = self.get().clone();
        f(&mut new);
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&new)?).context("could not save")?;
        std::fs::rename(&tmp, &self.path).context("could not save")?;
        self.now.send_replace(new);
        Ok(())
    }

    /// Identifier of the device that owns this token.
    pub fn device(&self, token: &str) -> Option<String> {
        let h = hash(token);
        self.get()
            .devices
            .iter()
            .find(|d| d.hash == h)
            .map(|d| d.id.clone())
    }

    pub fn add_device(&self, name: &str) -> Result<String> {
        let token = random_hex(32)?;
        let d = Device {
            id: random_hex(6)?,
            name: name.into(),
            hash: hash(&token),
        };
        self.update(|s| s.devices.push(d))?;
        Ok(token)
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn hash(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

pub fn random_hex(n: usize) -> Result<String> {
    let mut b = vec![0; n];
    getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("no random numbers: {e}"))?;
    Ok(hex(&b))
}

/// 6-digit code requested on the PC and typed on the tablet.
#[derive(Default)]
pub struct Pairing(Mutex<Option<Code>>);

struct Code {
    digits: String,
    until: Instant,
    tries: u8,
}

pub const CODE_LIFE: Duration = Duration::from_secs(120);

impl Pairing {
    pub fn create(&self) -> Result<String> {
        let mut b = [0; 8];
        getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("no random numbers: {e}"))?;
        let digits = format!("{:06}", u64::from_le_bytes(b) % 1_000_000);
        *self.0.lock().unwrap() = Some(Code {
            digits: digits.clone(),
            until: Instant::now() + CODE_LIFE,
            tries: 5,
        });
        Ok(digits)
    }

    /// A code works only once.
    pub fn redeem(&self, typed: &str) -> Result<()> {
        self.redeem_at(typed, Instant::now())
    }

    fn redeem_at(&self, typed: &str, now: Instant) -> Result<()> {
        let mut slot = self.0.lock().unwrap();
        let Some(c) = slot.as_mut().filter(|c| now < c.until) else {
            *slot = None;
            bail!("That code expired. Get a new one on the PC.");
        };
        if c.digits == typed {
            *slot = None;
            return Ok(());
        }
        c.tries -= 1;
        if c.tries == 0 {
            *slot = None;
            bail!("Too many attempts. Get a new code on the PC.");
        }
        bail!("Wrong code. {} attempts left.", c.tries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_works_once_and_expires() {
        let p = Pairing::default();
        assert!(p.redeem("000000").is_err());
        let c = p.create().unwrap();
        assert_eq!(c.len(), 6);
        assert!(p.redeem(&c).is_ok());
        assert!(p.redeem(&c).is_err());
        let c = p.create().unwrap();
        assert!(p.redeem_at(&c, Instant::now() + CODE_LIFE).is_err());
        assert!(p.redeem(&c).is_err());
    }

    #[test]
    fn five_attempts_void_it() {
        let p = Pairing::default();
        let c = p.create().unwrap();
        for _ in 0..5 {
            assert!(p.redeem("x").is_err());
        }
        assert!(p.redeem(&c).is_err());
    }

    #[test]
    fn stores_the_hash_not_the_token() {
        let path = std::env::temp_dir().join(format!("tapwing-data-{}.json", std::process::id()));
        let s = Store::open(path.clone()).unwrap();
        let token = s.add_device("Tablet").unwrap();
        assert!(!std::fs::read_to_string(&path).unwrap().contains(&token));
        let again = Store::open(path.clone()).unwrap();
        let id = again.device(&token).unwrap();
        assert!(again.device("otro").is_none());
        again.update(|s| s.devices.retain(|d| d.id != id)).unwrap();
        assert!(again.device(&token).is_none());
        std::fs::remove_file(path).unwrap();
    }
}
