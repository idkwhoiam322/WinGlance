use std::collections::hash_map::RandomState;
use std::fmt;
use std::hash::BuildHasher;
use std::ops::Deref;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;
use windows::Win32::UI::WindowsAndMessaging::WM_APP;

use crate::palette::Palette;

/// Posted by the event forwarder to wake the main window and the overlay
/// when SMTC events arrive. Both windows keep their own queue and drain it
/// on this message.
pub const MEDIA_EVENT_MSG: u32 = WM_APP + 1;
/// Posted by the main window's tray menu to toggle overlay notifications.
pub const TOGGLE_MSG: u32 = WM_APP + 3;
/// Posted by the positioner to the main window with the chosen custom position
/// (X in wParam, Y in lParam, logical pixels). Routing through the main window
/// keeps a single owner of the in-memory config, so a position commit can never
/// clobber a concurrent settings change with a stale disk reload.
pub const POSITION_MSG: u32 = WM_APP + 5;
/// Same contract as `POSITION_MSG`, but for the independent Compact position
/// (`compact_position_x`/`compact_position_y`): posted by the compact-mode
/// positioner, handled by the same single-owner rule.
pub const COMPACT_POSITION_MSG: u32 = WM_APP + 9;
/// Posted by the restart-handoff helper when a background handoff attempt
/// returns without exiting the process (failure only). The UI thread handles
/// the completion; the helper never manipulates window state directly.
pub const RESTART_RESULT_MSG: u32 = WM_APP + 14;

/// Every app-private window message id in the binary, as one inventory the
/// compiler checks for collisions. Each message is currently posted only to
/// the window whose proc handles its id; a duplicated numeric id would make
/// the next change — routing any message to another window — silently execute
/// the wrong handler. The `WM_APP + 13` UIA activation id is enumerated here
/// too, and the picker UIA action message is tracked here as well.
/// Maintenance contract: adding (or renumbering) any app-private message id
/// must update this list — the compiler only checks ids it can see.
pub(crate) const APP_PRIVATE_MESSAGE_IDS: [u32; 17] = [
    MEDIA_EVENT_MSG,
    TOGGLE_MSG,
    POSITION_MSG,
    COMPACT_POSITION_MSG,
    RESTART_RESULT_MSG,
    crate::main_window::WM_TRAY,
    crate::main_window::WM_SETTINGS_ACTIVATE_MSG,
    crate::main_window::WM_SETTINGS_SNAPSHOT_MSG,
    crate::main_window::WM_SETTINGS_FOCUS_MSG,
    crate::main_window::WM_SETTINGS_PREVIEW_MSG,
    crate::main_window::WM_LOGS_COPY_RESULT_MSG,
    crate::overlay::TIMER_ANIMATION_MSG,
    crate::overlay::FOREGROUND_CHANGE_MSG,
    crate::process_picker::PICKER_RESULT_MSG,
    crate::process_picker::AUTO_SOURCES_RESULT_MSG,
    crate::process_picker::PINNED_SOURCE_RESULT_MSG,
    crate::process_picker::PICKER_UIA_ACTION_MSG,
];
const _: () = {
    let ids = APP_PRIVATE_MESSAGE_IDS;
    let len = ids.len();
    let mut i = 0;
    while i < len {
        let mut j = i + 1;
        while j < len {
            assert!(ids[i] != ids[j], "app-private window message ids must be unique");
            j += 1;
        }
        i += 1;
    }
};

/// Stable process-local identity for one media source plus its bounded
/// user-facing label. Equality and hashing include a keyed 128-bit fingerprint
/// of the full raw AUMID, so two distinct AUMIDs that collapse to the same
/// friendly label cannot share cooldowns, caches, queue slots, or playback
/// state. The raw AUMID is intentionally not retained after construction.
#[derive(Clone, Eq, Hash, PartialEq)]
pub struct SourceIdentity {
    fingerprint: [u64; 2],
    label: Arc<String>,
}

impl SourceIdentity {
    pub(crate) fn from_raw_and_label(raw: &str, label: impl Into<String>) -> Self {
        Self {
            fingerprint: Self::fingerprint(raw),
            label: Arc::new(label.into()),
        }
    }

    fn fingerprint(raw: &str) -> [u64; 2] {
        static HASHERS: OnceLock<(RandomState, RandomState)> = OnceLock::new();
        let (first, second) = HASHERS.get_or_init(|| (RandomState::new(), RandomState::new()));
        [first.hash_one(raw), second.hash_one(raw)]
    }

    pub fn as_str(&self) -> &str {
        &self.label
    }

    #[cfg(test)]
    pub(crate) fn for_test(label: impl AsRef<str>) -> Self {
        let label = label.as_ref();
        Self::from_raw_and_label(label, label)
    }
}

impl Default for SourceIdentity {
    fn default() -> Self {
        Self {
            fingerprint: [0, 0],
            label: Arc::new(String::new()),
        }
    }
}

impl Deref for SourceIdentity {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        self.as_str()
    }
}

impl fmt::Display for SourceIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl fmt::Debug for SourceIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SourceIdentity")
            .field("label", &self.as_str())
            .field("fingerprint", &self.fingerprint)
            .finish()
    }
}

impl From<&str> for SourceIdentity {
    fn from(value: &str) -> Self {
        Self::from_raw_and_label(value, value)
    }
}

impl From<String> for SourceIdentity {
    fn from(value: String) -> Self {
        let fingerprint = Self::fingerprint(&value);
        Self {
            fingerprint,
            label: Arc::new(value),
        }
    }
}

impl From<&SourceIdentity> for SourceIdentity {
    fn from(value: &SourceIdentity) -> Self {
        value.clone()
    }
}

impl PartialEq<str> for SourceIdentity {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for SourceIdentity {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for SourceIdentity {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other
    }
}

#[derive(Debug)]
pub(crate) struct ArtworkLifetime {
    bytes: u64,
    in_flight: Arc<AtomicU64>,
}

impl Drop for ArtworkLifetime {
    fn drop(&mut self) {
        let _ = self
            .in_flight
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
                Some(current.saturating_sub(self.bytes))
            });
    }
}

