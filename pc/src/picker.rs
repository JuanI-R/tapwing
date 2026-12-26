//! Drives the "Share your screen" picker in Discord's window.
//!
//! Discord offers no other way to share a monitor. Its buttons are pressed
//! through accessibility, without moving the mouse. Nothing depends on the
//! language, but a Discord update can change the layout: at the slightest
//! doubt it says so and touches nothing.
use crate::desktop;
use anyhow::{bail, Context, Result};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use windows::{
    core::Interface,
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        System::{
            Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED},
            Variant::VARIANT,
        },
        UI::{
            Accessibility::{
                CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern,
                IUIAutomationSelectionItemPattern, IUIAutomationTogglePattern,
                TreeScope_Descendants, UIA_ButtonControlTypeId, UIA_ControlTypePropertyId,
                UIA_InvokePatternId, UIA_SelectionItemPatternId, UIA_TabItemControlTypeId,
                UIA_TogglePatternId, UIA_CONTROLTYPE_ID,
            },
            WindowsAndMessaging::{
                GetSystemMetrics, IsIconic, PostMessageW, ShowWindow, SM_CMONITORS,
                SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, WM_KEYDOWN, WM_KEYUP,
            },
        },
    },
};

static BUSY: Mutex<()> = Mutex::new(());

struct Discord {
    auto: IUIAutomation,
    window: IUIAutomationElement,
    id: u64,
}

/// Opens the picker and brings it to the front to choose on the PC.
pub fn open() -> Result<()> {
    let _one = BUSY
        .try_lock()
        .ok()
        .context("the picker is already opening")?;
    let d = Discord::find()?;
    // While minimized, Discord is frozen: show it first.
    desktop::focus(d.id);
    d.open_picker()
}

/// Shares the first monitor. The caller confirms that Discord reports the start.
pub fn share_first_screen() -> Result<()> {
    quietly(|d| d.pick_first_screen())
}

/// Shares any window. Discord's own command only handles games well; other
/// apps must be chosen in its picker, by title.
pub fn share_window(id: u64) -> Result<()> {
    let target = HWND(id as *mut _);
    // Minimized windows are not listed in the picker.
    if unsafe { IsIconic(target) }.as_bool() {
        let _ = unsafe { ShowWindow(target, SW_SHOWNOACTIVATE) };
        std::thread::sleep(Duration::from_millis(400));
    }
    quietly(|d| d.pick_window(id))
}

/// Uses the picker without taking focus from the game, and leaves Discord as it was.
fn quietly(pick: impl FnOnce(&Discord) -> Result<()>) -> Result<()> {
    let _one = BUSY
        .try_lock()
        .ok()
        .context("the picker is already opening")?;
    let d = Discord::find()?;
    // While minimized, Discord is frozen: show it for a moment.
    let window = HWND(d.id as *mut _);
    let minimized = unsafe { IsIconic(window) }.as_bool();
    if minimized {
        let _ = unsafe { ShowWindow(window, SW_SHOWNOACTIVATE) };
    }
    let r = pick(&d);
    if r.is_err() {
        d.close_picker();
    }
    if minimized {
        // Give Discord a moment to finish starting the stream.
        std::thread::sleep(Duration::from_millis(1500));
        let _ = unsafe { ShowWindow(window, SW_SHOWMINNOACTIVE) };
    }
    r
}

const CHANGED: &str = "Discord changed its sharing window; use Discord on the PC";

/// While the tab loads, apps are still listed: only valid if there is
/// one source per monitor, numbered "Screen 1", "Pantalla 2", etc.
fn are_screens(names: &[String], monitors: usize) -> bool {
    !names.is_empty()
        && names.len() == monitors
        && names
            .iter()
            .enumerate()
            .all(|(i, n)| n.split_whitespace().last() == Some((i + 1).to_string().as_str()))
}

fn wait<T>(limit: Duration, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    let start = Instant::now();
    loop {
        if let Some(v) = f() {
            return Some(v);
        }
        if start.elapsed() > limit {
            return None;
        }
        std::thread::sleep(Duration::from_millis(120));
    }
}

fn press(e: &IUIAutomationElement) -> Result<()> {
    unsafe {
        let p: IUIAutomationInvokePattern = e.GetCurrentPattern(UIA_InvokePatternId)?.cast()?;
        Ok(p.Invoke()?)
    }
}

#[derive(Debug, PartialEq)]
enum Match {
    None,
    One(usize),
    Many,
}

/// With two windows of the same title, never guess: it could share the wrong one.
fn only(names: &[String], title: &str) -> Match {
    let mut same = names
        .iter()
        .enumerate()
        .filter(|(_, n)| n.trim() == title.trim());
    match (same.next(), same.next()) {
        (None, _) => Match::None,
        (Some((i, _)), None) => Match::One(i),
        _ => Match::Many,
    }
}

fn name(e: &IUIAutomationElement) -> String {
    unsafe { e.CurrentName() }
        .map(|s| s.display().to_string())
        .unwrap_or_default()
}

fn class(e: &IUIAutomationElement) -> String {
    unsafe { e.CurrentClassName() }
        .map(|s| s.display().to_string())
        .unwrap_or_default()
}

impl Discord {
    fn pick_first_screen(&self) -> Result<()> {
        self.open_picker()?;
        let monitors = unsafe { GetSystemMetrics(SM_CMONITORS) } as usize;
        self.select_tab(1)?;
        let first = wait(Duration::from_secs(5), || {
            let s = self.sources().ok()?;
            let names: Vec<String> = s.iter().map(name).collect();
            are_screens(&names, monitors).then(|| s.into_iter().next())?
        })
        .context("the monitors did not show up; choose on the PC")?;
        press(&first)
    }

