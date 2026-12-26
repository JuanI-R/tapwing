//! Master and per-app volume, live levels and sound output.
use crate::{gate::Gate, procs, Notices};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::mpsc,
    time::{Duration, Instant},
};
use tokio::sync::watch;
use windows::{
    core::{Interface, GUID, HRESULT, HSTRING, PCWSTR, PWSTR},
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Media::Audio::{
            eConsole, eMultimedia, eRender, AudioSessionStateExpired,
            Endpoints::{IAudioEndpointVolume, IAudioMeterInformation},
            IAudioSessionControl2, IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator,
            ISimpleAudioVolume, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
        },
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
            STGM_READ,
        },
    },
};

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Mixer {
    pub volume: u32,
    pub muted: bool,
    pub apps: Vec<App>,
    pub outputs: Vec<Output>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct App {
    /// The name in lowercase.
    pub id: String,
    pub name: String,
    pub volume: u32,
    pub muted: bool,
    #[serde(skip)]
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Output {
    pub id: String,
    pub name: String,
    pub current: bool,
}

/// Instant level from 0 to 100.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Levels {
    pub master: u32,
    pub apps: BTreeMap<String, u32>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Command {
    Master { percent: u32 },
    MasterMute { on: bool },
    App { app: String, percent: u32 },
    AppMute { app: String, on: bool },
    Output { id: String },
}

const FRAME: Duration = Duration::from_millis(66);

pub fn spawn(
    gate: Gate,
    out: watch::Sender<Mixer>,
    levels: watch::Sender<Levels>,
    notices: Notices,
) -> mpsc::Sender<Command> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let mut engine: Option<Engine> = None;
        let mut refreshed: Option<Instant> = None;
        gate.wait();
        loop {
            if refreshed.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
                refreshed = Some(Instant::now());
                let ok = match &mut engine {
                    Some(e) => e.refresh(),
                    None => Engine::new().map(|e| engine = Some(e)),
                };
                if ok.is_err() {
                    // No sound output, or it was unplugged: start over.
                    engine = None;
                }
                let now = engine.as_ref().map(Engine::mixer).unwrap_or_default();
                out.send_if_modified(|old| {
                    let changed = *old != now;
                    if changed {
                        old.clone_from(&now);
                    }
                    changed
                });
            }
            let now = engine.as_ref().map(Engine::levels).unwrap_or_default();
            levels.send_if_modified(|old| {
                let changed = *old != now;
                *old = now;
                changed
            });
            match rx.recv_timeout(FRAME) {
                Ok(first) => {
                    // Dragging sends many in a row: they are applied together.
                    for c in std::iter::once(first).chain(rx.try_iter()) {
                        if let Some(e) = &engine {
                            if let Err(e) = e.run(c) {
                                let _ = notices.send(format!("Sound: {e}"));
                            }
                        }
                    }
                    refreshed = None;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
            gate.wait();
        }
    });
    tx
}

struct Channel {
    pid: u32,
    path: String,
    volume: ISimpleAudioVolume,
    meter: IAudioMeterInformation,
}

struct Engine {
    devices: IMMDeviceEnumerator,
    id: String,
    manager: IAudioSessionManager2,
    master: IAudioEndpointVolume,
    meter: IAudioMeterInformation,
    channels: Vec<Channel>,
    outputs: Vec<Output>,
    state: Mixer,
}

impl Engine {
    fn new() -> Result<Self> {
        unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
            let mut e = Self {
                id: device_id(&device)?,
                manager: device.Activate(CLSCTX_ALL, None)?,
                master: device.Activate(CLSCTX_ALL, None)?,
                meter: device.Activate(CLSCTX_ALL, None)?,
                devices,
                channels: Vec::new(),
                outputs: Vec::new(),
                state: Mixer::default(),
            };
            e.refresh()?;
            Ok(e)
        }
    }

    fn refresh(&mut self) -> Result<()> {
        unsafe {
            if device_id(&self.devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?)? != self.id {
                bail!("the sound output changed");
            }
            let list = self.manager.GetSessionEnumerator()?;
            let mut channels = Vec::new();
            for i in 0..list.GetCount()? {
                let Ok(c) = list
                    .GetSession(i)
                    .and_then(|c| c.cast::<IAudioSessionControl2>())
                else {
                    continue;
                };
                // S_OK is the system sounds session.
                if c.IsSystemSoundsSession() == HRESULT(0)
                    || c.GetState()? == AudioSessionStateExpired
                {
                    continue;
                }
                let Ok(pid) = c.GetProcessId() else { continue };
                let known = self
                    .channels
                    .iter()
                    .find(|k| k.pid == pid)
                    .map(|k| k.path.clone());
                let Some(path) = known.or_else(|| procs::path_of(pid)) else {
                    continue;
                };
                channels.push(Channel {
                    pid,
                    path,
                    volume: c.cast()?,
                    meter: c.cast()?,
                });
            }
            self.channels = channels;
            self.outputs = self.read_outputs()?;
            let mut raw = Vec::new();
            for c in &self.channels {
                raw.push((
                    c.path.clone(),
                    pct(c.volume.GetMasterVolume()?),
                    c.volume.GetMute()?.as_bool(),
                ));
            }
            self.state = Mixer {
                volume: pct(self.master.GetMasterVolumeLevelScalar()?),
                muted: self.master.GetMute()?.as_bool(),
                apps: group(raw),
                outputs: self.outputs.clone(),
            };
        }
        Ok(())
    }

    fn mixer(&self) -> Mixer {
        self.state.clone()
    }

    fn levels(&self) -> Levels {
        let peak = |m: &IAudioMeterInformation| pct(unsafe { m.GetPeakValue() }.unwrap_or(0.0));
        let mut apps = BTreeMap::new();
        for c in &self.channels {
            let v = apps.entry(app_id(&c.path)).or_insert(0);
            *v = peak(&c.meter).max(*v);
        }
        Levels {
            master: peak(&self.meter),
            apps,
        }
    }

    fn run(&self, c: Command) -> Result<()> {
        let scalar = |p: u32| p.min(100) as f32 / 100.0;
        let none: *const GUID = std::ptr::null();
        unsafe {
            match c {
                Command::Master { percent } => self
                    .master
                    .SetMasterVolumeLevelScalar(scalar(percent), none)?,
                Command::MasterMute { on } => self.master.SetMute(on, none)?,
                Command::App { app, percent } => {
                    for c in self.of(&app) {
                        c.volume.SetMasterVolume(scalar(percent), none)?;
                    }
                }
                Command::AppMute { app, on } => {
                    for c in self.of(&app) {
                        c.volume.SetMute(on, none)?;
                    }
                }
                Command::Output { id } => {
                    if !self.outputs.iter().any(|o| o.id == id) {
                        bail!("that output is not connected");
                    }
                    set_default(&id)?;
                }
            }
        }
        Ok(())
    }

    fn of<'a>(&'a self, app: &'a str) -> impl Iterator<Item = &'a Channel> {
        self.channels.iter().filter(move |c| app_id(&c.path) == app)
    }

    fn read_outputs(&self) -> Result<Vec<Output>> {
        unsafe {
            let list = self
                .devices
                .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            let mut out = Vec::new();
            for i in 0..list.GetCount()? {
                let d = list.Item(i)?;
                let id = device_id(&d)?;
                let name = d
                    .OpenPropertyStore(STGM_READ)?
                    .GetValue(&PKEY_Device_FriendlyName)?
                    .to_string();
                out.push(Output {
                    current: id == self.id,
                    id,
                    name,
                });
            }
            Ok(out)
        }
    }
}