#[derive(Debug, Clone, Default)]
pub struct TrackInfo {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Album artist, when provided by the source. Used as a fallback when the
    /// album title is empty (some apps populate one but not the other).
    pub album_artist: String,
    /// Subtitle (e.g. a podcast episode name or video title), when provided.
    pub subtitle: String,
    /// Raw artwork bytes (JPEG/PNG) behind an Arc: events are cloned into two
    /// window queues, and history clones get stripped, so the byte copy would
    /// be pure waste on every track change. Also the identity used for
    /// same-media comparisons and cache keying.
    pub artwork: Option<Arc<[u8]>>,
    /// The artwork decoded once by the SMTC worker into premultiplied BGRA
    /// (the layout AlphaBlend/StretchDIBits consume), at the fixed
    /// `ARTWORK_DECODE`² size — both windows derive the side from the buffer
    /// length, so any size works. The cover is contained and centered in the
    /// square, with fully transparent bars, so a rectangular cover keeps its
    /// whole frame; `decoded_art_size` records the image's size inside the
    /// buffer. Neither window ever runs the image decode on its UI thread.
    /// The raw bytes stay attached (above) for identity and fingerprinting.
    pub decoded_art: Option<Arc<[u8]>>,
    /// Size of the contained image inside `decoded_art`, in pixels. The
    /// buffer is always `ARTWORK_DECODE`², so this is what tells a rectangular
    /// cover apart from a square one; the bars around it are transparent.
    /// `None` when there is no decode.
    pub decoded_art_size: Option<(u16, u16)>,
    /// Shared accounting token for artwork admitted to the downstream event
    /// path. Every clone that can still retain the raw/decode buffers shares
    /// this token; its final Drop returns the reservation to the global
    /// in-flight budget. Worker-side cache snapshots never carry a token.
    pub(crate) artwork_lifetime: Option<Arc<ArtworkLifetime>>,
    /// The two-color palette derived once per track identity (source + title +
    /// artist) by the SMTC worker at emit time, from the fixed-size decode.
    /// Cached by identity in the worker, so a source that re-encodes its
    /// thumbnail between reads (different bytes, same cover) can never shift
    /// the pill's accent colors — the UI uses this when present instead of
    /// recomputing from `decoded_art`.
    pub palette: Option<Palette>,
    /// App icon (premultiplied BGRA pixel data) extracted from the source's
    /// AUMID via the shell, cached per-app and shared across track clones.
    pub app_icon: Option<Arc<[u8]>>,
    pub source_app: SourceIdentity,
    /// Total duration in seconds, when the app reports timeline info.
    pub duration_secs: Option<u64>,
    /// 1-based track number within the album, when provided.
    pub track_number: Option<u32>,
    /// Total track count within the album, when provided.
    pub track_count: Option<u32>,
    /// Genre, when provided.
    pub genre: Option<String>,
    /// Playback position in seconds at event time. None when the source does
    /// not report timeline position.
    pub position_secs: Option<f64>,
    /// Playback rate (1.0 = normal). None when not reported.
    pub playback_rate: Option<f64>,
    /// Content type reported by the source (music / video / image). `Image`
    /// pills are suppressed by the worker; the type only changes the glyph on
    /// track-change pills.
    pub playback_type: PlaybackType,
    /// The playback state reported by the source in the same `GetPlaybackInfo`
    /// call that produced this snapshot (Playing / Paused / Stopped). The
    /// authoritative state for the pill: a `TrackChanged` is emitted alongside a
    /// `PlaybackStateChanged` only when the two genuinely differ, so the
    /// snapshot must not default to Playing and swallow a genuine pause/stop.
    /// None means the source reported a transitional status (Opened/Changing) or
    /// the read did not capture a state; callers fall back to the remembered
    /// per-source state, then Playing.
    pub playback_state: Option<PlaybackState>,
    /// Monotonic per-source artwork generation, bumped only when distinct
    /// decoded bytes are attached. Lets the overlay drop late decodes that
    /// reordered behind a newer track of the same source across a worker
    /// restart (B→A→B flash). 0 means "no version yet".
    pub art_generation: u64,
    /// Monotonic instant captured by the worker at read time; the UI thread
    /// estimates the live position from it. None when position is unknown.
    pub position_updated_at: Option<Instant>,
}

/// Whether two artwork buffers denote the same cover: the same allocation
/// (shared Arc clones) or byte-identical contents. Strict about presence —
/// art gained or lost on one side is a different identity, which is what
/// lets a recreated session with a genuinely new cover escape dedup. Shared
/// by `same_media` and the overlay's art cache so every site compares
/// covers identically.
pub fn artwork_same(a: Option<&[u8]>, b: Option<&[u8]>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => std::ptr::eq(a.as_ptr(), b.as_ptr()) || a == b,
        (None, None) => true,
        _ => false,
    }
}

/// Formats a duration in seconds as m:ss, switching to h:mm:ss at one hour
/// so a 3661 s podcast reads "1:01:01" instead of the misleading "61:01".
/// Shared by the meta line (whose callers prefix their own glyphs) and the
/// history pane's DURATION column, so the two can never disagree.
fn write_duration_secs(output: &mut String, secs: u64) {
    use std::fmt::Write as _;

    if secs >= 3600 {
        write!(output, "{}:{:02}:{:02}", secs / 3600, (secs % 3600) / 60, secs % 60)
            .expect("writing to a String cannot fail");
    } else {
        write!(output, "{}:{:02}", secs / 60, secs % 60).expect("writing to a String cannot fail");
    }
}

pub fn format_duration_secs(secs: u64) -> String {
    let mut output = String::new();
    write_duration_secs(&mut output, secs);
    output
}

impl TrackInfo {
    /// Attaches the already-reserved downstream artwork budget to this
    /// snapshot. The token is cloned with the track and releases exactly once
    /// when the final artwork-bearing clone disappears.
    pub(crate) fn attach_artwork_lifetime(&mut self, in_flight: Arc<AtomicU64>, bytes: u64) {
        debug_assert!(self.artwork_lifetime.is_none());
        if bytes != 0 {
            self.artwork_lifetime = Some(Arc::new(ArtworkLifetime { bytes, in_flight }));
        }
    }

