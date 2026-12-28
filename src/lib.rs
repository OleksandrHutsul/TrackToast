//! Settings and track identity are independent of Windows for fast tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Position {
    TopRight,
    TopLeft,
    BottomRight,
    BottomLeft,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub seconds: u32,
    pub opacity: u8,
    pub position: Position,
    pub only_spotify: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            seconds: 4,
            opacity: 94,
            position: Position::TopRight,
            only_spotify: true,
        }
    }
}
pub const MIN_SECONDS: u32 = 1;
pub const MAX_SECONDS: u32 = 120;
pub const MIN_OPACITY: u8 = 10;
pub const MAX_OPACITY: u8 = 100;
impl Settings {
    /// Reject invalid input and leave existing preferences untouched.
    pub fn with_display(mut self, seconds: u32, opacity: u32) -> Option<Self> {
        if !(MIN_SECONDS..=MAX_SECONDS).contains(&seconds)
            || !(u32::from(MIN_OPACITY)..=u32::from(MAX_OPACITY)).contains(&opacity)
        {
            return None;
        }
        self.seconds = seconds;
        self.opacity = opacity as u8;
        Some(self)
    }
    pub fn parse(text: &str) -> Self {
        let mut s = Self::default();
        for (k, v) in text.lines().filter_map(|line| line.split_once('=')) {
            match k.trim() {
                "seconds" => {
                    if let Ok(n) = v.trim().parse::<u32>() {
                        s.seconds = n.clamp(MIN_SECONDS, MAX_SECONDS);
                    }
                }
                "opacity" => {
                    if let Ok(n) = v.trim().parse::<u8>() {
                        s.opacity = n.clamp(MIN_OPACITY, MAX_OPACITY);
                    }
                }
                "position" => {
                    s.position = match v.trim() {
                        "top-left" => Position::TopLeft,
                        "bottom-right" => Position::BottomRight,
                        "bottom-left" => Position::BottomLeft,
                        _ => Position::TopRight,
                    }
                }
                "only_spotify" => {
                    if let Ok(b) = v.trim().parse() {
                        s.only_spotify = b;
                    }
                }
                _ => {}
            }
        }
        s
    }
    pub fn encode(self) -> String {
        format!(
            "seconds={}\nopacity={}\nposition={}\nonly_spotify={}\n",
            self.seconds,
            self.opacity,
            match self.position {
                Position::TopRight => "top-right",
                Position::TopLeft => "top-left",
                Position::BottomRight => "bottom-right",
                Position::BottomLeft => "bottom-left",
            },
            self.only_spotify
        )
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackKey {
    pub source: String,
    pub title: String,
    pub artist: String,
    pub album: String,
}
#[derive(Debug, Default)]
pub struct Deduper(Option<TrackKey>);
impl Deduper {
    pub fn new_track(&mut self, candidate: Option<TrackKey>, playing: bool) -> bool {
        let Some(k) = candidate else {
            self.0 = None;
            return false;
        };
        if !playing || k.title.trim().is_empty() || self.0.as_ref() == Some(&k) {
            return false;
        }
        self.0 = Some(k);
        true
    }
}
/// A validated SMTC timeline relative to the beginning of the track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaybackTiming {
    pub elapsed_ms: u64,
    pub duration_ms: u64,
}
impl PlaybackTiming {
    pub fn from_ticks(start: i64, end: i64, position: i64) -> Option<Self> {
        let duration_ms = end.checked_sub(start)? / 10_000;
        if duration_ms <= 0 {
            return None;
        }
        let elapsed_ms = (position.saturating_sub(start) / 10_000).clamp(0, duration_ms);
        Some(Self {
            elapsed_ms: elapsed_ms as u64,
            duration_ms: duration_ms as u64,
        })
    }
    pub fn elapsed(self, since_ms: u64, playing: bool) -> u64 {
        self.elapsed_ms
            .saturating_add(if playing { since_ms } else { 0 })
            .min(self.duration_ms)
    }
}
pub fn format_time(ms: u64) -> String {
    let n = ms / 1_000;
    if n >= 3_600 {
        format!("{}:{:02}:{:02}", n / 3_600, n / 60 % 60, n % 60)
    } else {
        format!("{}:{:02}", n / 60, n % 60)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn key(title: &str) -> TrackKey {
        TrackKey {
            title: title.into(),
            source: "Spotify".into(),
            artist: "Artist".into(),
            album: "Album".into(),
        }
    }
    #[test]
    fn timelines_validate_and_clamp() {
        assert_eq!(PlaybackTiming::from_ticks(0, 0, 0), None);
        assert_eq!(PlaybackTiming::from_ticks(10_000, 1, 0), None);
        let t = PlaybackTiming::from_ticks(10_000_000, 61_000_000, 31_000_000).unwrap();
        assert_eq!(
            t,
            PlaybackTiming {
                elapsed_ms: 2100,
                duration_ms: 5100
            }
        );
        assert_eq!(t.elapsed(1_000, true), 3100);
        assert_eq!(t.elapsed(1_000, false), 2100);
        assert_eq!(t.elapsed(u64::MAX, true), 5100);
        assert_eq!(
            PlaybackTiming::from_ticks(0, 10_000, -10_000)
                .unwrap()
                .elapsed_ms,
            0
        );
        assert_eq!(format_time(185_000), "3:05");
        assert_eq!(format_time(3_665_000), "1:01:05");
    }
    #[test]
    fn settings_round_trip() {
        let s = Settings {
            seconds: 8,
            opacity: 65,
            position: Position::BottomLeft,
            only_spotify: false,
        };
        assert_eq!(Settings::parse(&s.encode()), s);
    }
    #[test]
    fn arbitrary_display_values_round_trip_and_validate() {
        let d = Settings::default();
        let s = d.with_display(7, 73).unwrap();
        assert_eq!(Settings::parse(&s.encode()), s);
        assert_eq!(d.with_display(1, 10).unwrap().seconds, 1);
        assert_eq!(d.with_display(120, 100).unwrap().opacity, 100);
        for (seconds, opacity) in [(0, 73), (121, 73), (7, 9), (7, 101), (7, u32::MAX)] {
            assert!(d.with_display(seconds, opacity).is_none());
        }
        assert_eq!(s.position, d.position);
        assert_eq!(s.only_spotify, d.only_spotify);
    }
    #[test]
    fn invalid_settings_clamped() {
        let s =
            Settings::parse("seconds=999\nopacity=0\nposition=unknown\nonly_spotify=x\nunknown=x");
        assert_eq!(s.seconds, MAX_SECONDS);
        assert_eq!(s.opacity, MIN_OPACITY);
        assert_eq!(s.position, Position::TopRight);
        assert!(s.only_spotify);
    }
    #[test]
    fn duplicate_ignored_and_pause_not_triggered() {
        let mut d = Deduper::default();
        assert!(!d.new_track(Some(key("track")), false));
        assert!(d.new_track(Some(key("track")), true));
        assert!(!d.new_track(Some(key("track")), true));
        assert!(!d.new_track(Some(key("other")), false));
        assert!(d.new_track(Some(key("other")), true));
    }
    #[test]
    fn reconnect_and_empty_title() {
        let mut d = Deduper::default();
        assert!(!d.new_track(Some(key("   ")), true));
        assert!(d.new_track(Some(key("A")), true));
        assert!(!d.new_track(None, false));
        assert!(d.new_track(Some(key("A")), true));
    }
}
