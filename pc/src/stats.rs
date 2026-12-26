//! CPU, memory, disk and graphics card.
use crate::gate::Gate;
use serde::Serialize;
use serde_json::Value;
use std::{
    ffi::c_void,
    time::{Duration, Instant},
};
use tokio::sync::watch;
use windows::{
    core::{s, w},
    Win32::{
        Foundation::{FILETIME, HMODULE},
        Storage::FileSystem::GetDiskFreeSpaceExW,
        System::{
            LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
            SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
            Threading::GetSystemTimes,
        },
    },
};

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Stats {
    pub cpu: u32,
    pub cpu_temp: Option<u32>,
    pub gpu: Option<u32>,
    pub gpu_temp: Option<u32>,
    pub ram: Usage,
    pub disk: Usage,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Usage {
    pub percent: u32,
    pub used_gb: f32,
    pub total_gb: f32,
}

impl Usage {
    fn new(used: u64, total: u64) -> Self {
        let gb = |b: u64| (b as f64 / (1u64 << 30) as f64 * 10.0).round() as f32 / 10.0;
        Self {
            percent: percent(used, total),
            used_gb: gb(used),
            total_gb: gb(total),
        }
    }
}

fn percent(part: u64, total: u64) -> u32 {
    if total == 0 {
        0
    } else {
        ((part as f64 / total as f64 * 100.0).round() as u32).min(100)
    }
}

pub fn spawn(gate: Gate, out: watch::Sender<Stats>) {
    std::thread::spawn(move || {
        let gpu = Nvml::load();
        let mut cpu = Cpu::default();
        let mut lhm = Lhm::default();
        let mut disk: Option<(Instant, Usage)> = None;
        gate.wait();
        cpu.read();
        loop {
            gate.pause(Duration::from_secs(1));
            if disk
                .as_ref()
                .is_none_or(|(t, _)| t.elapsed() > Duration::from_secs(30))
            {
                disk = Some((Instant::now(), read_disk()));
            }
            out.send_replace(Stats {
                cpu: cpu.read(),
                cpu_temp: lhm.read(),
                gpu: gpu.as_ref().and_then(Nvml::load_percent),
                gpu_temp: gpu.as_ref().and_then(Nvml::temperature),
                ram: read_ram(),
                disk: disk.as_ref().map(|d| d.1.clone()).unwrap_or_default(),
            });
        }
    });
}

#[derive(Default)]
struct Cpu {
    idle: u64,
    total: u64,
}

impl Cpu {
    fn read(&mut self) -> u32 {
        let (mut idle, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        if unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.is_err() {
            return 0;
        }
        let n = |t: FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
        // Kernel time already includes idle time.
        self.advance(n(idle), n(kernel) + n(user))
    }

    fn advance(&mut self, idle: u64, total: u64) -> u32 {
        let (di, dt) = (
            idle.saturating_sub(self.idle),
            total.saturating_sub(self.total),
        );
        (self.idle, self.total) = (idle, total);
        percent(dt.saturating_sub(di), dt)
    }
}

fn read_ram() -> Usage {
    let mut m = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    if unsafe { GlobalMemoryStatusEx(&mut m) }.is_err() {
        return Usage::default();
    }
    Usage::new(m.ullTotalPhys - m.ullAvailPhys, m.ullTotalPhys)
}

fn read_disk() -> Usage {
    let (mut total, mut free) = (0, 0);
    if unsafe { GetDiskFreeSpaceExW(w!("C:\\"), None, Some(&mut total), Some(&mut free)) }.is_err()
    {
        return Usage::default();
    }
    Usage::new(total - free, total)
}

/// NVIDIA driver library. With another brand of card, it is not loaded.
struct Nvml {
    device: *mut c_void,
    usage: unsafe extern "C" fn(*mut c_void, *mut [u32; 2]) -> i32,
    temp: unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32,
}

impl Nvml {
    fn load() -> Option<Self> {
        unsafe {
            let lib: HMODULE =
                LoadLibraryExW(w!("nvml.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            // Signatures taken from nvml.h; the library stays loaded until exit.
            type Init = unsafe extern "C" fn() -> i32;
            type ByIndex = unsafe extern "C" fn(u32, *mut *mut c_void) -> i32;
            let init: Init = std::mem::transmute(GetProcAddress(lib, s!("nvmlInit_v2"))?);
            let by_index: ByIndex =
                std::mem::transmute(GetProcAddress(lib, s!("nvmlDeviceGetHandleByIndex_v2"))?);
            type Rates = unsafe extern "C" fn(*mut c_void, *mut [u32; 2]) -> i32;
            type Temp = unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32;
            let usage: Rates =
                std::mem::transmute(GetProcAddress(lib, s!("nvmlDeviceGetUtilizationRates"))?);
            let temp: Temp =
                std::mem::transmute(GetProcAddress(lib, s!("nvmlDeviceGetTemperature"))?);
            let mut device = std::ptr::null_mut();
            (init() == 0 && by_index(0, &mut device) == 0).then_some(Self {
                device,
                usage,
                temp,
            })
        }
    }

    fn load_percent(&self) -> Option<u32> {
        let mut u = [0; 2]; // card, memory
        (unsafe { (self.usage)(self.device, &mut u) } == 0).then_some(u[0])
    }

    fn temperature(&self) -> Option<u32> {
        let mut t = 0;
        (unsafe { (self.temp)(self.device, 0, &mut t) } == 0).then_some(t)
    }
}

/// CPU temperature, only while LibreHardwareMonitor is running.
#[derive(Default)]
struct Lhm {
    retry: Option<Instant>,
}

impl Lhm {
    fn read(&mut self) -> Option<u32> {
        if self.retry.is_some_and(|t| Instant::now() < t) {
            return None;
        }
        let r = ureq::get("http://127.0.0.1:8085/data.json")
            .timeout(Duration::from_millis(400))
            .call();
        let temp = r
            .ok()
            .and_then(|r| r.into_json::<Value>().ok())
            .and_then(|v| {
                sensor(&v, "Temperatures", "Core (Tctl/Tdie)")
                    .or_else(|| sensor(&v, "Temperatures", "CPU Package"))
            });
        self.retry = temp
            .is_none()
            .then(|| Instant::now() + Duration::from_secs(30));
        temp
    }
}

fn sensor(node: &Value, group: &str, name: &str) -> Option<u32> {
    node["Children"].as_array()?.iter().find_map(|c| {
        if node["Text"] == group && c["Text"] == name {
            let v = c["Value"]
                .as_str()?
                .split_whitespace()
                .next()?
                .replace(',', ".");
            return Some(v.parse::<f32>().ok()?.round() as u32);
        }
        sensor(c, group, name)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn computes_cpu_between_two_readings() {
        let mut c = Cpu::default();
        c.advance(100, 1000);
        assert_eq!(c.advance(175, 1100), 25);
        assert_eq!(c.advance(175, 1100), 0);
    }

    #[test]
    fn finds_the_temperature() {
        let v = json!({"Text": "PC", "Children": [{"Text": "Ryzen", "Children": [
            {"Text": "Temperatures", "Children": [{"Text": "Core (Tctl/Tdie)", "Value": "61,6 °C"}]}]}]});
        assert_eq!(sensor(&v, "Temperatures", "Core (Tctl/Tdie)"), Some(62));
        assert_eq!(sensor(&v, "Load", "CPU"), None);
    }
}
