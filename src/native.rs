use std::result::Result::Ok;
use std::{
    cell::{Cell, RefCell},
    mem::{size_of, zeroed},
    path::PathBuf,
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering},
    sync::{
        mpsc::{sync_channel, SyncSender},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use tracktoast::{
    format_time, Deduper, PlaybackTiming, Position, Settings, TrackKey, MAX_OPACITY, MAX_SECONDS,
    MIN_OPACITY, MIN_SECONDS,
};
use windows::{
    Foundation::{EventRegistrationToken, TypedEventHandler},
    Graphics::Imaging::{
        BitmapAlphaMode, BitmapDecoder, BitmapPixelFormat, BitmapTransform, ColorManagementMode,
        ExifOrientationMode,
    },
    Media::Control::*,
    Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*, GdiPlus::*},
    System::{LibraryLoader::GetModuleHandleW, Threading::CreateMutexW},
    UI::{
        Controls::*, HiDpi::*, Input::KeyboardAndMouse::GetFocus, Shell::*, WindowsAndMessaging::*,
    },
};
const WM_TRACK: u32 = WM_APP + 10;
const WM_TRAY: u32 = WM_APP + 11;
const ID_HIDE: usize = 1;
const ID_PROGRESS: usize = 2;
const CARD_HEIGHT: i32 = 128;
const ART: u32 = 80;
#[derive(Clone)]
struct Track {
    key: TrackKey,
    art: Option<Arc<Vec<u8>>>,
    timing: Option<PlaybackTiming>,
    captured: Instant,
    playing: bool,
    announce: bool,
}
#[derive(Default)]
struct Shared {
    next: Mutex<Option<Track>>,
    stop: AtomicBool,
    spotify_only: AtomicBool,
    visible: AtomicBool,
}
struct Ui {
    hwnd: HWND,
    settings: Settings,
    shared: Arc<Shared>,
    refresh: SyncSender<()>,
    track: Option<Track>,
    dpi: i32,
    taskbar_created: u32,
}
thread_local! { static UI:RefCell<Option<Ui>>=const{RefCell::new(None)}; static SETTINGS_OPEN: Cell<bool> = const { Cell::new(false) }; }
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
fn config_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|p| PathBuf::from(p).join("TrackToast").join("settings.ini"))
}
fn load_settings() -> Settings {
    config_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|x| Settings::parse(&x))
        .unwrap_or_default()
}
fn persist(s: Settings) {
    if let Some(p) = config_path() {
        if let Some(parent) = p.parent() {
            if std::fs::create_dir_all(parent).is_ok() {
                let _ = std::fs::write(p, s.encode());
            }
        }
    }
}
fn wake(tx: &SyncSender<()>) {
    let _ = tx.try_send(());
}
fn artwork(p: &GlobalSystemMediaTransportControlsSessionMediaProperties) -> Option<Vec<u8>> {
    let stream = p.Thumbnail().ok()?.OpenReadAsync().ok()?.get().ok()?;
    if stream.Size().ok()? > 4 * 1024 * 1024 {
        return None;
    }
    let decoder = BitmapDecoder::CreateAsync(&stream).ok()?.get().ok()?;
    let w = decoder.PixelWidth().ok()?;
    let h = decoder.PixelHeight().ok()?;
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 8_000_000 {
        return None;
    }
    let t = BitmapTransform::new().ok()?;
    t.SetScaledWidth(ART).ok()?;
    t.SetScaledHeight(ART).ok()?;
    let pixels = decoder
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Bgra8,
            BitmapAlphaMode::Ignore,
            &t,
            ExifOrientationMode::IgnoreExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )
        .ok()?
        .get()
        .ok()?
        .DetachPixelData()
        .ok()?;
    (pixels.len() == (ART * ART * 4) as usize).then(|| pixels.to_vec())
}
struct SessionEvents {
    s: GlobalSystemMediaTransportControlsSession,
    media: Option<EventRegistrationToken>,
    playback: Option<EventRegistrationToken>,
    timeline: Option<EventRegistrationToken>,
}
impl SessionEvents {
    fn new(
        s: GlobalSystemMediaTransportControlsSession,
        tx: &SyncSender<()>,
        shared: Arc<Shared>,
    ) -> Self {
        let a = tx.clone();
        let b = tx.clone();
        let media = s
            .MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                wake(&a);
                Ok(())
            }))
            .ok();
        let playback = s
            .PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
                wake(&b);
                Ok(())
            }))
            .ok();
        let c = tx.clone();
        let timeline = s
            .TimelinePropertiesChanged(&TypedEventHandler::new(move |_, _| {
                if shared.visible.load(Ordering::Acquire) {
                    wake(&c);
                }
                Ok(())
            }))
            .ok();
        Self {
            s,
            media,
            playback,
            timeline,
        }
    }
}
impl Drop for SessionEvents {
    fn drop(&mut self) {
        if let Some(t) = self.media.take() {
            let _ = self.s.RemoveMediaPropertiesChanged(t);
        }
        if let Some(t) = self.timeline.take() {
            let _ = self.s.RemoveTimelinePropertiesChanged(t);
        }
        if let Some(t) = self.playback.take() {
            let _ = self.s.RemovePlaybackInfoChanged(t);
        }
    }
}
fn watch(hwnd: usize, shared: Arc<Shared>, tx: SyncSender<()>, rx: std::sync::mpsc::Receiver<()>) {
    if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
        return;
    }
    {
        if let Ok(m) =
            GlobalSystemMediaTransportControlsSessionManager::RequestAsync().and_then(|op| op.get())
        {
            let a = tx.clone();
            let b = tx.clone();
            let changed = m
                .SessionsChanged(&TypedEventHandler::new(move |_, _| {
                    wake(&a);
                    Ok(())
                }))
                .ok();
            let current = m
                .CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
                    wake(&b);
                    Ok(())
                }))
                .ok();
            let mut listeners: Vec<SessionEvents> = Vec::new();
            let mut dedup = Deduper::default();
            let mut last: Option<Track> = None;
            wake(&tx);
            while rx.recv().is_ok() {
                if shared.stop.load(Ordering::Acquire) {
                    break;
                }
                // Coalesce bursts while the OS publishes related metadata. No idle polling.
                thread::sleep(Duration::from_millis(100));
                while rx.try_recv().is_ok() {}
                if shared.stop.load(Ordering::Acquire) {
                    break;
                }
                let sessions: Vec<_> = m
                    .GetSessions()
                    .ok()
                    .map(|s| s.into_iter().collect())
                    .unwrap_or_default();
                listeners.retain(|l| sessions.iter().any(|s| s == &l.s));
                for s in &sessions {
                    if !listeners.iter().any(|l| l.s == *s) {
                        listeners.push(SessionEvents::new(s.clone(), &tx, shared.clone()));
                    }
                }
                let selected = if shared.spotify_only.load(Ordering::Acquire) {
                    sessions
                        .iter()
                        .find(|s| {
                            s.SourceAppUserModelId().ok().is_some_and(|x| {
                                x.to_string_lossy().to_ascii_lowercase().contains("spotify")
                            })
                        })
                        .cloned()
                } else {
                    m.GetCurrentSession().ok()
                };
                let Some(s) = selected else {
                    dedup.new_track(None, false);
                    last = None;
                    continue;
                };
                let playing = s.GetPlaybackInfo().and_then(|p| p.PlaybackStatus()).ok()
                    == Some(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing);
                // A pause/seek of the current track refreshes the timeline without another toast.
                let Ok(p) = s.TryGetMediaPropertiesAsync().and_then(|op| op.get()) else {
                    continue;
                };
                let key = TrackKey {
                    source: s
                        .SourceAppUserModelId()
                        .map(|x| x.to_string_lossy())
                        .unwrap_or_default(),
                    title: p.Title().map(|x| x.to_string_lossy()).unwrap_or_default(),
                    artist: p.Artist().map(|x| x.to_string_lossy()).unwrap_or_default(),
                    album: p
                        .AlbumTitle()
                        .map(|x| x.to_string_lossy())
                        .unwrap_or_default(),
                };
                let announce = dedup.new_track(Some(key.clone()), playing);
                let same_track = last.as_ref().is_some_and(|t| t.key == key);
                if !announce && !same_track {
                    continue;
                }
                let art = if announce {
                    artwork(&p).map(Arc::new)
                } else {
                    last.as_ref().and_then(|t| t.art.clone())
                };
                let timing = s.GetTimelineProperties().ok().and_then(|timeline| {
                    PlaybackTiming::from_ticks(
                        timeline.StartTime().ok()?.Duration,
                        timeline.EndTime().ok()?.Duration,
                        timeline.Position().ok()?.Duration,
                    )
                });
                let mut track = Track {
                    key,
                    art,
                    timing,
                    captured: Instant::now(),
                    playing,
                    announce,
                };
                last = Some(track.clone());
                if shared.stop.load(Ordering::Acquire) {
                    break;
                }
                if let Ok(mut n) = shared.next.lock() {
                    // Preserve a pending new-track announcement if a timeline event races it.
                    if n.as_ref().is_some_and(|t| t.announce && t.key == track.key) {
                        track.announce = true;
                    }
                    *n = Some(track);
                }
                unsafe {
                    PostMessageW(hwnd as HWND, WM_TRACK, 0, 0);
                }
            }
            drop(listeners);
            if let Some(t) = changed {
                let _ = m.RemoveSessionsChanged(t);
            }
            if let Some(t) = current {
                let _ = m.RemoveCurrentSessionChanged(t);
            }
        }
    }
    unsafe {
        RoUninitialize();
    }
}
fn rgb(r: u8, g: u8, b: u8) -> u32 {
    u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16)
}
fn px(n: i32, dpi: i32) -> i32 {
    (n * dpi + 48) / 96
}
unsafe fn app_icon() -> HICON {
    let h = LoadIconW(GetModuleHandleW(null()), 101usize as *const u16);
    if h.is_null() {
        LoadIconW(null_mut(), IDI_APPLICATION)
    } else {
        h
    }
}
unsafe fn tray(hwnd: HWND, add: bool) {
    let mut n: NOTIFYICONDATAW = zeroed();
    n.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    n.hWnd = hwnd;
    n.uID = 1;
    n.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    n.uCallbackMessage = WM_TRAY;
    n.hIcon = app_icon();
    for (dst, src) in n
        .szTip
        .iter_mut()
        .zip(wide("TrackToast • Music notifications"))
    {
        *dst = src;
    }
    Shell_NotifyIconW(if add { NIM_ADD } else { NIM_DELETE }, &n);
}
unsafe fn show(u: &mut Ui) {
    let mut pt: POINT = zeroed();
    GetCursorPos(&mut pt);
    let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(mon, &mut mi) == 0 {
        return;
    }
    // Move to the destination monitor first (hidden, non-activating), then use the window's DPI.
    SetWindowPos(
        u.hwnd,
        HWND_TOPMOST,
        mi.rcWork.left,
        mi.rcWork.top,
        0,
        0,
        SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOREDRAW,
    );
    u.dpi = GetDpiForWindow(u.hwnd).max(96) as i32;
    let (w, h, pad) = (px(354, u.dpi), px(CARD_HEIGHT, u.dpi), px(16, u.dpi));
    let rc = mi.rcWork;
    let right = matches!(
        u.settings.position,
        Position::TopRight | Position::BottomRight
    );
    let down = matches!(
        u.settings.position,
        Position::BottomRight | Position::BottomLeft
    );
    let x = if right {
        rc.right - w - pad
    } else {
        rc.left + pad
    };
    let y = if down {
        rc.bottom - h - pad
    } else {
        rc.top + pad
    };
    let rgn = CreateRoundRectRgn(0, 0, w + 1, h + 1, px(22, u.dpi), px(22, u.dpi));
    if !rgn.is_null() && SetWindowRgn(u.hwnd, rgn, 0) == 0 {
        DeleteObject(rgn);
    }
    SetLayeredWindowAttributes(
        u.hwnd,
        0,
        ((u.settings.opacity as u32 * 255 + 50) / 100) as u8,
        LWA_ALPHA,
    );
    SetWindowPos(
        u.hwnd,
        HWND_TOPMOST,
        x,
        y,
        w,
        h,
        SWP_NOACTIVATE | SWP_SHOWWINDOW,
    );
    InvalidateRect(u.hwnd, null(), 0);
    KillTimer(u.hwnd, ID_HIDE);
    SetTimer(u.hwnd, ID_HIDE, u.settings.seconds * 1000, None);
    u.shared.visible.store(true, Ordering::Release);
    SetTimer(u.hwnd, ID_PROGRESS, 1000, None);
    wake(&u.refresh);
}
unsafe fn hide(hwnd: HWND) {
    KillTimer(hwnd, ID_HIDE);
    KillTimer(hwnd, ID_PROGRESS);
    UI.with(|c| {
        if let Ok(s) = c.try_borrow() {
            if let Some(u) = s.as_ref() {
                u.shared.visible.store(false, Ordering::Release);
            }
        }
    });
    ShowWindow(hwnd, SW_HIDE);
}
unsafe fn text(hdc: HDC, s: &str, mut rc: RECT, size: i32, weight: i32, color: u32, dpi: i32) {
    let face = wide("Segoe UI");
    let font = CreateFontW(
        -px(size, dpi),
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        OUT_DEFAULT_PRECIS as u32,
        CLIP_DEFAULT_PRECIS as u32,
        ANTIALIASED_QUALITY as u32,
        DEFAULT_PITCH as u32,
        face.as_ptr(),
    );
    let old = SelectObject(hdc, font);
    SetBkMode(hdc, TRANSPARENT as i32);
    SetTextColor(hdc, color);
    let mut w = wide(s);
    if w.len() > 600 {
        w.truncate(599);
        w.push(0);
    }
    DrawTextW(
        hdc,
        w.as_ptr(),
        (w.len() - 1) as i32,
        &mut rc,
        DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
    );
    SelectObject(hdc, old);
    DeleteObject(font);
}
unsafe fn fill(hdc: HDC, rc: &RECT, color: u32) {
    let b = CreateSolidBrush(color);
    FillRect(hdc, rc, b);
    DeleteObject(b);
}
unsafe fn paint(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rc: RECT = zeroed();
    GetClientRect(hwnd, &mut rc);
    UI.with(|cell| {
        if let Ok(state) = cell.try_borrow() {
            if let Some(u) = state.as_ref() {
                let d = u.dpi;
                let sc = |n| px(n, d);
                let r = |l, t, rr, b| RECT {
                    left: sc(l),
                    top: sc(t),
                    right: sc(rr),
                    bottom: sc(b),
                };
                let mem = CreateCompatibleDC(hdc);
                let bmp = CreateCompatibleBitmap(hdc, rc.right, rc.bottom);
                if mem.is_null() || bmp.is_null() {
                    if !mem.is_null() {
                        DeleteDC(mem);
                    }
                    if !bmp.is_null() {
                        DeleteObject(bmp);
                    }
                    return;
                }
                let orig = SelectObject(mem, bmp);
                fill(mem, &rc, rgb(27, 30, 39));
                fill(mem, &r(0, 0, 4, CARD_HEIGHT), rgb(98, 220, 168));
                fill(mem, &r(16, 20, 88, 92), rgb(45, 55, 66));
                if let Some(t) = &u.track {
                    if let Some(a) = &t.art {
                        let mut bi: BITMAPINFO = zeroed();
                        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
                        bi.bmiHeader.biWidth = ART as i32;
                        bi.bmiHeader.biHeight = -(ART as i32);
                        bi.bmiHeader.biPlanes = 1;
                        bi.bmiHeader.biBitCount = 32;
                        bi.bmiHeader.biCompression = BI_RGB;
                        StretchDIBits(
                            mem,
                            sc(16),
                            sc(20),
                            sc(72),
                            sc(72),
                            0,
                            0,
                            ART as i32,
                            ART as i32,
                            a.as_ptr().cast(),
                            &bi,
                            DIB_RGB_COLORS,
                            SRCCOPY,
                        );
                    } else {
                        text(mem, "♫", r(34, 30, 78, 79), 30, 600, rgb(98, 220, 168), d);
                    }
                    text(
                        mem,
                        "NOW PLAYING",
                        r(102, 10, 337, 32),
                        11,
                        600,
                        rgb(98, 220, 168),
                        d,
                    );
                    text(
                        mem,
                        &t.key.title,
                        r(102, 34, 337, 59),
                        19,
                        600,
                        rgb(247, 248, 252),
                        d,
                    );
                    text(
                        mem,
                        &t.key.artist,
                        r(102, 59, 337, 81),
                        14,
                        400,
                        rgb(181, 189, 207),
                        d,
                    );
                    if let Some(timing) = t.timing {
                        let elapsed = timing.elapsed(
                            t.captured.elapsed().as_millis().min(u64::MAX as u128) as u64,
                            t.playing,
                        );
                        let width =
                            ((elapsed as f64 / timing.duration_ms as f64) * 235.0).round() as i32;
                        fill(mem, &r(102, 88, 337, 92), rgb(55, 64, 77));
                        if width > 0 {
                            fill(mem, &r(102, 88, 102 + width, 92), rgb(98, 220, 168));
                        }
                        text(
                            mem,
                            &format!(
                                "{} / {}",
                                format_time(elapsed),
                                format_time(timing.duration_ms)
                            ),
                            r(102, 95, 337, 115),
                            12,
                            400,
                            rgb(181, 189, 207),
                            d,
                        );
                    }
                } else {
                    text(mem, "♫", r(34, 30, 78, 79), 30, 600, rgb(98, 220, 168), d);
                    text(
                        mem,
                        "TRACKTOAST",
                        r(102, 10, 337, 32),
                        11,
                        600,
                        rgb(98, 220, 168),
                        d,
                    );
                    text(
                        mem,
                        "Ready for music",
                        r(102, 34, 337, 59),
                        19,
                        600,
                        rgb(247, 248, 252),
                        d,
                    );
                    text(
                        mem,
                        "Preview • No music data",
                        r(102, 59, 337, 81),
                        14,
                        400,
                        rgb(181, 189, 207),
                        d,
                    );
                }
                BitBlt(hdc, 0, 0, rc.right, rc.bottom, mem, 0, 0, SRCCOPY);
                SelectObject(mem, orig);
                DeleteObject(bmp);
                DeleteDC(mem);
            }
        }
    });
    EndPaint(hwnd, &ps);
}
unsafe fn menu_item(menu: HMENU, id: usize, label: &str, checked: bool) {
    let v = wide(label);
    AppendMenuW(
        menu,
        MF_STRING | if checked { MF_CHECKED } else { MF_UNCHECKED },
        id,
        v.as_ptr(),
    );
}
const SETTINGS_DIALOG: usize = 102;
const DURATION_SLIDER: i32 = 1101;
const DURATION_EDIT: i32 = 1102;
const OPACITY_SLIDER: i32 = 1103;
const OPACITY_EDIT: i32 = 1104;
const TBM_GETPOS: u32 = WM_USER; // commctrl.h: TBM_GETPOS = WM_USER