    /// Appends the non-duration parts of the meta line (album, track n/c,
    /// genre) to `line`, each after a ` · ` separator unless `line` is empty.
    /// Shared by the history text and the overlay's split prefix/suffix form.
    fn push_meta_suffix(&self, line: &mut String, include_album: bool) {
        use std::fmt::Write as _;

        if include_album {
            let album_line = if !self.album.trim().is_empty() {
                Some(self.album.as_str())
            } else if !self.subtitle.trim().is_empty() {
                Some(self.subtitle.as_str())
            } else if !self.album_artist.trim().is_empty() {
                Some(self.album_artist.as_str())
            } else {
                None
            };
            if let Some(part) = album_line {
                if !line.is_empty() {
                    line.push_str(" · ");
                }
                line.push_str(part);
            }
        }
        if let (Some(n), Some(c)) = (self.track_number, self.track_count) {
            if !line.is_empty() {
                line.push_str(" · ");
            }
            write!(line, "{n}/{c}").expect("writing to a String cannot fail");
        }
        if let Some(genre) = &self.genre
            && !genre.trim().is_empty()
        {
            if !line.is_empty() {
                line.push_str(" · ");
            }
            line.push_str(genre);
        }
    }

    /// Compact secondary info line: album (or subtitle/album-artist fallback) ·
    /// duration · track n/c · genre. Only the parts the app actually provided
    /// are included. When the album title is empty, the subtitle or album
    /// artist is shown instead so the line still carries useful context.
    pub fn meta_line(&self, include_album: bool) -> String {
        // This line has at most four components. Building it directly avoids
        // allocating a Vec<String>, cloning borrowed album/genre strings, and
        // then allocating again for join(). The returned String is the only
        // aggregate buffer.
        let mut line = String::new();
        if let Some(d) = self.duration_secs {
            // The stopwatch glyph labels the number as a duration; without it
            // "3:45" reads ambiguously in a line of text.
            line.push_str("⏱ ");
            write_duration_secs(&mut line, d);
        }
        self.push_meta_suffix(&mut line, include_album);
        line
    }

    /// Splits the meta line for the overlay. The duration prefix (with the
    /// separator before the remaining parts) is drawn beside the vector clock
    /// icon and stays fixed; only the returned text scrolls when it
    /// overflows. The stopwatch glyph is omitted, so the emoji never renders
    /// through the GDI text path. The session history keeps `meta_line`'s
    /// single glyph-prefixed string.
    pub fn meta_line_for_overlay(&self, include_album: bool) -> (Option<String>, String) {
        let mut text = String::new();
        self.push_meta_suffix(&mut text, include_album);
        let prefix = self.duration_secs.map(|secs| {
            let mut prefix = String::new();
            write_duration_secs(&mut prefix, secs);
            if !text.is_empty() {
                prefix.push_str(" ·");
            }
            prefix
        });
        (prefix, text)
    }

    /// Whether `other` denotes the same logical media item as `self` for
    /// update-vs-new-pill/history decisions. Title/artist alone are not enough:
    /// sources can legitimately play two items with the same labels. Artwork is
    /// also not a complete identity because SMTC commonly reports it one read
    /// late (or omits it on metadata-only polls).
    ///
    /// Therefore every *known on both sides* identity discriminator must agree
    /// before a one-sided/missing-art snapshot may merge: duration, track
    /// number/count, album/subtitle/album-artist, playback type, and artwork
    /// generation. Unknown/late fields remain compatible, preserving the normal
    /// title-first -> artwork-later refresh. When both covers exist, their bytes
    /// must also agree. This keeps enrichment in place while a contradictory
    /// same-title transition is always treated as new media.
    pub fn same_media(&self, other: &TrackInfo) -> bool {
        fn known_eq<T: PartialEq>(a: Option<&T>, b: Option<&T>) -> bool {
            a.zip(b).is_none_or(|(a, b)| a == b)
        }
        fn known_text_eq(a: &str, b: &str) -> bool {
            a.trim().is_empty() || b.trim().is_empty() || a == b
        }

        let playback_type_compatible = self.playback_type == PlaybackType::Unknown
            || other.playback_type == PlaybackType::Unknown
            || self.playback_type == other.playback_type;
        let art_generation_compatible =
            self.art_generation == 0 || other.art_generation == 0 || self.art_generation == other.art_generation;
        let metadata_compatible = known_eq(self.duration_secs.as_ref(), other.duration_secs.as_ref())
            && known_eq(self.track_number.as_ref(), other.track_number.as_ref())
            && known_eq(self.track_count.as_ref(), other.track_count.as_ref())
            && known_text_eq(&self.album, &other.album)
            && known_text_eq(&self.subtitle, &other.subtitle)
            && known_text_eq(&self.album_artist, &other.album_artist)
            && playback_type_compatible
            && art_generation_compatible;

        self.source_app == other.source_app
            && self.title == other.title
            && self.artist == other.artist
            && metadata_compatible
            && match (&self.artwork, &other.artwork) {
                (Some(_), Some(_)) => artwork_same(self.artwork.as_deref(), other.artwork.as_deref()),
                _ => true,
            }
    }

    /// Merges a later metadata refresh of the same media item into this
    /// entry: every displayed field is updated when the incoming snapshot
    /// carries a value, so a late refresh cannot silently drop fields the
    /// SMTC worker emits (duration, genre, subtitle, album artist, track
    /// position, app icon). Artwork and its decode are the exception: SMTC
    /// reads them only on some passes, so a "no art this pass" refresh must
    /// not clobber the already-queued cover. The worker's own merge inherits
    /// stored values when a read is empty, so "incoming wins when present"
    /// never regresses a field that is already displayed.
    pub fn merge_late_metadata(&mut self, incoming: &TrackInfo) {
        if !incoming.album.trim().is_empty() {
            self.album = incoming.album.clone();
        }
        if !incoming.album_artist.trim().is_empty() {
            self.album_artist = incoming.album_artist.clone();
        }
        if !incoming.subtitle.trim().is_empty() {
            self.subtitle = incoming.subtitle.clone();
        }
        if incoming.artwork.is_some() {
            self.artwork = incoming.artwork.clone();
        }
        if incoming.decoded_art.is_some() {
            self.decoded_art = incoming.decoded_art.clone();
            self.decoded_art_size = incoming.decoded_art_size;
        }
        if incoming.artwork.is_some() || incoming.decoded_art.is_some() {
            self.artwork_lifetime = incoming.artwork_lifetime.clone();
        }
        if incoming.app_icon.is_some() {
            self.app_icon = incoming.app_icon.clone();
        }
        if let Some(duration) = incoming.duration_secs {
            self.duration_secs = Some(duration);
        }
        if let Some(number) = incoming.track_number {
            self.track_number = Some(number);
        }
        if let Some(count) = incoming.track_count {
            self.track_count = Some(count);
        }
        if let Some(genre) = &incoming.genre
            && !genre.trim().is_empty()
        {
            self.genre = Some(genre.clone());
        }
        if incoming.position_secs.is_some() {
            self.position_secs = incoming.position_secs;
        }
        if incoming.playback_rate.is_some() {
            self.playback_rate = incoming.playback_rate;
        }
        if incoming.position_updated_at.is_some() {
            self.position_updated_at = incoming.position_updated_at;
        }
        // The authoritative playback state is read with the rest of the snapshot;
        // a later read that carries it supersedes a previously stored value.
        if incoming.playback_state.is_some() {
            self.playback_state = incoming.playback_state;
        }
        self.art_generation = self.art_generation.max(incoming.art_generation);
    }

