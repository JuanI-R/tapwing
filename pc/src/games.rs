//! Installed Steam and Riot games, their artwork and which are running.
use crate::{gate::Gate, procs::Procs};
use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use tokio::sync::watch;
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{
        System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ},
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    },
};

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Game {
    pub id: String,
    pub name: String,
    pub running: bool,
    /// Seconds since 1970; 0 if unknown.
    pub last_played: u64,
    #[serde(skip)]
    pub dir: String,
    #[serde(skip)]
    pub art: Art,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Art {
    pub hero: Option<PathBuf>,
    pub logo: Option<PathBuf>,
    pub cover: Option<PathBuf>,
}

const RIOT: &str = r"C:\ProgramData\Riot Games";

pub fn spawn(gate: Gate, out: watch::Sender<Vec<Game>>) {
    std::thread::spawn(move || {
        let mut procs = Procs::default();
        let mut games = Vec::new();
        let mut scanned: Option<Instant> = None;
        gate.wait();
        loop {
            if scanned.is_none_or(|t| t.elapsed() > Duration::from_secs(300)) {
                games = installed();
                scanned = Some(Instant::now());
            }
            let open = procs.paths();
            for g in &mut games {
                g.running = open.iter().any(|(_, p)| inside(p, &g.dir));
            }
            out.send_if_modified(|old| {
                let changed = *old != games;
                if changed {
                    old.clone_from(&games);
                }
                changed
            });
            gate.pause(Duration::from_secs(3));
        }
    });
}

/// Everything installed, most recently played first.
pub fn installed() -> Vec<Game> {
    let mut all = steam_path().map(|p| steam(&p)).unwrap_or_default();
    all.extend(riot(Path::new(RIOT)));
    all.sort_by(|a, b| {
        b.last_played
            .cmp(&a.last_played)
            .then_with(|| a.name.cmp(&b.name))
    });
    all
}

/// Opens a game by its identifier; never takes paths or commands.
pub fn launch(id: &str) -> Result<()> {
    if !installed().iter().any(|g| g.id == id) {
        bail!("that game is not installed");
    }
    match id.split_once(':') {
        Some(("steam", app)) => {
            let url = HSTRING::from(format!("steam://rungameid/{app}"));
            let r = unsafe {
                ShellExecuteW(
                    None,
                    w!("open"),
                    &url,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    SW_SHOWNORMAL,
                )
            };
            if r.0 as isize <= 32 {
                bail!("Windows could not open Steam");
            }
        }
        Some(("riot", product)) => {
            let raw = fs::read_to_string(Path::new(RIOT).join("RiotClientInstalls.json"))?;
            let v: serde_json::Value = serde_json::from_str(&raw)?;
            let exe = v["rc_live"]
                .as_str()
                .or(v["rc_default"].as_str())
                .context("the Riot client was not found")?;
            Command::new(exe)
                .args([
                    format!("--launch-product={product}"),
                    "--launch-patchline=live".into(),
                ])
                .spawn()?;
        }
        _ => bail!("unknown game"),
    }
    Ok(())
}

pub fn inside(path: &str, dir: &str) -> bool {
    !dir.is_empty() && path.strip_prefix(dir).is_some_and(|r| r.starts_with('\\'))
}

fn normal(dir: &str) -> String {
    dir.replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

fn steam_path() -> Option<PathBuf> {
    let mut buf = [0u16; 512];
    let mut size = size_of_val(&buf) as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Valve\\Steam"),
            w!("SteamPath"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    r.ok().ok()?;
    let n = buf.iter().position(|c| *c == 0)?;
    Some(String::from_utf16_lossy(&buf[..n]).into())
}

/// Key and value pairs of a Steam file, ignoring nesting.
fn vdf(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let mut parts = l.trim().strip_prefix('"')?.splitn(2, "\"\t\t\"");
            let (k, v) = (parts.next()?, parts.next()?);
            Some((k.into(), v.strip_suffix('"')?.replace("\\\\", "\\")))
        })
        .collect()
}

fn steam(root: &Path) -> Vec<Game> {
    let read = |p: PathBuf| fs::read_to_string(p).map(|t| vdf(&t)).unwrap_or_default();
    let mut out = Vec::new();
    for (key, lib) in read(root.join("steamapps/libraryfolders.vdf")) {
        if key != "path" {
            continue;
        }
        let apps = Path::new(&lib).join("steamapps");
        for f in fs::read_dir(&apps).into_iter().flatten().flatten() {
            let name = f.file_name();
            if !name.to_string_lossy().starts_with("appmanifest_") {
                continue;
            }
            let m = read(f.path());
            let get = |k: &str| {
                m.iter()
                    .find(|(n, _)| n == k)
                    .map(|(_, v)| v.as_str())
                    .unwrap_or("")
            };
            let installed = get("StateFlags").parse::<u32>().is_ok_and(|f| f & 4 != 0);
            let app = get("appid");
            if !installed
                || app == "228980"
                || get("installdir").is_empty()
                || !app.bytes().all(|b| b.is_ascii_digit())
            {
                continue;
            }
            out.push(Game {
                id: format!("steam:{app}"),
                name: get("name").into(),
                running: false,
                last_played: get("LastPlayed").parse().unwrap_or(0),
                dir: normal(
                    &apps
                        .join("common")
                        .join(get("installdir"))
                        .to_string_lossy(),
                ),
                art: steam_art(&root.join("appcache/librarycache").join(app)),
            });
        }
    }
    out
}

/// Steam keeps artwork loose or in one folder per image.
fn steam_art(dir: &Path) -> Art {
    let mut files = Vec::new();
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            files.extend(
                fs::read_dir(p)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.path()),
            );
        } else {
            files.push(p);
        }
    }
    let find = |names: &[&str]| {
        names.iter().find_map(|n| {
            files
                .iter()
                .find(|p| p.file_name().is_some_and(|f| f == *n))
                .cloned()
        })
    };
    Art {
        hero: find(&["library_hero.jpg"]),
        logo: find(&["logo.png"]),
        cover: find(&[
            "library_capsule.jpg",
            "library_600x900.jpg",
            "library_header.jpg",
            "header.jpg",
        ]),
    }
}