const TITLE_LABEL: i32 = 1110;
const DURATION_LABEL: i32 = 1111;
const OPACITY_LABEL: i32 = 1112;
const DURATION_HINT: i32 = 1113;
const OPACITY_HINT: i32 = 1114;
const SUBTITLE_LABEL: i32 = 1115;
const BG: u32 = 0x00271e1b; // #1B1E27, same as the notification
const FIELD: u32 = 0x003a3027; // #27303A
const TRACK: u32 = 0x004d4037;
const ACCENT: u32 = 0x00a8dc62;
const FOREGROUND: u32 = 0x00fcf8f7;
const MUTED: u32 = 0x00cfbdb5;
struct SettingsSkin {
    draft: Settings,
    background: HBRUSH,
    field: HBRUSH,
    title: HFONT,
    label: HFONT,
    body: HFONT,
    gdiplus: usize,
}
impl SettingsSkin {
    unsafe fn new(draft: Settings) -> Self {
        Self {
            draft,
            background: CreateSolidBrush(BG),
            field: CreateSolidBrush(FIELD),
            title: null_mut(),
            label: null_mut(),
            body: null_mut(),
            gdiplus: 0,
        }
    }
}
impl Drop for SettingsSkin {
    fn drop(&mut self) {
        unsafe {
            for object in [
                self.background,
                self.field,
                self.title,
                self.label,
                self.body,
            ] {
                if !object.is_null() {
                    DeleteObject(object);
                }
            }
            if self.gdiplus != 0 {
                GdiplusShutdown(self.gdiplus);
            }
        }
    }
}
unsafe fn font_at(dpi: i32, size: i32, weight: i32) -> HFONT {
    CreateFontW(
        -px(size, dpi),
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        OUT_DEFAULT_PRECIS as u32,
        CLIP_DEFAULT_PRECIS as u32,
        CLEARTYPE_QUALITY as u32,
        DEFAULT_PITCH as u32,
        wide("Segoe UI").as_ptr(),
    )
}
unsafe fn rounded_gdi(hdc: HDC, rc: RECT, color: u32, radius: i32, stroke: Option<u32>) {
    if rc.right <= rc.left || rc.bottom <= rc.top {
        return;
    }
    let brush = CreateSolidBrush(color);
    if brush.is_null() {
        return;
    }
    let pen = stroke
        .map(|c| CreatePen(PS_SOLID, 1, c))
        .unwrap_or(null_mut());
    let old_brush = SelectObject(hdc, brush);
    let old_pen = SelectObject(
        hdc,
        if pen.is_null() {
            GetStockObject(NULL_PEN)
        } else {
            pen
        },
    );
    RoundRect(hdc, rc.left, rc.top, rc.right, rc.bottom, radius, radius);
    SelectObject(hdc, old_pen);
    SelectObject(hdc, old_brush);
    if !pen.is_null() {
        DeleteObject(pen);
    }
    DeleteObject(brush);
}
fn argb(color: u32) -> u32 {
    0xff000000 | ((color & 0xff) << 16) | (color & 0xff00) | ((color >> 16) & 0xff)
}
unsafe fn rounded(hdc: HDC, rc: RECT, color: u32, diameter: i32, stroke: Option<u32>) {
    if rc.right <= rc.left || rc.bottom <= rc.top {
        return;
    }
    let mut graphics: *mut GpGraphics = null_mut();
    if GdipCreateFromHDC(hdc, &mut graphics) != 0 || graphics.is_null() {
        rounded_gdi(hdc, rc, color, diameter, stroke);
        return;
    }
    GdipSetPageUnit(graphics, UnitPixel);
    GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias8x8);
    GdipSetPixelOffsetMode(graphics, PixelOffsetModeHighQuality);
    let l = rc.left as f32;
    let t = rc.top as f32;
    let w = (rc.right - rc.left) as f32;
    let h = (rc.bottom - rc.top) as f32;
    let d = (diameter as f32).min(w).min(h).max(0.1);
    let mut path: *mut GpPath = null_mut();
    let mut brush: *mut GpSolidFill = null_mut();
    if GdipCreatePath(FillModeAlternate, &mut path) == 0 && !path.is_null() {
        GdipAddPathArc(path, l, t, d, d, 180.0, 90.0);
        GdipAddPathArc(path, l + w - d, t, d, d, 270.0, 90.0);
        GdipAddPathArc(path, l + w - d, t + h - d, d, d, 0.0, 90.0);
        GdipAddPathArc(path, l, t + h - d, d, d, 90.0, 90.0);
        GdipClosePathFigure(path);
        if GdipCreateSolidFill(argb(color), &mut brush) == 0 && !brush.is_null() {
            GdipFillPath(graphics, brush.cast(), path);
            GdipDeleteBrush(brush.cast());
        }
        if let Some(line) = stroke {
            let mut pen: *mut GpPen = null_mut();
            if GdipCreatePen1(argb(line), 1.0, UnitPixel, &mut pen) == 0 && !pen.is_null() {
                GdipDrawPath(graphics, pen, path);
                GdipDeletePen(pen);
            }
        }
        GdipDeletePath(path);
    }
    GdipDeleteGraphics(graphics);
}
unsafe fn render_slider(hwnd: HWND, hdc: HDC, rc: RECT) {
    let dpi = GetDpiForWindow(hwnd).max(96) as i32;
    let sc = |v| px(v, dpi);
    let mut channel: RECT = zeroed();
    let mut thumb: RECT = zeroed();
    SendMessageW(
        hwnd,
        TBM_GETCHANNELRECT,
        0,
        &mut channel as *mut RECT as LPARAM,
    );
    SendMessageW(hwnd, TBM_GETTHUMBRECT, 0, &mut thumb as *mut RECT as LPARAM);
    fill(hdc, &rc, BG);
    let y = (rc.top + rc.bottom) / 2;
    let left = channel.left.max(rc.left + sc(9));
    let right = channel.right.min(rc.right - sc(9));
    let x = ((thumb.left + thumb.right) / 2).clamp(left, right.max(left));
    let line = RECT {
        left,
        top: y - sc(3),
        right,
        bottom: y + sc(3),
    };
    rounded(hdc, line, TRACK, sc(6), None);
    if x > left {
        rounded(hdc, RECT { right: x, ..line }, ACCENT, sc(6), None);
    }
    let radius = sc(7).max(3);
    rounded(
        hdc,
        RECT {
            left: x - radius,
            top: y - radius,
            right: x + radius,
            bottom: y + radius,
        },
        ACCENT,
        radius * 2,
        None,
    );
    if GetFocus() == hwnd {
        rounded(
            hdc,
            RECT {
                left: x - sc(3),
                top: y - sc(3),
                right: x + sc(3),
                bottom: y + sc(3),
            },
            BG,
            sc(6),
            None,
        );
    }
}
unsafe fn paint_slider(hwnd: HWND, hdc: HDC) {
    let mut rc: RECT = zeroed();
    GetClientRect(hwnd, &mut rc);
    if rc.right <= 0 || rc.bottom <= 0 || hdc.is_null() {
        return;
    }
    let mem = CreateCompatibleDC(hdc);
    let bmp = CreateCompatibleBitmap(hdc, rc.right, rc.bottom);
    if mem.is_null() || bmp.is_null() {
        if !mem.is_null() {
            DeleteDC(mem);
        }
        if !bmp.is_null() {
            DeleteObject(bmp);
        }
        render_slider(hwnd, hdc, rc);
        return;
    }
    let old = SelectObject(mem, bmp);
    render_slider(hwnd, mem, rc);
    BitBlt(hdc, 0, 0, rc.right, rc.bottom, mem, 0, 0, SRCCOPY);
    SelectObject(mem, old);
    DeleteObject(bmp);
    DeleteDC(mem);
}
unsafe extern "system" fn slider_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    _ref_data: usize,
) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            paint_slider(hwnd, dc);
            EndPaint(hwnd, &ps);
            0
        }
        WM_PRINTCLIENT if wp != 0 => {
            paint_slider(hwnd, wp as HDC);
            0
        }
        WM_ERASEBKGND => 1,
        WM_NCDESTROY => {
            RemoveWindowSubclass(hwnd, Some(slider_proc), id);
            DefSubclassProc(hwnd, msg, wp, lp)
        }
        _ => {
            let result = DefSubclassProc(hwnd, msg, wp, lp);
            // Invalidate the entire track after the native control handles input/position.
            // The offscreen buffer then replaces all pixels, including the previous thumb.
            if matches!(
                msg,
                TBM_SETPOS
                    | WM_LBUTTONDOWN
                    | WM_LBUTTONUP
                    | WM_KEYDOWN
                    | WM_KEYUP
                    | WM_SETFOCUS
                    | WM_KILLFOCUS
                    | WM_SIZE
                    | WM_CAPTURECHANGED
            ) || (msg == WM_MOUSEMOVE && (wp & 1) != 0)
            {
                InvalidateRect(hwnd, null(), 0);
                UpdateWindow(hwnd);
            }
            result
        }
    }
}
unsafe fn center_edit(dialog: HWND, id: i32) {
    let edit = GetDlgItem(dialog, id);
    let dc = GetDC(edit);
    if dc.is_null() {
        return;
    }
    let font = SendMessageW(edit, WM_GETFONT, 0, 0) as HFONT;
    let selected = if font.is_null() {
        null_mut()
    } else {
        SelectObject(dc, font)
    };
    let mut tm: TEXTMETRICW = zeroed();
    let mut rect: RECT = zeroed();
    GetTextMetricsW(dc, &mut tm);
    GetClientRect(edit, &mut rect);
    if !selected.is_null() {
        SelectObject(dc, selected);
    }
    ReleaseDC(edit, dc);
    let pad = ((rect.bottom - rect.top - tm.tmHeight) / 2).max(0);
    rect.top += pad;
    rect.bottom = rect.top + tm.tmHeight.max(1);
    rect.left += 2;
    rect.right -= 2;
    SendMessageW(edit, EM_SETRECTNP, 0, &rect as *const RECT as LPARAM);
}
unsafe fn draw_setting_button(d: &DRAWITEMSTRUCT) {
    let dpi = GetDpiForWindow(d.hwndItem).max(96) as i32;
    let primary = d.CtlID == IDOK as u32;
    let selected = d.itemState & ODS_SELECTED != 0;
    let focused = d.itemState & ODS_FOCUS != 0;
    let rc = d.rcItem;
    fill(d.hDC, &rc, BG);
    let color = if primary {
        if selected {
            rgb(72, 185, 138)
        } else {
            ACCENT
        }
    } else {
        if selected {
            rgb(50, 62, 73)
        } else {
            FIELD
        }
    };
    rounded(d.hDC, rc, color, px(10, dpi), focused.then_some(FOREGROUND));
    let face = wide(if primary { "Save & preview" } else { "Cancel" });
    let font = SendMessageW(d.hwndItem, WM_GETFONT, 0, 0) as HFONT;
    let old = if font.is_null() {
        null_mut()
    } else {
        SelectObject(d.hDC, font)
    };
    SetBkMode(d.hDC, TRANSPARENT as i32);
    SetTextColor(d.hDC, if primary { BG } else { FOREGROUND });
    let mut target = rc;
    DrawTextW(
        d.hDC,
        face.as_ptr(),
        (face.len() - 1) as i32,
        &mut target,
        DT_SINGLELINE | DT_CENTER | DT_VCENTER | DT_NOPREFIX,
    );
    if !old.is_null() {
        SelectObject(d.hDC, old);
    }
}
unsafe fn dark_title(dialog: HWND) {
    let enabled = 1i32;
    let corner = DWMWCP_ROUND;
    for (attribute, value) in [
        (DWMWA_USE_IMMERSIVE_DARK_MODE, &enabled as *const i32),
        (DWMWA_WINDOW_CORNER_PREFERENCE, &corner as *const i32),
    ] {
        let _ = DwmSetWindowAttribute(
            dialog,
            attribute as u32,
            value.cast(),
            size_of::<i32>() as u32,
        );
    }
    for (attribute, color) in [
        (DWMWA_CAPTION_COLOR, BG),
        (DWMWA_TEXT_COLOR, FOREGROUND),
        (DWMWA_BORDER_COLOR, TRACK),
    ] {
        let _ = DwmSetWindowAttribute(
            dialog,
            attribute as u32,
            (&color as *const u32).cast(),
            size_of::<u32>() as u32,
        );
    }
}
unsafe fn get_number(dialog: HWND, id: i32) -> Option<u32> {
    let mut buffer = [0u16; 16];
    let n = GetDlgItemTextW(dialog, id, buffer.as_mut_ptr(), buffer.len() as i32);
    if n <= 0 {
        return None;
    }
    String::from_utf16(&buffer[..n as usize])
        .ok()?
        .trim()
        .parse()
        .ok()
}
unsafe fn set_slider(dialog: HWND, slider: i32, edit: i32, min: u32, max: u32, value: u32) {
    SendDlgItemMessageW(
        dialog,
        slider,
        TBM_SETRANGE,
        1,
        ((max << 16) | min) as LPARAM,
    );
    SendDlgItemMessageW(dialog, slider, TBM_SETPOS, 1, value as LPARAM);
    SendDlgItemMessageW(dialog, edit, EM_SETLIMITTEXT, 3, 0);
    SetDlgItemInt(dialog, edit, value, 0);
}
unsafe extern "system" fn settings_proc(dialog: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    match msg {
        WM_INITDIALOG => {
            if lp == 0 {
                EndDialog(dialog, IDCANCEL as isize);
                return 1;
            }
            SetWindowLongPtrW(dialog, GWLP_USERDATA, lp);
            let skin = lp as *mut SettingsSkin;
            let dpi = GetDpiForWindow(dialog).max(96) as i32;
            (*skin).title = font_at(dpi, 22, 600);
            (*skin).label = font_at(dpi, 15, 600);
            (*skin).body = font_at(dpi, 14, 400);
            if !(*skin).body.is_null() {
                for id in [
                    DURATION_EDIT,
                    OPACITY_EDIT,
                    DURATION_HINT,
                    OPACITY_HINT,
                    SUBTITLE_LABEL,
                    IDOK,
                    IDCANCEL,
                ] {
                    SendDlgItemMessageW(dialog, id, WM_SETFONT, (*skin).body as usize, 1);
                }
            }
            for id in [DURATION_SLIDER, OPACITY_SLIDER] {
                SetWindowSubclass(GetDlgItem(dialog, id), Some(slider_proc), 1, 0);
            }
            center_edit(dialog, DURATION_EDIT);
            center_edit(dialog, OPACITY_EDIT);
            if !(*skin).title.is_null() {
                SendDlgItemMessageW(dialog, TITLE_LABEL, WM_SETFONT, (*skin).title as usize, 1);
            }
            if !(*skin).label.is_null() {
                for id in [DURATION_LABEL, OPACITY_LABEL] {
                    SendDlgItemMessageW(dialog, id, WM_SETFONT, (*skin).label as usize, 1);
                }
            }
            dark_title(dialog);
            SendMessageW(dialog, DM_SETDEFID, IDOK as usize, 0);
            let draft = (*skin).draft;
            set_slider(
                dialog,
                DURATION_SLIDER,
                DURATION_EDIT,
                MIN_SECONDS,
                MAX_SECONDS,
                draft.seconds,
            );
            set_slider(
                dialog,
                OPACITY_SLIDER,
                OPACITY_EDIT,
                MIN_OPACITY.into(),
                MAX_OPACITY.into(),
                draft.opacity.into(),
            );
            SendMessageW(
                dialog,
                WM_SETICON,
                ICON_SMALL as usize,
                app_icon() as LPARAM,
            );
            1
        }
        WM_CTLCOLORDLG | WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORBTN => {
            let skin = GetWindowLongPtrW(dialog, GWLP_USERDATA) as *const SettingsSkin;
            if skin.is_null() {
                return 0;
            }
            let hdc = wp as HDC;
            let id = GetDlgCtrlID(lp as HWND);
            if msg == WM_CTLCOLOREDIT {
                SetBkMode(hdc, OPAQUE as i32);
                SetBkColor(hdc, FIELD);
                SetTextColor(hdc, FOREGROUND);
                (*skin).field as isize
            } else {
                SetBkMode(hdc, TRANSPARENT as i32);
                SetBkColor(hdc, BG);
                let color = if [DURATION_HINT, OPACITY_HINT, SUBTITLE_LABEL].contains(&id) {
                    MUTED
                } else {
                    FOREGROUND
                };
                SetTextColor(hdc, color);
                (*skin).background as isize
            }
        }
        WM_DRAWITEM if lp != 0 => {
            let d = &*(lp as *const DRAWITEMSTRUCT);
            if d.CtlType == ODT_BUTTON && [IDOK as u32, IDCANCEL as u32].contains(&d.CtlID) {
                draw_setting_button(d);
                1
            } else {
                0
            }
        }
        WM_HSCROLL => {
            for (slider, edit) in [
                (DURATION_SLIDER, DURATION_EDIT),
                (OPACITY_SLIDER, OPACITY_EDIT),
            ] {
                if lp as HWND == GetDlgItem(dialog, slider) {
                    let value = SendDlgItemMessageW(dialog, slider, TBM_GETPOS, 0, 0) as u32;
                    if get_number(dialog, edit) != Some(value) {
                        SetDlgItemInt(dialog, edit, value, 0);
                    }
                    InvalidateRect(GetDlgItem(dialog, slider), null(), 0);
                    return 1;
                }
            }
            0
        }
        WM_COMMAND => {
            let id = (wp & 0xffff) as i32;
            let notification = ((wp >> 16) & 0xffff) as u32;
            if notification == EN_CHANGE {
                let limits = match id {
                    DURATION_EDIT => Some((DURATION_SLIDER, MIN_SECONDS, MAX_SECONDS)),
                    OPACITY_EDIT => Some((OPACITY_SLIDER, MIN_OPACITY.into(), MAX_OPACITY.into())),
                    _ => None,
                };
                if let Some((slider, min, max)) = limits {
                    if let Some(value) = get_number(dialog, id).filter(|v| (min..=max).contains(v))
                    {
                        if SendDlgItemMessageW(dialog, slider, TBM_GETPOS, 0, 0) as u32 != value {
                            SendDlgItemMessageW(dialog, slider, TBM_SETPOS, 1, value as LPARAM);
                        }
                    }
                    return 1;
                }
            }
            if id == IDOK {
                let ptr = GetWindowLongPtrW(dialog, GWLP_USERDATA) as *mut SettingsSkin;
                if !ptr.is_null() {
                    if let Some(new) = get_number(dialog, DURATION_EDIT)
                        .zip(get_number(dialog, OPACITY_EDIT))
                        .and_then(|(secs, opacity)| (*ptr).draft.with_display(secs, opacity))
                    {
                        (*ptr).draft = new;
                        EndDialog(dialog, IDOK as isize);
                        return 1;
                    }
                    MessageBoxW(
                        dialog,
                        wide("Enter 1–120 seconds and 10–100% opacity.").as_ptr(),
                        wide("Check your settings").as_ptr(),
                        MB_OK | MB_ICONWARNING,
                    );
                }
                return 1;
            }
            if id == IDCANCEL {
                EndDialog(dialog, IDCANCEL as isize);
                return 1;
            }
            0
        }
        WM_CLOSE => {
            EndDialog(dialog, IDCANCEL as isize);
            1
        }
        _ => 0,
    }
}
unsafe fn open_settings(hwnd: HWND, draft: Settings) {
    if SETTINGS_OPEN.with(|open| open.replace(true)) {
        return;
    }
    let init = INITCOMMONCONTROLSEX {
        dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_BAR_CLASSES,
    };
    if InitCommonControlsEx(&init) == 0 {
        SETTINGS_OPEN.with(|open| open.set(false));
        return;
    }
    hide(hwnd);
    let mut skin = SettingsSkin::new(draft);
    let input = GdiplusStartupInput {
        GdiplusVersion: 1,
        DebugEventCallback: 0,
        SuppressBackgroundThread: 0,
        SuppressExternalCodecs: 1,
    };
    if GdiplusStartup(&mut skin.gdiplus, &input, null_mut()) != 0 {
        skin.gdiplus = 0;
    }
    let result = DialogBoxParamW(
        GetModuleHandleW(null()),
        SETTINGS_DIALOG as *const u16,
        null_mut(),
        Some(settings_proc),
        &mut skin as *mut SettingsSkin as LPARAM,
    );
    SETTINGS_OPEN.with(|open| open.set(false));
    if result == IDOK as isize {
        UI.with(|c| {
            if let Ok(mut state) = c.try_borrow_mut() {
                if let Some(u) = state.as_mut() {
                    // Preserve settings not changed in this dialog.
                    u.settings.seconds = skin.draft.seconds;
                    u.settings.opacity = skin.draft.opacity;
                    persist(u.settings);
                    show(u);
                }
            }
        });
    } else if result == -1 {
        MessageBoxW(
            null_mut(),
            wide("Could not open TrackToast settings.").as_ptr(),
            wide("TrackToast").as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}
unsafe fn popup(hwnd: HWND) {
    let Some(settings) = UI.with(|c| {
        c.try_borrow()
            .ok()
            .and_then(|s| s.as_ref().map(|u| u.settings))
    }) else {
        return;
    };
    let menu = CreatePopupMenu();
    let pos = CreatePopupMenu();
    if menu.is_null() || pos.is_null() {
        for m in [menu, pos] {
            if !m.is_null() {
                DestroyMenu(m);
            }
        }
        return;
    }
    menu_item(menu, 10, "Preview", false);
    AppendMenuW(menu, MF_SEPARATOR, 0, null());
    menu_item(menu, 13, "Settings…", false);
    for (i, (label, p)) in [
        ("Top right", Position::TopRight),
        ("Top left", Position::TopLeft),
        ("Bottom right", Position::BottomRight),
        ("Bottom left", Position::BottomLeft),
    ]
    .iter()
    .enumerate()
    {
        menu_item(pos, 300 + i, label, settings.position == *p);
    }
    AppendMenuW(menu, MF_POPUP, pos as usize, wide("Position").as_ptr());
    menu_item(menu, 11, "Spotify only", settings.only_spotify);
    AppendMenuW(menu, MF_SEPARATOR, 0, null());
    menu_item(menu, 12, "Exit", false);
    let mut pt: POINT = zeroed();
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_RIGHTBUTTON,
        pt.x,
        pt.y,
        0,
        hwnd,
        null(),
    );
    DestroyMenu(menu);
    PostMessageW(hwnd, WM_NULL, 0, 0);
    if cmd == 13 {
        open_settings(hwnd, settings);
        return;
    }
    if cmd == 12 {
        DestroyWindow(hwnd);
        return;
    }
    UI.with(|c| {
        if let Ok(mut state) = c.try_borrow_mut() {
            if let Some(u) = state.as_mut() {
                match cmd {
                    10 => show(u),
                    11 => {
                        u.settings.only_spotify = !u.settings.only_spotify;
                        u.shared
                            .spotify_only
                            .store(u.settings.only_spotify, Ordering::Release);
                        wake(&u.refresh);
                        persist(u.settings);
                    }
                    300..=303 => {
                        u.settings.position = [
                            Position::TopRight,
                            Position::TopLeft,
                            Position::BottomRight,
                            Position::BottomLeft,
                        ][(cmd - 300) as usize];
                        persist(u.settings);
                        show(u);
                    }
                    _ => {}
                }
            }
        }
    });
}
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            paint(hwnd);
            0
        }
        WM_ERASEBKGND => 1,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
        WM_LBUTTONUP => {
            hide(hwnd);
            0
        }
        WM_RBUTTONUP => {
            popup(hwnd);
            0
        }
        WM_TIMER if wp == ID_HIDE => {
            hide(hwnd);
            0
        }
        WM_TIMER if wp == ID_PROGRESS => {
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_TRACK => {
            UI.with(|c| {
                if let Ok(mut state) = c.try_borrow_mut() {
                    if let Some(u) = state.as_mut() {
                        let update = u.shared.next.lock().ok().and_then(|mut n| n.take());
                        if let Some(t) = update {
                            let announce = t.announce;
                            u.track = Some(t);
                            if announce && !SETTINGS_OPEN.with(Cell::get) {
                                show(u);
                            } else if u.shared.visible.load(Ordering::Acquire) {
                                InvalidateRect(hwnd, null(), 0);
                            }
                        }
                    }
                }
            });
            0
        }
        WM_TRAY => {
            if SETTINGS_OPEN.with(Cell::get) {
                return 0;
            }
            let e = lp as u32;
            if e == WM_RBUTTONUP || e == WM_CONTEXTMENU {
                popup(hwnd);
            } else if e == WM_LBUTTONUP {
                UI.with(|c| {
                    if let Ok(mut s) = c.try_borrow_mut() {
                        if let Some(u) = s.as_mut() {
                            show(u);
                        }
                    }
                });
            }
            0
        }
        WM_DESTROY => {
            tray(hwnd, false);
            UI.with(|c| {
                if let Ok(s) = c.try_borrow() {
                    if let Some(u) = s.as_ref() {
                        u.shared.stop.store(true, Ordering::Release);
                        wake(&u.refresh);
                    }
                }
            });
            PostQuitMessage(0);
            0
        }
        _ => {
            let recreated = UI.with(|c| {
                c.try_borrow()
                    .ok()
                    .and_then(|s| s.as_ref().map(|u| u.taskbar_created == msg))
                    .unwrap_or(false)
            });
            if recreated {
                tray(hwnd, true);
                0
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
    }
}
pub fn run() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let mutex = CreateMutexW(null(), 0, wide("Local\\TrackToast.1").as_ptr());
        if mutex.is_null() {
            return;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(mutex);
            return;
        }
        let class = wide("TrackToastPopup");
        let title = wide("TrackToast");
        let inst = GetModuleHandleW(null());
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: inst,
            lpszClassName: class.as_ptr(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hIcon: app_icon(),
            ..zeroed()
        };
        if RegisterClassW(&wc) == 0 {
            CloseHandle(mutex);
            return;
        }
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            354,
            CARD_HEIGHT,
            null_mut(),
            null_mut(),
            inst,
            null(),
        );
        if hwnd.is_null() {
            CloseHandle(mutex);
            return;
        }
        let settings = load_settings();
        let shared = Arc::new(Shared::default());
        shared
            .spotify_only
            .store(settings.only_spotify, Ordering::Release);
        let (tx, rx) = sync_channel(1);
        let worker_tx = tx.clone();
        let worker_shared = shared.clone();
        let hwnd_bits = hwnd as usize;
        let taskbar_created = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
        UI.with(|c| {
            *c.borrow_mut() = Some(Ui {
                hwnd,
                settings,
                shared,
                refresh: tx,
                track: None,
                dpi: 96,
                taskbar_created,
            })
        });
        tray(hwnd, true);
        thread::spawn(move || watch(hwnd_bits, worker_shared, worker_tx, rx));
        if std::env::args().any(|a| a == "--settings") {
            open_settings(hwnd, settings);
        } else if std::env::args().any(|a| a == "--preview") {
            UI.with(|c| {
                if let Some(u) = c.borrow_mut().as_mut() {
                    show(u);
                }
            });
        }
        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        UI.with(|c| {
            c.borrow_mut().take();
        });
        CloseHandle(mutex);
    }
}