    /// Consumes a track snapshot and returns the text-only form the session
    /// history stores. The history renders text only, and the image fields are
    /// `Arc`-pinned buffers (raw cover, its decode, the app icon) plus the
    /// cover-derived palette — retaining them across hundreds of rows would pin
    /// megabytes and keep recolor data no history site reads. Every history
    /// insert and in-place update funnels through here so no path can store
    /// image bytes.
    pub fn into_history_text(self) -> TrackInfo {
        TrackInfo {
            artwork: None,
            decoded_art: None,
            artwork_lifetime: None,
            palette: None,
            app_icon: None,
            ..self
        }
    }
}

/// Recovers the owned event from a queue's transport `Arc`: zero-copy when
/// this window is the last holder of the shared allocation (the usual case —
/// each event lives in exactly one window queue), a full clone while the
/// other window still holds its reference.
pub fn media_event_into_owned(event: Arc<MediaEvent>) -> MediaEvent {
    Arc::try_unwrap(event).unwrap_or_else(|shared| (*shared).clone())
}

/// The artwork bytes an event pins in flight: the raw cover plus the fixed
/// 256² decode buffer. Only `TrackChanged` carries image payloads; every
/// other variant is plain data. The palette (a few hundred bytes) and the
/// cached app icon (bounded by the per-app icon cache, shared across clones)
/// are not counted — the raw cover (up to `MAX_THUMBNAIL_BYTES`) and the
/// decode dominate and are exactly what a wedged forwarder would retain.
/// Used by the SMTC worker before admission. Once admitted, the same byte
/// count is owned by `TrackInfo`'s shared artwork-lifetime token and is freed
/// only when the final artwork-bearing clone disappears.
pub(crate) fn artwork_bytes(event: &MediaEvent) -> u64 {
    match event {
        MediaEvent::TrackChanged(track) => {
            track.artwork.as_deref().map_or(0, |bytes| bytes.len() as u64)
                + track.decoded_art.as_deref().map_or(0, |bytes| bytes.len() as u64)
        }
        _ => 0,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackState {
    Playing,
    Paused,
    Stopped,
    /// Overlay-only "a new track is now playing" state, used to draw the
    /// music-note symbol on track-change pills. Never produced by SMTC.
    NowPlaying,
}

/// Content type as reported by SMTC's `PlaybackInfo.PlaybackType`. Rendered
/// only on track-change pills: `Music`/`Unknown` draw the music note, `Video`
/// draws a video-player glyph, `Image` never renders — the worker suppresses
/// image pills entirely. State pills (▶/‖/■) ignore it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaybackType {
    /// The source did not report a type. Renders like `Music`.
    #[default]
    Unknown,
    Music,
    Video,
    Image,
}

// `TrackChanged` carries the full `TrackInfo` (the other variants are far
// smaller). Boxing it would ripple through every construction and match site
// for no real gain — the heavy fields are already `Arc`-backed, so cloning
// the enum copies only cheap pointers plus the small inline `String`/`f64`s.
#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum MediaEvent {
    TrackChanged(TrackInfo),
    PlaybackStateChanged(PlaybackState, SourceIdentity),
    /// A session was seen but is not tracked (rejected by `media_sources`
    /// or on the churn cool-down). Carries whatever display info SMTC exposed
    /// at discovery time. The history records it as a muted row so all media
    /// sources are visible. `accepted` is retained for backward-compatible
    /// transport/tests; the main window derives its history disposition from
    /// the event kind and current notification state instead of treating this
    /// boolean as a user-facing reason.
    SessionRejected {
        source_app: SourceIdentity,
        title: String,
        artist: String,
        state: PlaybackState,
        accepted: bool,
    },
    /// The SMTC worker gave up after repeated failures (stall or exit) and
    /// media notifications will not resume until the app restarts. Emitted
    /// once by the supervisor. History-only: the overlay never renders it.
    WorkerFailed {
        reason: String,
    },
    /// The in-flight artwork byte budget dropped a cover payload at emit time
    /// (`MAX_IN_FLIGHT_ARTWORK_BYTES`): the UI was not keeping up, so queued
    /// artwork exceeded the budget and the payload was stripped (metadata
    /// kept, the pill renders a placeholder). Emitted at most once per app
    /// run by the worker; the main window surfaces it as a one-shot tray
    /// note. Never rendered as a pill and never stored in history.
    ArtworkBudgetExceeded,
    /// Live playback position update, separate from `TrackChanged` so the
    /// progress bar can track position and seeks without re-emitting a track
    /// pill. Carries position, duration and rate; the overlay re-bases its
    /// estimate from it. `source_app` lets the overlay attribute the update to
    /// the session that produced it and only apply it to the content on
    /// screen. Never rendered as a pill and never stored as the active
    /// content — it is a data update only.
    ProgressChanged {
        source_app: SourceIdentity,
        position_secs: Option<f64>,
        duration_secs: Option<u64>,
        playback_rate: Option<f64>,
    },
    /// A subscribed source's sessions are all gone and its terminal settle
    /// already ran (they stayed absent past `TERMINAL_STOP_GRACE`): the
    /// source stopped or its app quit for real. Overlay hygiene event,
    /// delivered even while notifications are disabled (pre-gate, like
    /// `SessionRejected`): it retires the overlay's fast-path standby
    /// (`last_track`/`held_content`), so a later re-enable can never restore
    /// a track whose source is gone. Never rendered as a pill and never
    /// stored as the active content.
    SourceGone {
        source_app: SourceIdentity,
    },
}

