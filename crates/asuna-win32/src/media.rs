//! Native Windows SMTC media session reader and track-change tracker.
//!
//! Uses WinRT `GlobalSystemMediaTransportControlsSessionManager` directly in Rust,
//! eliminating the legacy PowerShell `conf/smtc_worker.ps1` subprocess.

use asuna_core::AiMessages;

/// Normalized playback state reported by the active media session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlaybackStatus {
    Playing,
    Paused,
    Stopped,
    Unknown,
}

impl PlaybackStatus {
    /// Human-readable label matching the Java version.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Playing => "Playing",
            Self::Paused => "Paused",
            Self::Stopped => "Stopped",
            Self::Unknown => "Unknown",
        }
    }

    /// Parses a status label lossily from text.
    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "playing" => Self::Playing,
            "paused" => Self::Paused,
            "stopped" | "closed" | "" => Self::Stopped,
            _ => Self::Unknown,
        }
    }
}

/// Snapshot of the currently active media track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaInfo {
    pub status: PlaybackStatus,
    pub artist: String,
    pub title: String,
}

impl MediaInfo {
    /// Returns an empty stopped media snapshot.
    pub fn empty() -> Self {
        Self {
            status: PlaybackStatus::Stopped,
            artist: String::new(),
            title: String::new(),
        }
    }

    /// Creates a trimmed [`MediaInfo`].
    pub fn new(status: PlaybackStatus, artist: &str, title: &str) -> Self {
        Self {
            status,
            artist: artist.trim().to_string(),
            title: title.trim().to_string(),
        }
    }

    /// Returns `true` when playback is actively running.
    pub fn is_playing(&self) -> bool {
        self.status == PlaybackStatus::Playing
    }

    /// Returns `true` when either artist or title is non-empty.
    pub fn has_track(&self) -> bool {
        !self.title.is_empty() || !self.artist.is_empty()
    }

    /// Normalized key for deduplicating repeated polls of the same track.
    pub fn track_key(&self) -> String {
        if !self.has_track() {
            return String::new();
        }
        format!("{} - {}", self.artist, self.title)
            .trim()
            .to_lowercase()
    }

    /// Human-readable display label: `"Artist - Title (Status)"` or localized empty text.
    pub fn format_display(&self, messages: &AiMessages) -> String {
        if !self.has_track() {
            return messages.format(
                "AiMediaNoTrack",
                "No media playing right now ({0})",
                &[self.status.display_name()],
            );
        }
        if self.artist.is_empty() {
            return format!("{} ({})", self.title, self.status.display_name());
        }
        if self.title.is_empty() {
            return format!("{} ({})", self.artist, self.status.display_name());
        }
        format!(
            "{} - {} ({})",
            self.artist,
            self.title,
            self.status.display_name()
        )
    }
}

/// Parses a tab-delimited line (`Status\tArtist\tTitle`) for legacy compatibility/tests.
pub fn parse_worker_line(line: &str) -> MediaInfo {
    if line.trim().is_empty() {
        return MediaInfo::empty();
    }
    let mut parts = line.splitn(3, '\t');
    let status = PlaybackStatus::from_str_lossy(parts.next().unwrap_or_default());
    let artist = parts.next().unwrap_or_default().trim();
    let title = parts.next().unwrap_or_default().trim();
    if artist.is_empty() && title.is_empty() {
        MediaInfo::new(status, "", "")
    } else {
        MediaInfo::new(status, artist, title)
    }
}

/// Abstract media session reader enabling deterministic unit testing.
pub trait MediaSessionProvider: Send + Sync {
    /// Queries the current playback state without panicking.
    fn fetch_current_media(&self) -> MediaInfo;
}

/// Native WinRT SMTC media provider.
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsSmtcMediaProvider;