fn riot(root: &Path) -> Vec<Game> {
    let mut out = Vec::new();
    for d in fs::read_dir(root.join("Metadata"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let folder = d.file_name().to_string_lossy().into_owned();
        let Some(product) = folder.strip_suffix(".live") else {
            continue;
        };
        let Ok(yaml) = fs::read_to_string(d.path().join(format!("{folder}.product_settings.yaml")))
        else {
            continue;
        };
        let get = |k: &str| {
            yaml.lines().find_map(|l| {
                Some(
                    l.strip_prefix(k)?
                        .strip_prefix(':')?
                        .trim()
                        .trim_matches('"')
                        .to_string(),
                )
            })
        };
        let Some(path) = get("product_install_full_path").filter(|p| Path::new(p).is_dir()) else {
            continue;
        };
        let name = match product {
            "league_of_legends" => "League of Legends".into(),
            "teamfighttactics" => "Teamfight Tactics".into(),
            "valorant" => "VALORANT".into(),
            _ => get("shortcut_name")
                .map(|s| s.trim_end_matches(".lnk").to_string())
                .unwrap_or_else(|| product.into()),
        };
        let icon = d.path().join(format!("{folder}.ico"));
        out.push(Game {
            id: format!("riot:{product}"),
            name,
            running: false,
            last_played: 0,
            dir: normal(&path),
            art: Art {
                cover: icon.is_file().then_some(icon),
                ..Default::default()
            },
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_steam_files() {
        let v = vdf("\"0\"\n{\n\t\"path\"\t\t\"D:\\\\Games\\\\Steam\"\n\t\"name\"\t\t\"PEAK\"\n}");
        assert_eq!(
            v,
            [
                ("path".into(), r"D:\Games\Steam".into()),
                ("name".into(), "PEAK".into())
            ]
        );
    }

    #[test]
    fn tells_similar_folders_apart() {
        let dir = normal("C:/Riot Games/League of Legends/");
        assert!(inside(
            r"c:\riot games\league of legends\leagueclient.exe",
            &dir
        ));
        assert!(!inside(
            r"c:\riot games\league of legends (pbe)\leagueclient.exe",
            &dir
        ));
        assert!(!inside(r"c:\windows\explorer.exe", ""));
    }

    #[test]
    fn builds_the_full_list() {
        let t = std::env::temp_dir().join(format!("tapwing-test-{}", std::process::id()));
        let apps = t.join("steamapps");
        fs::create_dir_all(&apps).unwrap();
        fs::create_dir_all(t.join("appcache/librarycache/10/abc")).unwrap();
        fs::write(t.join("appcache/librarycache/10/abc/logo.png"), "").unwrap();
        let lib = t.to_string_lossy().replace('\\', "\\\\");
        fs::write(
            apps.join("libraryfolders.vdf"),
            format!("\t\"path\"\t\t\"{lib}\"\n"),
        )
        .unwrap();
        let man = |id: &str, flags: &str| {
            let text = format!("\"appid\"\t\t\"{id}\"\n\"name\"\t\t\"J{id}\"\n\"StateFlags\"\t\t\"{flags}\"\n\"installdir\"\t\t\"d{id}\"\n\"LastPlayed\"\t\t\"5\"");
            fs::write(apps.join(format!("appmanifest_{id}.acf")), text).unwrap();
        };
        man("10", "4");
        man("11", "2"); // half installed
        man("228980", "4"); // Steam components, not a game
        let g = steam(&t);
        fs::remove_dir_all(&t).unwrap();
        assert_eq!(g.len(), 1);
        assert_eq!((g[0].id.as_str(), g[0].last_played), ("steam:10", 5));
        assert!(g[0].art.logo.is_some() && g[0].art.hero.is_none());
    }

    #[test]
    fn does_not_open_what_is_not_installed() {
        assert!(launch("steam:0").is_err());
        assert!(launch(r"C:\Windows\System32\calc.exe").is_err());
    }
}