/// Side length the SMTC worker decodes album art to (square), fixed for every
/// display. 256² covers a 96 px logical tile at up to ~266 % DPI; every
/// display blits this buffer downscaled (sharper than an upscale), and beyond
/// ~266 % the windows upscale it slightly (bilinear, not visible on artwork),
/// which is the pre-existing behavior at 300 %+ DPI. A fixed size keeps the
/// decoded buffer — and everything derived from it, notably the palette —
/// byte-identical for the same cover on every display. An adaptive size would
/// make those depend on the foreground window's DPI at emit time and shift
/// the palette's dominant-color pick between pill shows. Memory stays capped
/// at 256 KB per cover.
pub const ARTWORK_DECODE: u32 = 256;
/// Bytes in the fixed decoded premultiplied-BGRA artwork buffer. Keep memory
/// ceilings tied to the decode side instead of repeating a hand-computed size
/// that can drift if `ARTWORK_DECODE` changes.
pub const ARTWORK_DECODE_BYTES: usize = ARTWORK_DECODE as usize * ARTWORK_DECODE as usize * 4;
/// A single fixed decode is intentionally capped at 256 KiB. Increasing the
/// side without revisiting downstream cache/in-flight budgets is therefore a
/// compile-time failure, not a silent retained-memory increase.
const MAX_FIXED_ARTWORK_DECODE_BYTES: usize = 256 * 1024;
const _: () = assert!(ARTWORK_DECODE_BYTES <= MAX_FIXED_ARTWORK_DECODE_BYTES);

/// Artwork only ever displays at ~200px, so refusing anything larger than
/// this defeats decompression bombs (a header can claim huge dimensions
/// while the compressed payload is tiny) without affecting real album art.
/// 4096² bounds the transient decode to 64 MB RGBA (once per emitted track
/// on the worker, not per animation frame; unique covers only via the
/// generation cache) and covers observed 3000×3000 Metrolist originals with
/// margin. Higher limits grow quadratically: 8192² would allow 256 MB per
/// decode with no benefit for album art. An oversized header claiming >4096
/// is rejected via `image::Limits` before allocating the decoded buffer; the
/// residual 64 MiB for an exactly-4096 hostile image is accepted as bounded
/// per-track cost. The cap runs on the SMTC worker (decode happens there,
/// once per emitted track). JPEG/PNG only (`image` features `jpeg,png`);
/// other formats (incl. WebP) return `None` and the pill renders a
/// placeholder — no new dep, safe fallback.
const ART_MAX_DIM: u32 = 4096;

/// Decodes artwork bytes with a hard cap on source dimensions. The `image`
/// crate's dimension limits are strict, so an oversized image fails here
/// instead of allocating a huge buffer. JPEG/PNG only — WebP/Avif decode
/// returns `None` (placeholder), intentionally not decoded.
fn decode_limited(data: &[u8]) -> Option<image::DynamicImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(ART_MAX_DIM);
    limits.max_image_height = Some(ART_MAX_DIM);
    reader.limits(limits);
    reader.decode().ok()
}

