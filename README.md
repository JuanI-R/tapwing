# Tapwing

Turn an Android tablet into a touch control deck for your Windows PC: Discord, games, sound, music and live stats.

![Main screen](docs/screen.jpg)

*Example screenshots: the people, music and numbers are made up. Game artwork belongs to its owners; the app reads it from your own Steam folder and does not include it.*

## What it does

- **Discord:** see who is in the room and who is speaking. Mute your mic or deafen, set each person's volume, turn on the camera, and share a window or your first monitor. Outside a call, it shows which rooms in your servers have people in them.
- **Games:** launches your Steam and Riot games, using the artwork already on your PC.
- **Sound:** master and per-app volume, and one-tap output switching.
- **Music:** controls whatever is playing. With Spotify Premium you can also pick playlists and search for songs.
- **PC stats:** CPU, memory, disk and graphics card (NVIDIA only).
- **Resting screen:** when you are not using it, the tablet dims to a black screen with the time and a summary.

![Music panel](docs/music.jpg)

## What you need

- Windows 10 or 11.
- A tablet with Android 11 or later, on the same network as the PC. The layout is landscape only. It was designed at 1280 × 800 and is used daily on a Galaxy Tab A9+.
- Optional: the Discord desktop app, and Spotify Premium for choosing music.

## Install

1. Download `tapwing.exe` and `tapwing.apk` from [Releases](https://github.com/JuanI-R/tapwing/releases) and keep them together in a permanent folder, for example `C:\Tapwing`.
2. Open `tapwing.exe`. There is no window: it opens its settings in your browser, at `http://localhost:3301/pc`. Windows may warn that the program is not recognized, because it has no paid signature. If you prefer, [build it yourself](#build).
3. If Windows asks about the firewall, allow it on **private networks** only.
4. On the tablet, open the address shown in the settings, ending in `/app`, and install the app. Android will ask for permission to install from the browser.
5. Open Tapwing on the tablet and type the code from the settings page.
6. To have it start by itself, turn on **Start with Windows** at the bottom of that page.

The settings page can only be opened from the PC.

### Connect Discord

Discord does not let everyone share one set of credentials for this, so each person creates their own. It is free:

1. Go to [discord.com/developers/applications](https://discord.com/developers/applications) and create an application.
2. In **OAuth2**, under **Redirects**, add `http://127.0.0.1:3301`.
3. Copy the **Client ID** and **Client Secret** and paste them into the Tapwing settings.
4. Accept the permission in the Discord window.
5. For the camera and screen sharing, also press **Authorize camera and screen**.

### Connect Spotify

1. Go to [developer.spotify.com/dashboard](https://developer.spotify.com/dashboard) with your Premium account and create an app with **Web API**.
2. In **Redirect URIs** add `http://127.0.0.1:3301/pc/spotify`.
3. Copy the **Client ID** and paste it into the settings. The secret is not needed.

The permission lasts about 6 months. After that you connect it again.

## Security and privacy

- The PC only accepts tablets paired with a code, and you can unpair them from the settings.
- Traffic between the PC and the tablet stays on your network and is **not encrypted**. Use it on a network you trust, and do not expose port 3301 to the internet.
- The Discord secret and the Spotify permission are stored encrypted by Windows, for your user only.
- No accounts, no analytics, no servers of ours. The program only talks to your tablet, Discord and Spotify, and the tablet loads avatars and covers from their servers.
- Settings live in `%LOCALAPPDATA%\Tapwing\settings.json`.

## Known limits

- The camera and screen sharing rely on undocumented parts of Discord or on the buttons in its window. A Discord update can break them; when that happens, Tapwing says so and shares nothing.
- When sharing, only one window per program is listed. For another one, use **Choose in Discord**.
- CPU temperature is only shown while LibreHardwareMonitor is running with its web server enabled.

## Try the screen without installing anything

With Python 3:

```text
python demo/demo.py
```

Then open `http://127.0.0.1:4180`. All the data is made up.

## Build

**PC program** (needs [Rust](https://rustup.rs) and the Visual Studio C++ tools):

```text
cd pc
cargo test
cargo build --release
```

The result is `pc/target/release/tapwing.exe`.

**Tablet app** (needs Java 17, the Android SDK with `platforms/android-36` and `build-tools/36.0.0`, and Git Bash):

```text
bash android/build.sh
```

The first run creates a signing key in `android/key`. Back it up and never publish it. An app signed with your key cannot update the one from Releases: uninstall one to use the other.

### How it is put together

| Folder | What it is |
|---|---|
| `pc/src` | The Windows program, in Rust. Talks to Discord, Windows audio, media controls, Steam and Spotify |
| `pc/web` | The tablet screen and the settings page, in plain HTML, CSS and JavaScript, built into the program |
| `android` | A small app that finds the PC and shows the screen full size |
| `demo` | The tablet screen with made-up data |

## License

[MIT](LICENSE). Libraries, icons and the typeface have their own licenses, in [licenses](licenses).

This is an independent project, not affiliated with Discord, Spotify, Valve, Riot Games, Samsung, NVIDIA or the makers of the games shown. Their names and logos belong to their owners.