impl WindowsSmtcMediaProvider {
    /// Creates a new native Windows SMTC provider.
    pub const fn new() -> Self {
        Self
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
impl MediaSessionProvider for WindowsSmtcMediaProvider {
    fn fetch_current_media(&self) -> MediaInfo {
        match query_smtc() {
            Ok(info) => info,
            Err(err) => {
                tracing::debug!("SMTC query returned no active session: {err}");
                MediaInfo::empty()
            }
        }
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn query_smtc() -> windows::core::Result<MediaInfo> {
    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSessionManager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus,
    };
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

    // Ignore S_FALSE / RPC_E_CHANGED_MODE if the calling thread already initialized COM.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };

    let manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()?.get()?;
    let Ok(session) = manager.GetCurrentSession() else {
        return Ok(MediaInfo::empty());
    };

    let status = match session.GetPlaybackInfo().and_then(|p| p.PlaybackStatus()) {
        Ok(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing) => {
            PlaybackStatus::Playing
        }
        Ok(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Paused) => {
            PlaybackStatus::Paused
        }
        Ok(
            GlobalSystemMediaTransportControlsSessionPlaybackStatus::Stopped
            | GlobalSystemMediaTransportControlsSessionPlaybackStatus::Closed,
        ) => PlaybackStatus::Stopped,
        _ => PlaybackStatus::Unknown,
    };

    let (artist, title) = match session.TryGetMediaPropertiesAsync().and_then(|op| op.get()) {
        Ok(props) => (
            props.Artist().map(|s| s.to_string()).unwrap_or_default(),
            props.Title().map(|s| s.to_string()).unwrap_or_default(),
        ),
        Err(_) => (String::new(), String::new()),
    };

    Ok(MediaInfo::new(status, &artist, &title))
}

#[cfg(not(windows))]
impl MediaSessionProvider for WindowsSmtcMediaProvider {
    fn fetch_current_media(&self) -> MediaInfo {
        MediaInfo::empty()
    }
}

/// Deduplicates media polls and returns an event only when a new track starts playing.
pub struct MediaSessionTracker<P: MediaSessionProvider = WindowsSmtcMediaProvider> {
    provider: P,
    paused: bool,
    last_track_key: String,
}

impl<P: MediaSessionProvider> MediaSessionTracker<P> {
    /// Creates a new tracker wrapping `provider`.
    pub fn new(provider: P) -> Self {
        Self {
            provider,
            paused: false,
            last_track_key: String::new(),
        }
    }

    /// Pauses or resumes polling (e.g. paused during an active LoL match).
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    /// Returns whether polling is currently paused.
    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// Returns the last notified normalized track key.
    pub fn last_track_key(&self) -> &str {
        &self.last_track_key
    }

    /// Polls once and returns `Some(info)` if a new track started playing.
    pub fn poll_once(&mut self) -> Option<MediaInfo> {
        if self.paused {
            return None;
        }
        let info = self.provider.fetch_current_media();
        if !info.is_playing() || !info.has_track() {
            return None;
        }
        let key = info.track_key();
        if key.is_empty() || key == self.last_track_key {
            return None;
        }
        self.last_track_key = key;
        Some(info)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    struct MockMediaProvider(Arc<Mutex<MediaInfo>>);

    impl MediaSessionProvider for MockMediaProvider {
        fn fetch_current_media(&self) -> MediaInfo {
            self.0.lock().unwrap().clone()
        }
    }

    #[test]
    fn track_change_sequence_stopped_a_a_b() {
        let msgs = AiMessages::default();
        let state = Arc::new(Mutex::new(MediaInfo::empty()));
        let mut tracker = MediaSessionTracker::new(MockMediaProvider(Arc::clone(&state)));

        assert!(tracker.poll_once().is_none());

        *state.lock().unwrap() = MediaInfo::new(PlaybackStatus::Playing, "Linkin Park", "Numb");
        let first = tracker.poll_once().unwrap();
        assert_eq!(first.format_display(&msgs), "Linkin Park - Numb (Playing)");

        assert!(tracker.poll_once().is_none());

        *state.lock().unwrap() = MediaInfo::new(PlaybackStatus::Playing, "Ado", "Usseewa");
        let second = tracker.poll_once().unwrap();
        assert_eq!(second.format_display(&msgs), "Ado - Usseewa (Playing)");
    }

    #[test]
    fn ignores_paused_empty_and_tracker_pause() {
        let state = Arc::new(Mutex::new(MediaInfo::empty()));
        let mut tracker = MediaSessionTracker::new(MockMediaProvider(Arc::clone(&state)));

        assert!(tracker.poll_once().is_none());

        *state.lock().unwrap() = MediaInfo::new(PlaybackStatus::Paused, "Artist", "Paused Song");
        assert!(tracker.poll_once().is_none());

        *state.lock().unwrap() = MediaInfo::new(PlaybackStatus::Playing, "", "");
        assert!(tracker.poll_once().is_none());

        *state.lock().unwrap() =
            MediaInfo::new(PlaybackStatus::Playing, "Daft Punk", "One More Time");
        tracker.set_paused(true);
        assert!(tracker.poll_once().is_none());

        tracker.set_paused(false);
        assert!(tracker.poll_once().is_some());
    }

    #[test]
    fn worker_line_parser_matches_java_parity() {
        let msgs = AiMessages::default();
        let play = parse_worker_line("Playing\tQueen\tBohemian Rhapsody");
        assert_eq!(play.status, PlaybackStatus::Playing);
        assert_eq!(
            play.format_display(&msgs),
            "Queen - Bohemian Rhapsody (Playing)"
        );

        let stop = parse_worker_line("Stopped\t\t");
        assert_eq!(stop.status, PlaybackStatus::Stopped);
        assert!(!stop.has_track());
    }

    #[test]
    fn live_smtc_provider_does_not_panic() {
        let info = WindowsSmtcMediaProvider::new().fetch_current_media();
        let msgs = AiMessages::default();
        let _display = info.format_display(&msgs);
    }
}
