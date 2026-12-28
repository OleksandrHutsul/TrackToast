# TrackToast

![TrackToast icon](assets/tracktoast.png)

A small native Windows x64 music-notification utility built with Rust, Win32/GDI and Windows Global System Media Transport Controls (SMTC). No WebView, .NET runtime, Spotify credentials, external service, or network connection is required by the app. TrackToast reads only metadata that the active media application exposes to Windows; it does not play, download or store tracks.

## Features

- Non-activating notification on a new playing track, with title, artist and album artwork.
- Track elapsed time, total duration and progress, **when the media application exposes a valid timeline**; otherwise the timing is omitted. Progress redraws only while the card is visible.
- Custom embedded executable and tray icon.
- Right-click the tray icon → Settings: customize notification duration (1–120 seconds) and opacity (10–100%) using sliders or exact numeric input. Save to persist and preview, Cancel to keep previous values. The menu also includes screen corner, Spotify-only toggle, Preview and Exit. Left-click to preview. Click the card to dismiss. Start with `--settings` to open the settings dialog on startup.
- Per-monitor DPI scaling; local settings in `%LOCALAPPDATA%\TrackToast\settings.ini`.
- Event-driven background behavior, bounded coalescing, a single instance, no autostart and no administrator permissions.

Windows SMTC exposes the current track and playback controls, not the queued next song's metadata. TrackToast does not guess the next title or access Spotify's account API.

## Build and run

Run in Developer PowerShell for Visual Studio on Windows with the stable Rust toolchain, MSVC and the Windows SDK (`rc.exe` on PATH):

```powershell
cargo test --locked
cargo build --release --locked
.\target\release\tracktoast.exe --preview
```

Linux cross-build: install the Rust `x86_64-pc-windows-gnullvm` target and llvm-mingw UCRT; put its `bin` directory on PATH (or set `WINDRES` explicitly) and set `CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER` to its `x86_64-w64-mingw32-clang`.

```sh
cargo build --release --locked --target x86_64-pc-windows-gnullvm
```

The preview executable is unsigned. Do not disable Windows protections to run it. Exit through the tray icon before replacing the executable. No system installation is needed; uninstall by exiting and removing its own folder.

## Validation

Version 0.1.0 launched successfully on Windows 11 with Spotify, and a user observed the popup. Version 0.2.0 launched successfully on Windows 11; Spotify provided a valid timeline. Version 0.2.1 replaces fixed duration/opacity presets with a compact native settings dialog. Version 0.2.2 adds a native dark Graphite/Mint skin; 0.2.3 centers numeric input and uses full double-buffered, antialiased slider repainting via GDI+ (initialized only while settings is open). Rust tests and the Windows x64 cross-build are passing; the new settings dialog requires native runtime verification. RAM/CPU results depend on the machine and measurement method.

The design keeps media-session subscriptions idle between events, caches only the downscaled artwork, coalesces notifications and rejects missing or invalid timeline data. The dependencies are pinned in `Cargo.lock`. Third-party notices are provided in the preview package.