/// Decodes artwork directly into the premultiplied BGRA layout that
/// StretchDIBits/AlphaBlend consume (top-down 32bpp DIB), so windows can
/// draw the cached bitmap with a single blit instead of re-converting per
/// paint. Runs on the SMTC worker thread, never on a UI thread.
///
/// The image is contained and centered in a `size × size` square, with the
/// bars left fully transparent, and its own size is returned alongside the
/// pixels. Contain keeps the whole frame: the pill can then pick any
/// aspect-preserving tile shape from the stored size instead of losing the
/// sides of a rectangular cover to a square crop at decode time. A square
/// cover fills the buffer exactly, so its decode is unchanged.
pub(crate) fn decode_artwork_pm(data: &[u8], size: usize) -> Option<(Vec<u8>, u16, u16)> {
    let image = decode_limited(data)?;
    if image.width() == 0 || image.height() == 0 || size == 0 {
        return None;
    }
    let size = size as u32;
    let scale = (size as f64 / image.width() as f64).min(size as f64 / image.height() as f64);
    let content_w = ((image.width() as f64 * scale).round() as u32).clamp(1, size);
    let content_h = ((image.height() as f64 * scale).round() as u32).clamp(1, size);
    let resized = image
        .resize_exact(content_w, content_h, image::imageops::FilterType::Triangle)
        .to_rgba8();
    let ox = ((size - content_w) / 2) as usize;
    let oy = ((size - content_h) / 2) as usize;
    let side = size as usize;
    let mut pm = vec![0u8; side * side * 4];
    for (y, row) in resized.rows().enumerate() {
        let dst_row = (oy + y) * side;
        for (x, px) in row.enumerate() {
            let off = (dst_row + ox + x) * 4;
            let a = px[3] as u32;
            pm[off] = (px[2] as u32 * a / 255) as u8;
            pm[off + 1] = (px[1] as u32 * a / 255) as u8;
            pm[off + 2] = (px[0] as u32 * a / 255) as u8;
            pm[off + 3] = a as u8;
        }
    }
    Some((pm, content_w as u16, content_h as u16))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_identity_distinguishes_raw_aumids_with_the_same_label() {
        let a = SourceIdentity::from_raw_and_label("Publisher.One_family!Player", "Player");
        let b = SourceIdentity::from_raw_and_label("Publisher.Two_family!Player", "Player");
        assert_eq!(a.as_str(), b.as_str());
        assert_ne!(a, b, "lossy display labels must never become behavior identity");
        let mut map = std::collections::HashMap::new();
        map.insert(a, 1);
        map.insert(b, 2);
        assert_eq!(map.len(), 2);
    }

    #[test]
    fn playback_states_are_compared_by_value() {
        assert_eq!(PlaybackState::Playing, PlaybackState::Playing);
        assert_ne!(PlaybackState::Playing, PlaybackState::Paused);
    }

    #[test]
    fn playback_state_event_carries_source() {
        let event = MediaEvent::PlaybackStateChanged(PlaybackState::Paused, "spotify".into());
        match event {
            MediaEvent::PlaybackStateChanged(_, source) => assert_eq!(source, "spotify"),
            _ => panic!("expected PlaybackStateChanged"),
        }
    }

    #[test]
    fn meta_line_formats_hour_long_durations_as_h_mm_ss() {
        // A 3661 s podcast must read 1:01:01, not the misleading 61:01 that
        // the m:ss form would produce for any duration >= 1 hour.
        let hour_long = TrackInfo {
            duration_secs: Some(3661),
            ..TrackInfo::default()
        };
        assert_eq!(hour_long.meta_line(true), "⏱ 1:01:01");
        // Exactly one hour keeps the hour part and zeroes the rest.
        let exactly_one_hour = TrackInfo {
            duration_secs: Some(3600),
            ..TrackInfo::default()
        };
        assert_eq!(exactly_one_hour.meta_line(true), "⏱ 1:00:00");
        // A long-running album (5 h 1 m 1 s) still formats correctly.
        let five_hours = TrackInfo {
            duration_secs: Some(18061),
            ..TrackInfo::default()
        };
        assert_eq!(five_hours.meta_line(true), "⏱ 5:01:01");
        // Sub-hour durations keep the compact m:ss form.
        let sub_hour = TrackInfo {
            duration_secs: Some(225),
            ..TrackInfo::default()
        };
        assert_eq!(sub_hour.meta_line(true), "⏱ 3:45");
    }

    #[test]
    fn format_duration_secs_switches_to_hours_at_3600() {
        // The h:mm:ss cutover must sit exactly at one hour: 3599 stays
        // m:ss (59:59), 3600 flips to 1:00:00 — matching the pill's meta
        // line, which shares this formatter.
        assert_eq!(super::format_duration_secs(0), "0:00");
        assert_eq!(super::format_duration_secs(3599), "59:59");
        assert_eq!(super::format_duration_secs(3600), "1:00:00");
        assert_eq!(super::format_duration_secs(18061), "5:01:01");
    }

    #[test]
    fn meta_line_for_overlay_splits_the_fixed_duration_prefix() {
        let track = TrackInfo {
            album: "Example".into(),
            duration_secs: Some(225),
            subtitle: "".into(),
            album_artist: "".into(),
            genre: Some("Pop".into()),
            track_number: Some(3),
            track_count: Some(12),
            ..TrackInfo::default()
        };
        let line = track.meta_line(true);
        assert!(line.contains('⏱'), "meta line must carry the duration glyph");
        let (prefix, text) = track.meta_line_for_overlay(true);
        assert_eq!(
            prefix.as_deref(),
            Some("3:45 ·"),
            "the duration and separator stay fixed beside the clock icon"
        );
        assert!(!text.contains('⏱'), "the glyph must be removed: {text}");
        assert!(!text.contains("3:45"), "the duration must not scroll: {text}");
        assert!(
            text.contains("Example") && text.contains("3/12") && text.contains("Pop"),
            "the remaining parts are preserved: {text}"
        );
        // Without album/track/genre the prefix keeps no dangling separator.
        let duration_only = TrackInfo {
            duration_secs: Some(12),
            ..TrackInfo::default()
        };
        assert_eq!(
            duration_only.meta_line_for_overlay(true),
            (Some("0:12".to_string()), String::new())
        );
        // Without a duration the whole line is the scrolling part and no icon
        // is drawn.
        let no_duration = TrackInfo {
            album: "Example".into(),
            ..TrackInfo::default()
        };
        let (prefix, text) = no_duration.meta_line_for_overlay(true);
        assert_eq!(prefix, None);
        assert_eq!(text, no_duration.meta_line(true));
    }

    fn track(title: &str, artist: &str) -> TrackInfo {
        TrackInfo {
            title: title.into(),
            artist: artist.into(),
            source_app: "youtube-music".into(),
            ..TrackInfo::default()
        }
    }

    fn art(bytes: &[u8]) -> Option<Arc<[u8]>> {
        Some(Arc::from(bytes))
    }

    #[test]
    fn same_media_compares_identity_fields_and_artwork() {
        // One table for the identity predicate: title/artist/source and the
        // cover bytes must all agree, identical bytes in separate Arcs still
        // compare equal, artwork absence is compatible either way, and
        // duration only decides when both sides know it.
        let base = track("Love Me Not", "Ravyn Lenae");
        let with_art = TrackInfo {
            artwork: art(b"cover-a"),
            ..base.clone()
        };
        let with_art_copy = TrackInfo {
            artwork: art(b"cover-a"),
            ..base.clone()
        };
        let with_other_art = TrackInfo {
            artwork: art(b"cover-b"),
            ..base.clone()
        };
        let shorter = TrackInfo {
            duration_secs: Some(115),
            ..base.clone()
        };
        let longer = TrackInfo {
            duration_secs: Some(218),
            ..base.clone()
        };
        let cases = [
            ("identical metadata", base.clone(), base.clone(), true),
            ("different title", base.clone(), track("Other", "Ravyn Lenae"), false),
            ("different artist", base.clone(), track("Love Me Not", "Other"), false),
            (
                "different source",
                base.clone(),
                TrackInfo {
                    source_app: "spotify".into(),
                    ..base.clone()
                },
                false,
            ),
            ("different cover", with_art.clone(), with_other_art, false),
            ("identical bytes in separate Arcs", with_art, with_art_copy, true),
            ("unknown duration vs known", base.clone(), shorter.clone(), true),
            ("both durations known and different", shorter, longer, false),
        ];
        for (label, a, b, expected) in cases {
            assert_eq!(a.same_media(&b), expected, "{label} (forward)");
            assert_eq!(b.same_media(&a), expected, "{label} (reverse)");
        }
    }

    #[test]
    fn same_media_tolerates_late_or_poll_missing_artwork_without_contradiction() {
        // SMTC fills the thumbnail a moment after the title, and metadata-only
        // safety polls do not read artwork at all. Either direction remains an
        // in-place refresh when all known identity metadata agrees.
        let no_art = TrackInfo {
            duration_secs: Some(218),
            album: "Hypnos".into(),
            ..track("Love Me Not", "Ravyn Lenae")
        };
        let with_art = TrackInfo {
            artwork: art(b"cover"),
            art_generation: 1,
            ..no_art.clone()
        };
        assert!(no_art.same_media(&with_art));
        assert!(with_art.same_media(&no_art));
    }

    #[test]
    fn same_title_transition_with_missing_art_is_new_media_when_identity_conflicts() {
        // Regression: the old one-sided-art rule returned true immediately and
        // swallowed a real transition whenever the new thumbnail had not arrived
        // yet. Strong metadata disagreement must win over artwork absence.
        let old = TrackInfo {
            artwork: art(b"old-cover"),
            duration_secs: Some(180),
            track_number: Some(1),
            track_count: Some(12),
            album: "First release".into(),
            playback_type: PlaybackType::Music,
            art_generation: 4,
            ..track("Same Name", "Same Artist")
        };
        let incoming = TrackInfo {
            artwork: None,
            duration_secs: Some(240),
            track_number: Some(2),
            track_count: Some(12),
            album: "Second release".into(),
            playback_type: PlaybackType::Video,
            ..track("Same Name", "Same Artist")
        };
        assert!(!old.same_media(&incoming));
        assert!(!incoming.same_media(&old));
    }

    #[test]
    fn same_media_checks_each_known_text_discriminator_independently() {
        let base = TrackInfo {
            album: "Album".into(),
            subtitle: "Subtitle".into(),
            album_artist: "Album Artist".into(),
            ..track("Same Name", "Same Artist")
        };

        let cases = [
            (
                "album",
                TrackInfo {
                    album: "Other Album".into(),
                    ..base.clone()
                },
            ),
            (
                "subtitle",
                TrackInfo {
                    subtitle: "Other Subtitle".into(),
                    ..base.clone()
                },
            ),
            (
                "album artist",
                TrackInfo {
                    album_artist: "Other Album Artist".into(),
                    ..base.clone()
                },
            ),
        ];
        for (label, other) in cases {
            assert!(
                !base.same_media(&other),
                "a known {label} contradiction must force new media"
            );
        }

        // Unknown text is compatible in either direction. Keeping both
        // directions explicit prevents either `||` leg in known_text_eq from
        // being weakened without a regression test noticing.
        let missing_album = TrackInfo {
            album: String::new(),
            ..base.clone()
        };
        assert!(missing_album.same_media(&base));
        assert!(base.same_media(&missing_album));
    }

    #[test]
    fn same_media_treats_unknown_optional_discriminators_as_compatible() {
        // Each optional discriminator is compared only when both sides know
        // it: an Unknown playback type or art generation 0 must not force a
        // new-media decision, while two known values that disagree must.
        let base = track("Same Name", "Same Artist");
        let music = TrackInfo {
            playback_type: PlaybackType::Music,
            ..base.clone()
        };
        let unknown_type = TrackInfo {
            playback_type: PlaybackType::Unknown,
            ..music.clone()
        };
        let video = TrackInfo {
            playback_type: PlaybackType::Video,
            ..music.clone()
        };
        let generation_four = TrackInfo {
            art_generation: 4,
            ..base
        };
        let unknown_generation = TrackInfo {
            art_generation: 0,
            ..generation_four.clone()
        };
        let generation_five = TrackInfo {
            art_generation: 5,
            ..generation_four.clone()
        };
        let cases = [
            ("unknown playback type", unknown_type, music.clone(), true),
            ("same playback type", music.clone(), music.clone(), true),
            ("different playback type", music, video, false),
            (
                "unknown art generation",
                unknown_generation,
                generation_four.clone(),
                true,
            ),
            (
                "same art generation",
                generation_four.clone(),
                generation_four.clone(),
                true,
            ),
            ("different art generation", generation_four, generation_five, false),
        ];
        for (label, a, b, expected) in cases {
            assert_eq!(a.same_media(&b), expected, "{label} (forward)");
            assert_eq!(b.same_media(&a), expected, "{label} (reverse)");
        }
    }

    #[test]
    fn into_history_text_drops_all_image_fields_and_keeps_text() {
        // The full-snapshot form (raw cover, decode, palette, app icon plus
        // every text field) is what a history insert receives.
        let full = TrackInfo {
            artwork: art(b"cover"),
            decoded_art: art(&[0u8; 8 * 8 * 4]),
            palette: Some(crate::palette::Palette {
                primary: [0x12, 0x34, 0x56, 0xFF],
                secondary: [0x65, 0x43, 0x21, 0xFF],
            }),
            app_icon: art(&[7u8; 8 * 8 * 4]),
            title: "Love Me Not".into(),
            artist: "Ravyn Lenae".into(),
            album: "Hypnos".into(),
            album_artist: "Atlantic".into(),
            subtitle: "bonus".into(),
            source_app: "spotify".into(),
            duration_secs: Some(140),
            track_number: Some(2),
            track_count: Some(14),
            genre: Some("R&B".into()),
            ..TrackInfo::default()
        };
        let text_only = full.clone().into_history_text();
        assert!(text_only.artwork.is_none(), "raw cover bytes must go");
        assert!(text_only.decoded_art.is_none(), "cover decode must go");
        assert!(text_only.palette.is_none(), "palette must go");
        assert!(text_only.app_icon.is_none(), "app icon must go");
        assert_eq!(text_only.title, "Love Me Not");
        assert_eq!(text_only.artist, "Ravyn Lenae");
        assert_eq!(text_only.album, "Hypnos");
        assert_eq!(text_only.album_artist, "Atlantic");
        assert_eq!(text_only.subtitle, "bonus");
        assert_eq!(text_only.source_app, "spotify");
        assert_eq!(text_only.duration_secs, Some(140));
        assert_eq!(text_only.track_number, Some(2));
        assert_eq!(text_only.track_count, Some(14));
        assert_eq!(text_only.genre.as_deref(), Some("R&B"));
        // The original snapshot is untouched: into_history_text consumes a
        // clone at call sites, so the activity's cover stays available.
        assert!(full.artwork.is_some());
        assert!(full.decoded_art.is_some());
        assert!(full.palette.is_some());
        assert!(full.app_icon.is_some());
    }

    #[test]
    fn artwork_lifetime_releases_only_after_the_final_clone() {
        let counter = Arc::new(AtomicU64::new(12));
        let mut track = TrackInfo {
            artwork: art(b"cover"),
            decoded_art: art(&[0u8; 7]),
            ..TrackInfo::default()
        };
        track.attach_artwork_lifetime(counter.clone(), 12);
        let clone = track.clone();
        drop(track);
        assert_eq!(
            counter.load(Ordering::Relaxed),
            12,
            "a surviving clone keeps the reservation"
        );
        drop(clone);
        assert_eq!(
            counter.load(Ordering::Relaxed),
            0,
            "the final clone releases the reservation"
        );
    }

    #[test]
    fn into_history_text_is_idempotent() {
        // A refresh that updates a stored row re-runs the same conversion;
        // there is nothing left to drop the second time.
        let track = TrackInfo {
            artwork: art(b"cover"),
            ..TrackInfo::default()
        };
        let once = track.into_history_text();
        let twice = once.clone().into_history_text();
        assert_eq!(once.title, twice.title);
        assert!(twice.artwork.is_none());
        assert!(twice.decoded_art.is_none());
        assert!(twice.palette.is_none());
        assert!(twice.app_icon.is_none());
    }

    fn encode_png(image: &image::RgbaImage) -> Vec<u8> {
        use image::ImageEncoder;
        let mut bytes = Vec::new();
        image::codecs::png::PngEncoder::new(&mut bytes)
            .write_image(
                image.as_raw(),
                image.width(),
                image.height(),
                image::ExtendedColorType::Rgba8,
            )
            .expect("encode test PNG");
        bytes
    }

    fn bgra_at(pixels: &[u8], width: usize, x: usize, y: usize) -> [u8; 4] {
        let offset = (y * width + x) * 4;
        pixels[offset..offset + 4].try_into().expect("four BGRA bytes")
    }

    #[test]
    fn decode_artwork_contains_wide_images_without_cropping() {
        use image::Rgba;
        let red = Rgba([255, 0, 0, 255]);
        let green = Rgba([0, 255, 0, 255]);
        let blue = Rgba([0, 0, 255, 255]);
        let yellow = Rgba([255, 255, 0, 255]);
        let mut image = image::RgbaImage::new(4, 2);
        for y in 0..2 {
            for (x, color) in [(0, red), (1, green), (2, blue), (3, yellow)] {
                image.put_pixel(x, y, color);
            }
        }
        let (pixels, w, h) = decode_artwork_pm(&encode_png(&image), 4).expect("decode");
        // Contained at 1:1: all four columns survive, centered with one
        // transparent row above and below. A square crop would have dropped
        // the outer columns; a stretch would have blended them.
        assert_eq!((w, h), (4, 2));
        assert_eq!(bgra_at(&pixels, 4, 0, 0), [0, 0, 0, 0], "top bar is transparent");
        assert_eq!(bgra_at(&pixels, 4, 0, 1), [0, 0, 255, 255]);
        assert_eq!(bgra_at(&pixels, 4, 3, 1), [0, 255, 255, 255]);
        assert_eq!(bgra_at(&pixels, 4, 0, 3), [0, 0, 0, 0], "bottom bar is transparent");
    }

    #[test]
    fn decode_artwork_contains_tall_images_without_cropping() {
        use image::Rgba;
        let red = Rgba([255, 0, 0, 255]);
        let green = Rgba([0, 255, 0, 255]);
        let blue = Rgba([0, 0, 255, 255]);
        let yellow = Rgba([255, 255, 0, 255]);
        let mut image = image::RgbaImage::new(2, 4);
        for x in 0..2 {
            for (y, color) in [(0, red), (1, green), (2, blue), (3, yellow)] {
                image.put_pixel(x, y, color);
            }
        }
        let (pixels, w, h) = decode_artwork_pm(&encode_png(&image), 4).expect("decode");
        assert_eq!((w, h), (2, 4));
        assert_eq!(bgra_at(&pixels, 4, 0, 0), [0, 0, 0, 0], "left bar is transparent");
        assert_eq!(bgra_at(&pixels, 4, 1, 0), [0, 0, 255, 255]);
        assert_eq!(bgra_at(&pixels, 4, 1, 3), [0, 255, 255, 255]);
    }

    #[test]
    fn decode_artwork_leaves_square_images_unchanged() {
        use image::Rgba;
        let mut image = image::RgbaImage::new(2, 2);
        image.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        image.put_pixel(1, 0, Rgba([0, 255, 0, 255]));
        image.put_pixel(0, 1, Rgba([0, 0, 255, 255]));
        image.put_pixel(1, 1, Rgba([255, 255, 0, 255]));
        let (pixels, w, h) = decode_artwork_pm(&encode_png(&image), 2).expect("decode");
        assert_eq!((w, h), (2, 2), "a square cover fills the buffer");
        assert_eq!(bgra_at(&pixels, 2, 0, 0), [0, 0, 255, 255]);
        assert_eq!(bgra_at(&pixels, 2, 1, 0), [0, 255, 0, 255]);
        assert_eq!(bgra_at(&pixels, 2, 0, 1), [255, 0, 0, 255]);
        assert_eq!(bgra_at(&pixels, 2, 1, 1), [0, 255, 255, 255]);
    }

    #[test]
    fn decode_artwork_premultiplies_alpha() {
        use image::Rgba;
        let mut image = image::RgbaImage::new(1, 1);
        image.put_pixel(0, 0, Rgba([200, 100, 50, 128]));
        let (pixels, w, h) = decode_artwork_pm(&encode_png(&image), 1).expect("decode");
        assert_eq!((w, h), (1, 1));
        assert_eq!(pixels, vec![25, 50, 100, 128]);
    }

    #[test]
    fn decode_artwork_accepts_sources_above_the_old_cap_and_rejects_oversize() {
        let png = |width, height, color| encode_png(&image::RgbaImage::from_pixel(width, height, image::Rgba(color)));
        let within = png(2049, 1, [12, 34, 56, 255]);
        let (_, w, h) = decode_artwork_pm(&within, 4).expect("source above 2048 decodes");
        assert_eq!((w, h), (4, 1));
        assert!(
            decode_limited(&png(4096, 1, [0, 0, 0, 255])).is_some(),
            "4096 boundary is accepted"
        );
        assert!(
            decode_limited(&png(4097, 1, [0, 0, 0, 255])).is_none(),
            "width above the cap is rejected"
        );
        assert!(
            decode_limited(&png(1, 4097, [0, 0, 0, 255])).is_none(),
            "height above the cap is rejected"
        );
    }

    #[test]
    fn decode_artwork_upscales_a_single_pixel() {
        use image::Rgba;
        let mut image = image::RgbaImage::new(1, 1);
        image.put_pixel(0, 0, Rgba([10, 20, 30, 255]));
        let (pixels, w, h) = decode_artwork_pm(&encode_png(&image), 2).expect("decode");
        assert_eq!((w, h), (2, 2));
        for y in 0..2 {
            for x in 0..2 {
                assert_eq!(bgra_at(&pixels, 2, x, y), [30, 20, 10, 255]);
            }
        }
    }
}