fn pct(v: f32) -> u32 {
    (v * 100.0).round().clamp(0.0, 100.0) as u32
}

unsafe fn device_id(d: &IMMDevice) -> Result<String> {
    let p: PWSTR = d.GetId()?;
    let s = p.to_string();
    CoTaskMemFree(Some(p.0.cast()));
    s.context("invalid output identifier")
}

/// One program can have several executables (Riot has two), so it is
/// identified by the name shown to the user.
fn app_id(path: &str) -> String {
    app_name(path).to_lowercase()
}

pub fn app_name(path: &str) -> String {
    let stem = Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    match stem.to_lowercase().as_str() {
        "steamwebhelper" | "steam" => "Steam".into(),
        "leagueclientuxrender" | "leagueclientux" | "leagueclient" => "LoL client".into(),
        "riotclientservices" | "riot client" => "Riot".into(),
        "msedge" => "Edge".into(),
        "cs2" => "Counter-Strike 2".into(),
        "explorer" => "Windows".into(),
        _ => {
            let mut c = stem.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect())
                .unwrap_or_default()
        }
    }
}

/// Merges the sessions of one program (Discord opens two).
/// Muted only if all of them are; the highest volume is shown.
fn group(raw: Vec<(String, u32, bool)>) -> Vec<App> {
    let mut apps: Vec<App> = Vec::new();
    for (path, volume, muted) in raw {
        let id = app_id(&path);
        match apps.iter_mut().find(|a| a.id == id) {
            Some(a) => {
                a.volume = a.volume.max(volume);
                a.muted &= muted;
            }
            None => apps.push(App {
                id,
                name: app_name(&path),
                volume,
                muted,
                path,
            }),
        }
    }
    apps.sort_by(|a, b| a.name.cmp(&b.name));
    apps
}

/// Undocumented Windows interface, the one the sound panel itself uses.
/// Only `set_default` is called; the rest hold their place in the table.
#[windows_core::interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: windows_core::IUnknown {
    unsafe fn r0(&self) -> HRESULT;
    unsafe fn r1(&self) -> HRESULT;
    unsafe fn r2(&self) -> HRESULT;
    unsafe fn r3(&self) -> HRESULT;
    unsafe fn r4(&self) -> HRESULT;
    unsafe fn r5(&self) -> HRESULT;
    unsafe fn r6(&self) -> HRESULT;
    unsafe fn r7(&self) -> HRESULT;
    unsafe fn r8(&self) -> HRESULT;
    unsafe fn r9(&self) -> HRESULT;
    unsafe fn set_default(&self, id: PCWSTR, role: i32) -> HRESULT;
}

fn set_default(id: &str) -> Result<()> {
    const POLICY: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    let id = HSTRING::from(id);
    unsafe {
        let p: IPolicyConfig = CoCreateInstance(&POLICY, None, CLSCTX_ALL)?;
        // The communications role is left alone: Discord may have its own.
        for role in [eConsole, eMultimedia] {
            p.set_default(PCWSTR(id.as_ptr()), role.0).ok()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_sessions_of_one_program() {
        let d = r"C:\x\Discord.exe".to_string();
        let g = group(vec![
            (d.clone(), 20, true),
            (r"C:\y\brave.exe".into(), 43, false),
            (d, 21, false),
        ]);
        assert_eq!(g.len(), 2);
        assert_eq!((g[0].name.as_str(), g[1].id.as_str()), ("Brave", "discord"));
        assert_eq!((g[1].volume, g[1].muted), (21, false));
    }

    #[test]
    fn merges_both_riot_executables() {
        let g = group(vec![
            (r"C:\r\RiotClientServices.exe".into(), 100, false),
            (r"C:\r\Riot Client.exe".into(), 3, false),
        ]);
        assert_eq!((g.len(), g[0].id.as_str()), (1, "riot"));
    }
}
