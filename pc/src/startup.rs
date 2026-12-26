//! Automatic start when signing in to Windows. Not a service: those run
//! isolated from the desktop and could not use Discord or open games.
use anyhow::{Context, Result};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::System::Registry::{
        RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
    },
};

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: PCWSTR = w!("Tapwing");

fn command() -> Result<HSTRING> {
    Ok(HSTRING::from(format!(
        "\"{}\"",
        std::env::current_exe()?.display()
    )))
}

/// Only counts if it points to this program.
pub fn enabled() -> bool {
    let mut buf = [0u16; 1024];
    let mut size = std::mem::size_of_val(&buf) as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN,
            NAME,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    let len = (size as usize / 2).saturating_sub(1);
    r.is_ok()
        && command().is_ok_and(|c| {
            c.to_string_lossy()
                .eq_ignore_ascii_case(&String::from_utf16_lossy(&buf[..len]))
        })
}

pub fn set(on: bool) -> Result<()> {
    if on {
        let text: Vec<u16> = command()?.iter().copied().chain([0]).collect();
        let size = (text.len() * 2) as u32;
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                NAME,
                REG_SZ.0 as _,
                Some(text.as_ptr().cast()),
                size,
            )
        }
        .ok()
        .context("Windows did not allow turning on automatic start")
    } else if enabled() {
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME) }
            .ok()
            .context("Windows did not allow turning off automatic start")
    } else {
        Ok(())
    }
}