    fn pick_window(&self, id: u64) -> Result<()> {
        self.open_picker()?;
        self.select_tab(0)?;
        // The title can change meanwhile (a tab, a song): always compare
        // with the current one.
        let mut twins = false;
        let found = wait(Duration::from_secs(5), || {
            let title = desktop::title(id)?;
            let sources = self.sources().ok()?;
            let names: Vec<String> = sources.iter().map(name).collect();
            match only(&names, &title) {
                Match::One(i) => sources.into_iter().nth(i),
                Match::None => None,
                Match::Many => {
                    twins = true;
                    None
                }
            }
        });
        match found {
            Some(s) => press(&s),
            None if twins => {
                bail!("several windows have the same name; use Choose in Discord")
            }
            None => bail!("Discord does not offer that window; use Choose in Discord"),
        }
    }

    /// Tabs: applications, screens and devices.
    fn select_tab(&self, n: usize) -> Result<()> {
        let tabs = self.all(UIA_TabItemControlTypeId)?;
        let tab = tabs.get(n).context(CHANGED)?;
        unsafe {
            let p: IUIAutomationSelectionItemPattern =
                tab.GetCurrentPattern(UIA_SelectionItemPatternId)?.cast()?;
            Ok(p.Select()?)
        }
    }

    /// Escape, sent only to Discord's window and only if a picker is open.
    fn close_picker(&self) {
        if self.is_open() {
            let window = Some(HWND(self.id as *mut _));
            unsafe {
                let _ = PostMessageW(window, WM_KEYDOWN, WPARAM(0x1b), LPARAM(0x0001_0001));
                let _ = PostMessageW(window, WM_KEYUP, WPARAM(0x1b), LPARAM(0xC001_0001));
            }
        }
    }

    fn find() -> Result<Self> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let id = desktop::discord().context("open the Discord window on the PC")?;
            let auto: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL)?;
            let window = auto.ElementFromHandle(HWND(id as *mut _))?;
            Ok(Self { auto, window, id })
        }
    }

    fn all(&self, kind: UIA_CONTROLTYPE_ID) -> Result<Vec<IUIAutomationElement>> {
        unsafe {
            let c = self
                .auto
                .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(kind.0))?;
            let l = self.window.FindAll(TreeScope_Descendants, &c)?;
            (0..l.Length()?).map(|i| Ok(l.GetElement(i)?)).collect()
        }
    }

    fn sources(&self) -> Result<Vec<IUIAutomationElement>> {
        Ok(self
            .all(UIA_ButtonControlTypeId)?
            .into_iter()
            .filter(|b| class(b).starts_with("source_"))
            .collect())
    }

    fn is_open(&self) -> bool {
        self.sources().is_ok_and(|s| !s.is_empty())
            && self
                .all(UIA_TabItemControlTypeId)
                .is_ok_and(|t| t.len() >= 2)
    }

    fn open_picker(&self) -> Result<()> {
        if self.is_open() {
            return Ok(());
        }
        // Discord only builds its accessibility information when asked.
        let button = wait(Duration::from_secs(3), || self.share_button()).context(CHANGED)?;
        unsafe { button.Toggle()? };
        wait(Duration::from_secs(5), || self.is_open().then_some(())).context(CHANGED)
    }

    /// The call panel has three identical, unnamed buttons in a row:
    /// camera, share and activities. Share is the middle one.
    fn share_button(&self) -> Option<IUIAutomationTogglePattern> {
        let buttons = self.all(UIA_ButtonControlTypeId).ok()?;
        let looks: Vec<(String, bool)> = buttons
            .iter()
            .map(|b| (class(b), name(b).is_empty()))
            .collect();
        let i = middle_of_three(&looks)?;
        unsafe {
            buttons[i]
                .GetCurrentPattern(UIA_TogglePatternId)
                .ok()?
                .cast()
                .ok()
        }
    }
}

/// Only if there is a single trio of identical unnamed buttons.
fn middle_of_three(b: &[(String, bool)]) -> Option<usize> {
    let mut found = b
        .windows(3)
        .enumerate()
        .filter(|(_, w)| !w[0].0.is_empty() && w.iter().all(|x| x.1 && same(&x.0, &w[0].0)));
    let (i, _) = found.next()?;
    found.next().is_none().then_some(i + 1)
}

fn same(a: &str, b: &str) -> bool {
    a.split_whitespace().next() == b.split_whitespace().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_a_list_of_monitors() {
        let l = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(are_screens(&l(&["Screen 1", "Screen 2"]), 2));
        assert!(are_screens(&l(&["Pantalla 1"]), 1));
        assert!(!are_screens(&l(&["Counter-Strike 2", "Spotify"]), 2));
        assert!(!are_screens(&l(&["Screen 1", "Screen 2"]), 3));
        assert!(!are_screens(&[], 0));
    }

    #[test]
    fn picks_only_the_requested_window() {
        let l = ["Spotify", "New Tab - Brave", "Spotify Free", "Chat", "Chat"].map(String::from);
        assert_eq!(only(&l, "Spotify"), Match::One(0));
        assert_eq!(only(&l, "New Tab - Brave "), Match::One(1));
        assert_eq!(only(&l, "Notes"), Match::None);
        assert_eq!(only(&l, "Chat"), Match::Many);
    }

    #[test]
    fn recognizes_the_share_button() {
        let b = |c: &str, empty| (c.to_string(), empty);
        let panel = [
            b("x", true),
            b("btn a", true),
            b("btn b", true),
            b("btn a", true),
            b("btn a", false),
        ];
        assert_eq!(middle_of_three(&panel), Some(2));
        assert_eq!(middle_of_three(&panel[..3]), None);
        let twice = [panel.clone(), panel].concat();
        assert_eq!(middle_of_three(&twice), None);
    }
}
