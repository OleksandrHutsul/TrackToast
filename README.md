<div align="center">

<img src="assets/tracktoast.png" alt="TrackToast icon" width="72">

# TrackToast

**Know what’s playing, without leaving what you’re doing.**

A tiny, native Windows music notification utility written in Rust.

[⬇ Download for Windows x64](https://github.com/OleksandrHutsul/TrackToast/releases/download/v0.2.3/TrackToast-0.2.3-windows-x64.zip) · [Releases](https://github.com/OleksandrHutsul/TrackToast/releases) · [Report an issue](https://github.com/OleksandrHutsul/TrackToast/issues/new)

**Windows 11 · Portable · MIT · No Spotify login**

<img src="assets/preview.svg" alt="Illustrative preview of TrackToast showing a song notification and dark settings panel" width="900">

<sub>Illustrative preview with fictional track metadata.</sub>

</div>

## Why TrackToast?

Windows already knows what's playing, but it doesn't always show a dedicated notification when a song changes. TrackToast brings back the little now-playing card. It appears when the track changes, stays out of your way, and disappears automatically.

No heavyweight framework, account connection, or always-visible widget.

## Features

| | |
|---|---|
| 🎵 **Now playing** | Track title, artist, album cover, and elapsed/total time when available. |
| 🎚️ **Make it yours** | Set display time from 1–120 seconds and opacity from 10–100%, using sliders or exact values. |
| 📍 **Your screen, your corner** | Choose any of the four corners; follows the monitor under your cursor and scales with DPI. |
| 🤫 **Unobtrusive** | Non-activating popup, no stolen keyboard focus, automatic dismissal. |
| 🪶 **Lightweight** | Event-driven native Rust/Win32 application, no idle polling, WebView, Electron, or .NET runtime. |
| 🔒 **Local by design** | No Spotify API, account login, cloud service, analytics, or history collection. |

Spotify is the default source. Turn off **Spotify only** to show notifications from other Windows media apps that expose compatible metadata. Track duration and artwork depend on the media app. Upcoming queue items are intentionally not supported: Windows exposes the current track, not Spotify's queue.

## Download & try it

1. Download the [portable Windows x64 ZIP](https://github.com/OleksandrHutsul/TrackToast/releases/download/v0.2.3/TrackToast-0.2.3-windows-x64.zip).
2. Extract it into a folder of your choice and run `TrackToast.exe` as a normal user.
3. Play a song in Spotify, then switch to the next song.
4. Right-click the TrackToast tray icon → **Settings** to adjust the popup. Use **Preview** to try it, **Exit** to stop it.

No installer or administrator access is required. Windows may show a publisher warning because this preview is unsigned. Verify the SHA-256 checksum in the release before running an unfamiliar executable; don't disable your security protections.

**Requirements:** Windows 11 x64 (tested); Windows 10 version 1809+ provides the required media API, but the app has not been fully qualified there.

## A small footprint

Measured on one Windows 11 machine with v0.2.3, after closing the settings window, over a 30.13-second background sample:

| Metric | Observed |
|---|---:|
| Executable size | 384.5 KiB |
| Peak private memory | 4.89 MiB |
| Peak working set | 29.25 MiB |
| CPU time accrued | 0.00 s at measurement resolution |

This is a short, machine-specific observation, not a universal performance guarantee. Opening settings or displaying artwork can increase memory and CPU briefly.

## Under the hood

TrackToast subscribes to Windows' [Global System Media Transport Controls (SMTC)](https://learn.microsoft.com/en-us/uwp/api/windows.media.control.globalsystemmediatransportcontrolssessionmanager) sessions and coalesces media events. It only renders a card when a new track starts. The notification and tray are implemented with Win32, GDI, and WinRT; the settings window uses buffered, antialiased GDI+ drawing. There is no separate backend or polling service.

Settings are stored locally at `%LOCALAPPDATA%\TrackToast\settings.ini`. The app does not download media or retain playback history. It runs only when you start it.

## Build from source

On Windows, install stable Rust and the Visual Studio C++ build tools/Windows SDK. Run from Developer PowerShell for Visual Studio (so `rc.exe` is available):

```powershell
git clone https://github.com/OleksandrHutsul/TrackToast.git
cd TrackToast
cargo test --locked
cargo build --release --locked
.\target\release\tracktoast.exe --preview
```

Linux cross-builds are also supported using the `x86_64-pc-windows-gnullvm` Rust target and llvm-mingw UCRT. Put the toolchain's `bin` on PATH (or set `WINDRES`) and point `CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER` at `x86_64-w64-mingw32-clang`.

## Feedback

Have an idea or found a bug? [Open an issue](https://github.com/OleksandrHutsul/TrackToast/issues/new). Please include your Windows version, TrackToast version, media player, and reproduction steps; redact personal information from screenshots.

If TrackToast makes your day a little nicer, a ⭐ on GitHub is always appreciated.

## License

[MIT](LICENSE). Third-party notices are included in the release. TrackToast is an independent project and is not affiliated with Spotify or Microsoft.
