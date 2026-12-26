//! Running processes and where their program is.
use std::{collections::HashMap, mem::size_of};
use windows::{
    core::PWSTR,
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            Threading::{
                OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
    },
};

struct Owned(HANDLE);
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub fn path_of(pid: u32) -> Option<String> {
    unsafe {
        let h = Owned(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
            .ok()?;
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// Remembers each process path to avoid asking again.
#[derive(Default)]
pub struct Procs {
    known: HashMap<(u32, String), Option<String>>,
}

impl Procs {
    /// Lowercase paths of everything that is running.
    pub fn paths(&mut self) -> Vec<(u32, &str)> {
        let mut now = HashMap::with_capacity(self.known.len());
        for key in snapshot() {
            let path = match self.known.remove(&key) {
                Some(p) => p,
                None => path_of(key.0).map(|p| p.to_lowercase()),
            };
            now.insert(key, path);
        }
        self.known = now;
        self.known
            .iter()
            .filter_map(|((pid, _), p)| Some((*pid, p.as_deref()?)))
            .collect()
    }
}

fn snapshot() -> Vec<(u32, String)> {
    let mut out = Vec::with_capacity(400);
    unsafe {
        let Ok(h) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        let h = Owned(h);
        let mut e = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(h.0, &mut e);
        while ok.is_ok() {
            let n = e
                .szExeFile
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(e.szExeFile.len());
            out.push((e.th32ProcessID, String::from_utf16_lossy(&e.szExeFile[..n])));
            ok = Process32NextW(h.0, &mut e);
        }
    }
    out
}
