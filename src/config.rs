use crate::smtc::normalize_for_match;
use log::{debug, info, warn};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Test-only seams for the config save path, compiled out of production
/// builds. They let the settings-save regression drive the full save path
/// against a temp file instead of live `%APPDATA%` and inject a write failure
/// without real I/O faults. Nothing here is reachable from production code.
#[cfg(test)]
pub(crate) mod test_hooks {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::LazyLock;
    use std::sync::Mutex;
    use std::sync::OnceLock;

    /// When set, `Config::config_path()` resolves here instead of the real
    /// `%APPDATA%` data dir. Set once per test process by the save-failure
    /// regression; no other test resolves the real path.
    pub(crate) static CONFIG_PATH_OVERRIDE: OnceLock<PathBuf> = OnceLock::new();

    /// Armed save failures, keyed by the exact target path, counted per arm.
    /// `set_fail_next_save` increments the path's count; a save to that path
    /// consumes one arm (`take_fail_next_save` decrements, removing the entry
    /// at zero). Tests running in parallel are isolated on both sides: a
    /// concurrent save to another path cannot consume the arm, and another
    /// test arming a different path cannot replace it — the failure is bound
    /// to the path and the number of times it was armed.
    static FAIL_NEXT_CONFIG_WRITE: LazyLock<Mutex<HashMap<PathBuf, usize>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    pub(crate) fn set_fail_next_save(path: &Path) {
        let mut armed = FAIL_NEXT_CONFIG_WRITE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *armed.entry(path.to_path_buf()).or_insert(0) += 1;
    }

    /// Consumes one armed failure for the exact path; a save to any other
    /// path leaves every arm in place.
    pub(crate) fn take_fail_next_save(path: &Path) -> bool {
        let mut armed = FAIL_NEXT_CONFIG_WRITE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(count) = armed.get_mut(path) else {
            return false;
        };
        *count -= 1;
        if *count == 0 {
            armed.remove(path);
        }
        true
    }
}

/// Upper bound on the config file size, in bytes. A file above this bound is
/// treated as unreadable: defaults apply in memory, the file is left
/// untouched, and persistence is disabled — so a hostile or corrupt
/// oversized file can neither be parsed nor be overwritten by a save.
pub const MAX_CONFIG_BYTES: usize = 1024 * 1024;

/// Byte-identical snapshot of `config.toml` as it was loaded (or as it was
/// last written). `save_checked` re-reads the current file and compares it
/// against this snapshot, so an external edit — a hand-edit, or another
/// instance that saved after us — is detected as a conflict instead of being
/// silently overwritten. The bytes are kept as-is: no hash, so no
/// collision risk and no new dependency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigRevision {
    bytes: Arc<[u8]>,
}

impl ConfigRevision {
    /// Captures the exact file bytes. `file_bytes` must already be bounded by
    /// `MAX_CONFIG_BYTES`; an unbounded buffer is never captured here.
    fn captured(file_bytes: impl Into<Arc<[u8]>>) -> Self {
        Self {
            bytes: file_bytes.into(),
        }
    }

    fn matches(&self, file_bytes: &[u8]) -> bool {
        &*self.bytes == file_bytes
    }
}

/// The verdict of a `save_checked` call. `Saved` carries the revision of the
/// bytes just written, so the caller can install it as the new shared
/// revision only after the write actually succeeded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveOutcome {
    Saved(ConfigRevision),
    /// The file changed on disk since it was loaded: nothing was written and
    /// the in-memory change applies for this session only.
    Conflict,
    /// The startup file was invalid, unreadable, or oversized: it is left
    /// untouched and nothing is ever persisted this run.
    PersistenceDisabled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub overlay: OverlayConfig,
    pub behavior: BehaviorConfig,
    pub appearance: AppearanceConfig,
    /// Anything in config.toml this build does not know about (written by a
    /// newer version or hand-edited). Captured and re-emitted on save so a
    /// settings change never silently deletes unknown fields from disk.
    #[serde(flatten)]
    pub unknown: toml::Table,
    /// Whether `save()` may write config.toml. False only when the existing
    /// file was invalid or unreadable and was left untouched: the user's file
    /// must never be overwritten with defaults, so settings apply in memory
    /// for that run and nothing is persisted. Never serialized.
    #[serde(skip)]
    pub persistable: bool,
    /// The byte snapshot the last load or save was based on (absent when
    /// persistence is disabled). `save_checked` compares the live file against
    /// it and refuses to write on a mismatch. Never serialized.
    #[serde(skip)]
    pub revision: Option<ConfigRevision>,
    /// True only for the launch that created `config.toml` (the file did not
    /// exist). The window layer shows the tracking window once on this run so
    /// a first manual launch is discoverable, while `start_in_tray` keeps
    /// every later launch — autostart at logon included — silent. Never
    /// serialized.
    #[serde(skip)]
    pub first_run: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            overlay: OverlayConfig::default(),
            behavior: BehaviorConfig::default(),
            appearance: AppearanceConfig::default(),
            unknown: toml::Table::new(),
            persistable: true,
            revision: None,
            first_run: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlayConfig {
    pub duration_ms: u64,
    /// While true (the default), the effective pill duration is the larger of
    /// the configured `duration_ms` and the system message-duration preference
    /// (`SPI_GETMESSAGEDURATION`), so a user who asked Windows for
    /// longer messages is not snapped back by a shorter WinGlance value.
    /// Setting it false makes `duration_ms` the explicit user override.
    /// Configurable only via config.toml, not the Settings UI.
    pub respect_system_message_duration: bool,
    pub animation_ms: u64,
    pub vertical: VerticalPosition,
    pub horizontal: HorizontalPosition,
    pub margin: i32,
    pub max_width: u32,
    /// Caps the overlay's animation tick rate to this many Hz. The pill animates
    /// at most at this refresh; on higher-refresh monitors the UI thread is
    /// throttled down to it. The cap only limits repaint frequency — motion
    /// stays time-based (see `overlay::sync_anim_timer`). Normalized into the
    /// range [60, 1000]: values at or below 60 keep the default 60 Hz cap, and
    /// values above 1000 are clamped to 1000. Configurable only via config.toml,
    /// not the Settings UI.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tick_hz: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position_x: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position_y: Option<i32>,
    /// Which display the pill is placed on (see `MonitorMode`).
    pub monitor: MonitorMode,
    /// Win32 monitor-interface path captured for an explicit `index-N` pick.
    /// Managed by WinGlance, not required in hand-authored configs. The
    /// companion index proves the identity belongs to the current monitor
    /// value, so a manual `monitor = "index-M"` edit cannot inherit a stale
    /// identity from the old index.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monitor_device_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monitor_device_index: Option<u32>,
    /// Which pill layout is used (see `LayoutMode`).
    pub layout: LayoutMode,
    /// Whether the Compact layout uses its own independent position
    /// (`compact_*` below). While `false`, the Compact layout always follows
    /// the Expanded position (`vertical`/`horizontal`/`margin`/`position_x`/
    /// `position_y`/`monitor`) in both effective behavior and the settings
    /// UI; the independent fields are retained for later restoration but
    /// never consulted. See `compact_effective`.
    pub compact_position_separate: bool,
    /// Independent Compact position, used only while
    /// `compact_position_separate` is `true` and the effective layout is
    /// Compact. When separation is first enabled and these fields are still
    /// at their defaults (never customized), the UI initializes them from
    /// the current Expanded position — Compact never starts from a
    /// hard-coded spot.
    pub compact_vertical: VerticalPosition,
    pub compact_horizontal: HorizontalPosition,
    pub compact_margin: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compact_position_x: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compact_position_y: Option<i32>,
    /// Which display the Compact pill is placed on while it uses its own
    /// position (see `MonitorMode`).
    pub compact_monitor: MonitorMode,
    /// Managed monitor-interface identity for the independent Compact slot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compact_monitor_device_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compact_monitor_device_index: Option<u32>,
    /// Hovering a pill in the *Expanded* layout temporarily caps the
    /// remaining time at 500 ms (see `EARLY_EXIT_MS`); leaving before that
    /// hover cap fires restores the deadline that existed before the hover.
    /// For pills in the Compact layout it makes the second hover dismiss
    /// (see `expand_compact_on_hover`): the first hover expands, later
    /// hovers dismiss. While off, no hover ever dismisses a pill.
    pub dismiss_on_hover: bool,
    /// Hovering a pill in the *Compact* layout expands it in place (see the
    /// hover morph): the countdown resets to the full duration, the expanded
    /// state is held while the cursor stays on it (it is an interaction,
    /// never dismissed mid-read), and leaving collapses it back to compact
    /// and resets the countdown again. With `dismiss_on_hover` enabled, the
    /// first hover of a showing expands and later hovers dismiss (the second
    /// hover dismisses); without it, every hover re-expands and resets.
    /// While off, a Compact pill behaves exactly like an Expanded one.
    pub expand_compact_on_hover: bool,
    /// When `layout = "persistent-compact"`, fade the pill to 25% idle
    /// opacity after `duration_ms` elapses. Off: the pill stays at full
    /// opacity while media is playing or paused (no idle fade), and hides only
    /// when the source has stopped (tombstone). Fullscreen/listed-foreground
    /// hiding (`hide_for_auto_compact_sources`) applies either way. Default: `true`.
    pub fade_persistent_pill: bool,
    /// Exclude the overlay window from supported screen-capture APIs while
    /// keeping it visible on the local desktop. Uses
    /// `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`, which requires
    /// Windows 10 version 2004 or later; support varies by capture method and
    /// this is not DRM or a guarantee against every capture path. The single
    /// overlay HWND renders both the Compact and Expanded layouts, so one
    /// affinity applies to both. Default: `false`.
    pub exclude_from_capture: bool,
    /// When enabled, mouse input over the overlay window passes through to
    /// the window underneath (for example, a fullscreen game). When disabled
    /// (the default), the overlay keeps mouse input over its bounds: a click
    /// there does nothing and does not reach the app behind it. The pill
    /// remains passive either way — it never activates or handles clicks.
    pub click_through: bool,
    /// Optional Windows 11 Composition glass behind the pill. The existing
    /// layered renderer remains responsible for sharp content and the aura;
    /// a companion desktop Backdrop + Gaussian-blur window is created lazily only
    /// while this is true. Unsupported systems and accessibility preferences
    /// fall back to the existing solid fill. Default: false.
    pub glass_effect: bool,
    /// User-tunable Composition Gaussian blur standard deviation, in pixels.
    /// Default: 16. Clamped to 0..=64.
    pub glass_blur_amount: u8,
    /// User-tunable density control for the glass material. This percentage
    /// drives both the Composition tint alpha and the faint GDI body wash, so
    /// the control matches perceived transparency. Default: 10.
    pub glass_opacity_percent: u8,
    /// Unknown keys under `[overlay]`, preserved across saves.
    #[serde(flatten)]
    pub unknown: toml::Table,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VerticalPosition {
    #[default]
    Top,
    Bottom,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HorizontalPosition {
    #[default]
    Center,
    Left,
    Right,
}

/// Which pill layout is in effect. Serialized as a string so a hand-edited
/// `config.toml` stays readable:
///
/// ```toml
/// layout = "expanded"           # the full four-row pill (default)
/// layout = "compact"            # single-line pill: small art, title, app icon,
///                               # playback symbol
/// layout = "auto"               # compact while a configured source app is the
///                               # foreground app or a genuine fullscreen window is
///                               # foreground; expanded otherwise
/// layout = "persistent-compact" # always-visible compact pill while media plays;
///                               # fades to idle opacity after the dismiss timeout;
///                               # optionally hides over fullscreen / listed apps
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LayoutMode {
    #[default]
    Expanded,
    Compact,
    Auto,
    PersistentCompact,
}

/// Which display the overlay pill is placed on. Serialized as a string so a
/// hand-edited `config.toml` stays readable and unambiguous:
///
/// ```toml
/// monitor = "active-window"   # monitor of the foreground window (default)
/// monitor = "primary"         # the display marked primary in Windows
/// monitor = "index-2"         # the third active display (zero-based)
/// ```
///
/// `Index(n)` remains the human-readable fallback. When WinGlance can
/// resolve that index it also records Windows' per-monitor device-interface
/// path in additive managed fields; later runs prefer that identity, so an
/// enumeration reorder does not silently move the pill to another physical
/// monitor. If the remembered monitor is absent, placement falls back to the
/// primary display without rewriting the user's index or identity.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MonitorMode {
    /// Preserves the behavior of configs written before the field existed.
    #[default]
    ActiveWindow,
    Primary,
    Index(u32),
}

impl Serialize for MonitorMode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let text = match self {
            Self::ActiveWindow => "active-window".to_string(),
            Self::Primary => "primary".to_string(),
            Self::Index(index) => format!("index-{index}"),
        };
        serializer.serialize_str(&text)
    }
}

impl<'de> Deserialize<'de> for MonitorMode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        match text.as_str() {
            "active-window" => Ok(Self::ActiveWindow),
            "primary" => Ok(Self::Primary),
            _ => text
                .strip_prefix("index-")
                .and_then(|digits| digits.parse::<u32>().ok())
                .map(Self::Index)
                .ok_or_else(|| serde::de::Error::custom(format!("invalid monitor mode {text:?}"))),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BehaviorConfig {
    pub enable_track_change: bool,
    pub enable_playback_state_change: bool,
    /// Whether the pill shows notifications. Persisted so a toggle survives a
    /// restart; the main window is the owner, the overlay mirrors it.
    pub notifications_enabled: bool,
    /// Explicit opt-in for the Metrolist album-cover fallback: reads
    /// Metrolist's local settings-blobs queue files (read-only) and, when the
    /// current track has no app thumbnail, makes an HTTPS request to one of
    /// three allowlisted image hosts. Off by default because it is the only
    /// outbound network path in WinGlance. Configurable only via config.toml,
    /// not the Settings UI; a hand edit requires a restart.
    pub metrolist_cover_fallback: bool,
    pub debounce_ms: u64,
    /// How long the cursor must rest on a history-table cell before its
    /// tooltip appears, in milliseconds. Default: 300.
    pub history_tooltip_dwell_ms: u64,
    pub start_on_login: bool,
    pub start_in_tray: bool,
    pub close_to_tray: bool,
    /// Source apps (substrings, case-insensitive, matched against the AUMID and
    /// its derived label) whose SMTC sessions are followed. When empty, all
    /// non-cooldown sources are allowed (default). When non-empty, only matching
    /// sources generate pill notifications.
    pub media_sources: Vec<String>,
    /// Source apps (same form, identity and matching rules as `media_sources`)
    /// that force the pill into the Compact layout while `layout = "auto"` and
    /// one of them is the foreground app, or hide the pill while
    /// `layout = "persistent-compact"` and `hide_for_auto_compact_sources` is
    /// enabled.
    pub auto_compact_sources: Vec<String>,
    /// When `layout = "persistent-compact"`, hide the pill while a fullscreen
    /// window or a listed `auto_compact_sources` app is the foreground window,
    /// and resume the held content when the foreground clears. Default: `true`.
    pub hide_for_auto_compact_sources: bool,
    /// Preferred source for the persistent pill (same form, identity and
    /// matching rules as `media_sources`, but a single app). While
    /// `layout = "persistent-compact"`, the pill keeps showing every source's
    /// events — nothing is filtered — but when a pill would dismiss (the idle
    /// fade) it returns to this source's last track instead, provided the
    /// source is still playing (the "swap only to sources still playing"
    /// discipline, `best_successor`). Empty/None: the persistent pill behaves
    /// as before and no return happens. Implemented UI-side only: the SMTC
    /// worker keeps emitting every source, and the overlay decides what the
    /// persistent pill displays.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pinned_source: Option<String>,
    /// Unknown keys under `[behavior]`, preserved across saves.
    #[serde(flatten)]
    pub unknown: toml::Table,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    pub background_color: [u8; 4],
    pub text_color: [u8; 4],
    pub accent_color: [u8; 4],
    pub corner_radius: f32,
    /// Corner rounding of the Compact layout, in logical pixels. Independent
    /// of `corner_radius` (which keeps controlling the Expanded layout), so
    /// the two layouts can be rounded differently — the shipped default makes
    /// Compact a moderately rounded media card rather than a capsule.
    pub compact_corner_radius: f32,
    pub padding: f32,
    pub art_size: u32,
    pub font_size_title: f32,
    pub font_size_artist: f32,
    /// Unknown keys under `[appearance]`, preserved across saves.
    #[serde(flatten)]
    pub unknown: toml::Table,
}

impl Default for OverlayConfig {
    fn default() -> Self {
        Self {
            duration_ms: 5000,
            respect_system_message_duration: true,
            animation_ms: 500,
            vertical: VerticalPosition::Top,
            horizontal: HorizontalPosition::Center,
            margin: 8,
            max_width: 340,
            max_tick_hz: Some(60),
            position_x: None,
            position_y: None,
            monitor: MonitorMode::default(),
            monitor_device_id: None,
            monitor_device_index: None,
            layout: LayoutMode::default(),
            compact_position_separate: false,
            compact_vertical: VerticalPosition::Top,
            compact_horizontal: HorizontalPosition::Center,
            compact_margin: 8,
            compact_position_x: None,
            compact_position_y: None,
            compact_monitor: MonitorMode::default(),
            compact_monitor_device_id: None,
            compact_monitor_device_index: None,
            dismiss_on_hover: true,
            expand_compact_on_hover: true,
            fade_persistent_pill: true,
            exclude_from_capture: false,
            click_through: false,
            glass_effect: false,
            glass_blur_amount: 16,
            glass_opacity_percent: 10,
            unknown: toml::Table::new(),
        }
    }
}

/// The resolved position the Compact layout actually uses: the independent
/// `compact_*` fields while separation is enabled, otherwise the current
/// Expanded position. Single source of truth shared by the overlay placement
/// and every settings/tray preview, so the UI can never show a position the
/// pill would not use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompactPosition {
    pub vertical: VerticalPosition,
    pub horizontal: HorizontalPosition,
    pub margin: i32,
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub monitor: MonitorMode,
}

impl OverlayConfig {
    /// Whether the independent Compact position fields are still at their
    /// defaults — i.e. never customized. The settings UI uses this to decide
    /// whether a first enable of `compact_position_separate` may initialize
    /// them from the current Expanded position (Compact never starts from a
    /// hard-coded spot); once any field deviates — including edits made from
    /// the compact position row or tray submenu while the follow toggle is
    /// still ON — re-enabling separation restores the previously customized
    /// values instead.
    pub fn compact_is_default(&self) -> bool {
        // Derived from the struct's own defaults rather than hardcoded
        // literals, so a future default change cannot silently break the
        // copy-on-first-enable decision that leans on this.
        let defaults = Self::default();
        self.compact_vertical == defaults.compact_vertical
            && self.compact_horizontal == defaults.compact_horizontal
            && self.compact_margin == defaults.compact_margin
            && self.compact_position_x == defaults.compact_position_x
            && self.compact_position_y == defaults.compact_position_y
            && self.compact_monitor == defaults.compact_monitor
    }

    /// The position the Compact layout resolves to, per the separation rule:
    /// independent fields when `compact_position_separate` is set, otherwise
    /// the live Expanded position.
    /// Converts the user-facing glass opacity percentage into the byte alpha
    /// consumed by both the Composition tint and the foreground body wash.
    pub(crate) fn glass_opacity_alpha(&self) -> u8 {
        ((self.glass_opacity_percent as u16 * 255 + 50) / 100) as u8
    }

    pub fn compact_effective(&self) -> CompactPosition {
        if self.compact_position_separate {
            CompactPosition {
                vertical: self.compact_vertical,
                horizontal: self.compact_horizontal,
                margin: self.compact_margin,
                x: self.compact_position_x,
                y: self.compact_position_y,
                monitor: self.compact_monitor,
            }
        } else {
            CompactPosition {
                vertical: self.vertical,
                horizontal: self.horizontal,
                margin: self.margin,
                x: self.position_x,
                y: self.position_y,
                monitor: self.monitor,
            }
        }
    }
}

impl Default for BehaviorConfig {
    fn default() -> Self {
        Self {
            enable_track_change: true,
            enable_playback_state_change: true,
            notifications_enabled: true,
            metrolist_cover_fallback: false,
            debounce_ms: 200,
            history_tooltip_dwell_ms: 300,
            start_on_login: false,
            start_in_tray: true,
            close_to_tray: true,
            media_sources: Vec::new(),
            auto_compact_sources: Vec::new(),
            hide_for_auto_compact_sources: true,
            pinned_source: None,
            unknown: toml::Table::new(),
        }
    }
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            // Near-opaque fill (235 = ~92%): text, album art and symbols
            // composite fully opaque over it, so only the body lets a hint of
            // the backdrop through. Keep the alpha at ~224 (88%) or above —
            // below that the accent-colored meta text drops under WCAG AA
            // 4.5:1 over bright backdrops.
            background_color: [0x12, 0x14, 0x1C, 0xEB],
            text_color: [0xFF, 0xFF, 0xFF, 0xFF],
            // Single hardcoded pink accent, used across the pill, the sidebar
            // highlights and the window title bar. Deliberately not derived
            // from the Windows theme: arbitrary accent colors clash with the
            // pill's white text.
            accent_color: [240, 110, 155, 255],
            corner_radius: 26.0,
            // Moderately rounded so the slim Compact pill reads as a small
            // media card, not a capsule (a 26 px radius would nearly round
            // it end to end at the Compact height).
            compact_corner_radius: 12.0,
            padding: 15.0,
            art_size: 48,
            font_size_title: 16.0,
            font_size_artist: 13.0,
            unknown: toml::Table::new(),
        }
    }
}

impl AppearanceConfig {
    /// The corner radius (logical px) for the effective pill layout: the
    /// Compact layout's own radius when the pill is Compact, the Expanded
    /// radius otherwise. The caller passes the already-resolved effective
    /// layout — Auto has been decided into Expanded/Compact before any
    /// rendering — so the selected radius always matches what is drawn.
    pub fn effective_corner_radius(&self, compact: bool) -> f32 {
        if compact {
            self.compact_corner_radius
        } else {
            self.corner_radius
        }
    }
}

/// Reads the config file, retrying a bounded number of times so a transient
/// read failure (a momentary AV/indexer lock) does not count as a corrupt
/// config. Returns the last error when every attempt fails.
fn read_config_with_retry_verified(config_path: &Path) -> std::io::Result<(String, crate::winutil::FileIdentity)> {
    let mut error = None;
    for attempt in 0..Config::READ_RETRIES {
        match crate::winutil::read_verified_file_bounded(config_path, MAX_CONFIG_BYTES) {
            Ok((bytes, identity)) => {
                let content = String::from_utf8(bytes)
                    .map_err(|error| std::io::Error::other(format!("config is not valid UTF-8: {error}")))?;
                return Ok((content, identity));
            }
            Err(err) => {
                error = Some(err);
                if attempt + 1 < Config::READ_RETRIES {
                    std::thread::sleep(Config::READ_RETRY_DELAY);
                }
            }
        }
    }
    Err(error.unwrap_or_else(|| std::io::Error::other("read retries exhausted")))
}

/// Clamps a finite float into `min..=max`. A non-finite value — `NaN`, `+inf`
/// or `-inf`, which TOML accepts as float spellings and which `f32::clamp`
/// would pass straight through (NaN compares false against every bound) —
/// falls back to the documented `default` instead.
fn finite_clamp(value: f32, default: f32, min: f32, max: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        default
    }
}

impl Config {
    /// How often an unreadable config is re-read before it is treated as
    /// unreadable. A transient file lock (AV scan, indexer) usually clears
    /// within a few attempts; only a read that fails every retry counts.
    const READ_RETRIES: u32 = 3;
    /// Delay between read retries.
    const READ_RETRY_DELAY: Duration = Duration::from_millis(50);

    pub fn load() -> anyhow::Result<Self> {
        #[cfg(test)]
        if test_hooks::CONFIG_PATH_OVERRIDE.get().is_some() {
            return Self::load_from_path(&Self::config_path()?);
        }
        let data_dir = Self::ensure_data_dir()?;
        Self::load_from_path(&data_dir.join("config.toml"))
    }

    /// Rejects a config path whose declared length exceeds `MAX_CONFIG_BYTES`
    /// without buffering the file, so the bound also limits load-time memory
    /// (the post-read length check stays as the authoritative gate against a
    /// file that grows between the metadata query and the read). A missing
    /// file or an undetectable length falls through to the read, which
    /// reports its own error.
    fn exceeds_size_bound(config_path: &Path) -> bool {
        std::fs::metadata(config_path)
            .map(|meta| meta.len() > MAX_CONFIG_BYTES as u64)
            .unwrap_or(false)
    }

    /// Loads the config from `config_path`. When the file does not exist, a
    /// fresh default is written there. When it exists but cannot be read
    /// (after retries), parsed, or fits within `MAX_CONFIG_BYTES`, the file
    /// is left completely untouched and defaults apply in memory for this run
    /// with persistence disabled — an existing user config must never be
    /// moved, overwritten, or replaced with defaults, not even under a backup
    /// name.
    fn load_from_path(config_path: &Path) -> anyhow::Result<Self> {
        if !config_path.exists() {
            let mut config = Config::default();
            config.normalize();
            let bytes = config.serialized()?;
            match crate::winutil::atomic_create_new_file(config_path, &bytes) {
                Ok(()) => {
                    config.revision = Some(ConfigRevision::captured(bytes));
                    // The creating launch is the first run: the window layer shows
                    // the tracking window once (see `first_run`).
                    config.first_run = true;
                    info!("no config at {config_path:?}; wrote defaults (first run)");
                    return Ok(config);
                }
                Err(error) if error.raw_os_error() == Some(183) || error.raw_os_error() == Some(80) => {
                    // Lost the first-run race — another process created the file
                    // between `exists()` and the atomic create. Fall through to
                    // normal load path and treat it as an existing file (not
                    // first_run, revision captured from existing bytes).
                    info!("first-run create raced; loading existing config at {config_path:?}");
                }
                Err(error) => return Err(error.into()),
            }
        }
        if Self::exceeds_size_bound(config_path) {
            return Ok(Self::defaults_in_memory(&format!(
                "exceeds the {MAX_CONFIG_BYTES} byte size bound"
            )));
        }
        let content = match read_config_with_retry_verified(config_path) {
            Ok((content, _identity)) => content,
            Err(error) => {
                return Ok(Self::defaults_in_memory(&format!(
                    "could not be read after {} attempts ({error})",
                    Self::READ_RETRIES
                )));
            }
        };
        if content.len() > MAX_CONFIG_BYTES {
            return Ok(Self::defaults_in_memory(&format!(
                "exceeds the {MAX_CONFIG_BYTES} byte size bound"
            )));
        }
        // Staged parse: top-level syntax errors still fall back to
        // `defaults_in_memory` (invalid TOML), but a single bad enum/value
        // inside one section only resets that section — sibling sections and
        // top-level unknowns survive with a `warn!` per failed section.
        #[derive(Deserialize)]
        struct RawConfig {
            overlay: Option<toml::Table>,
            behavior: Option<toml::Table>,
            appearance: Option<toml::Table>,
            #[serde(flatten)]
            unknown: toml::Table,
        }
        match toml::from_str::<RawConfig>(&content) {
            Err(error) => Ok(Self::defaults_in_memory(&format!("is not valid TOML ({error})"))),
            Ok(raw) => {
                let mut config = Config {
                    unknown: raw.unknown,
                    ..Default::default()
                };
                // A typed-section failure means this build cannot faithfully
                // round-trip that section: its raw table can contain unknown
                // future keys alongside the invalid known value. Keep valid
                // sibling sections in memory, but fail closed for persistence
                // so a later Settings save cannot serialize defaults over the
                // unrepresentable section and silently discard those keys.
                let mut section_invalid = false;
                if let Some(tbl) = raw.overlay {
                    match tbl.try_into::<OverlayConfig>() {
                        Ok(o) => config.overlay = o,
                        Err(e) => {
                            section_invalid = true;
                            warn!("config [overlay] invalid ({}); using defaults for [overlay]", e);
                        }
                    }
                }
                if let Some(tbl) = raw.behavior {
                    match tbl.try_into::<BehaviorConfig>() {
                        Ok(b) => config.behavior = b,
                        Err(e) => {
                            section_invalid = true;
                            warn!("config [behavior] invalid ({}); using defaults for [behavior]", e);
                        }
                    }
                }
                if let Some(tbl) = raw.appearance {
                    match tbl.try_into::<AppearanceConfig>() {
                        Ok(a) => config.appearance = a,
                        Err(e) => {
                            section_invalid = true;
                            warn!("config [appearance] invalid ({}); using defaults for [appearance]", e);
                        }
                    }
                }
                if section_invalid {
                    // The original bytes are intentionally kept as the only
                    // authoritative representation for this run. No revision
                    // means every save returns PersistenceDisabled without
                    // touching the existing file.
                    config.persistable = false;
                    config.revision = None;
                    warn!(
                        "config.toml contains an invalid section; valid sibling sections apply for this run, but persistence is disabled so the original file stays byte-identical"
                    );
                } else {
                    // The revision snapshots the exact bytes this load was based
                    // on, so `save_checked` can prove the file was not edited
                    // between now and the next save.
                    config.revision = Some(ConfigRevision::captured(content.into_bytes()));
                }
                // Report anything normalize() clamped.
                let before = config.clone();
                config.normalize();
                for change in Self::normalized_changes(&before, &config) {
                    warn!("{change}");
                }
                debug!("config loaded from {config_path:?}");
                Ok(config)
            }
        }
    }

    /// Defaults that apply in memory only: the existing config file is left
    /// untouched and `persistable` is cleared so `save()` can never write
    /// over it.
    fn defaults_in_memory(reason: &str) -> Self {
        warn!("config.toml {reason}; leaving it untouched and applying defaults for this run only");
        let mut config = Config::default();
        config.normalize();
        config.persistable = false;
        config
    }

    /// Persists the config only when the on-disk file still matches the
    /// revision this load/save cycle captured. A mismatch — anyone
    /// edited the file after we read it — is a `Conflict`: nothing is written
    /// and the in-memory change applies for this run only. `PersistenceDisabled`
    /// mirrors the legacy `persistable` guard: the startup file was invalid,
    /// unreadable, or oversized and is left untouched. On `Saved`, the shared
    /// revision is updated with the bytes just written.
    pub fn save_checked(&mut self) -> anyhow::Result<SaveOutcome> {
        let config_path = Self::config_path()?;
        self.save_checked_to(&config_path)
    }

    /// `save_checked` against an explicit path (shared by the tests, which run
    /// against temp dirs instead of real `%APPDATA%`).
    pub fn save_checked_to(&mut self, config_path: &Path) -> anyhow::Result<SaveOutcome> {
        let Some(revision) = self.revision.clone() else {
            warn!(
                "config.toml is not persistable this run (it was invalid or unreadable and was left untouched); settings apply until the app exits"
            );
            return Ok(SaveOutcome::PersistenceDisabled);
        };
        // Hold the parent pinned across verify→write so a reparse-point swap
        // of the parent between the revision check and the rename cannot
        // redirect the write. The guard is kept alive until after
        // `write_temp_and_rename` returns.
        let _save_guard = match config_path.parent() {
            Some(parent) if parent.exists() => match crate::winutil::open_pinned_parent(parent) {
                Ok(g) => Some(g),
                Err(error) => {
                    warn!(
                        "config.toml parent is not a verified directory ({error}); keeping the change in memory and NOT saving"
                    );
                    return Ok(SaveOutcome::Conflict);
                }
            },
            _ => None,
        };
        // Re-read the current file (bounded, retried like load). A re-read
        // failure means the file could not be verified — treat it as a
        // conflict rather than write blind. A file that has grown past the
        // size bound is also a conflict (it changed), detected here without
        // buffering it.
        if Self::exceeds_size_bound(config_path) {
            warn!(
                "config.toml has grown beyond the {MAX_CONFIG_BYTES} byte size bound; keeping the change in memory and NOT saving"
            );
            return Ok(SaveOutcome::Conflict);
        }
        let (current, current_identity) = match read_config_with_retry_verified(config_path) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                warn!(
                    "could not verify config.toml before writing ({error}); keeping the change in memory and NOT saving"
                );
                return Ok(SaveOutcome::Conflict);
            }
        };
        if current.len() > MAX_CONFIG_BYTES || !revision.matches(current.as_bytes()) {
            warn!(
                "config.toml changed on disk since it was loaded (or the file has grown); keeping the change in memory and NOT saving"
            );
            return Ok(SaveOutcome::Conflict);
        }
        let bytes = self.serialized()?;
        match Self::write_temp_and_rename_checked(config_path, &bytes, current.as_bytes(), current_identity)? {
            crate::winutil::AtomicReplaceOutcome::Replaced => {}
            crate::winutil::AtomicReplaceOutcome::Conflict => {
                warn!(
                    "config.toml changed identity or bytes while the save was prepared; keeping the change in memory and NOT saving"
                );
                return Ok(SaveOutcome::Conflict);
            }
        }
        let saved = ConfigRevision::captured(bytes);
        self.revision = Some(saved.clone());
        Ok(SaveOutcome::Saved(saved))
    }

    /// The deterministic serialized form `save` writes; kept separate so the
    /// freshly written bytes can also seed the next revision.
    fn serialized(&self) -> anyhow::Result<Vec<u8>> {
        Ok(toml::to_string_pretty(self)?.into_bytes())
    }

    /// Writes `config.toml` through `winutil::atomic_replace_file`: the
    /// parent is pinned and identity-verified (no reparse point, final handle
    /// path equals the expected data root), the temp is a randomized
    /// CREATE_NEW name that cannot be pre-armed as a link, the commit is a
    /// rename relative to the held parent handle, and the parent directory
    /// flush makes the exchange durable. Any pre-commit failure deletes the
    /// temp and leaves the existing file byte-identical.
    #[cfg(test)]
    fn write_temp_and_rename(config_path: &Path, content: &[u8]) -> anyhow::Result<()> {
        #[cfg(test)]
        {
            if test_hooks::take_fail_next_save(config_path) {
                return Err(anyhow::anyhow!(
                    "injected save failure (simulated disk-full/permission error)"
                ));
            }
        }
        crate::winutil::atomic_replace_file(config_path, content)?;
        Ok(())
    }

    fn write_temp_and_rename_checked(
        config_path: &Path,
        content: &[u8],
        expected_current: &[u8],
        expected_identity: crate::winutil::FileIdentity,
    ) -> anyhow::Result<crate::winutil::AtomicReplaceOutcome> {
        #[cfg(test)]
        {
            if test_hooks::take_fail_next_save(config_path) {
                return Err(anyhow::anyhow!(
                    "injected save failure (simulated disk-full/permission error)"
                ));
            }
        }
        Ok(crate::winutil::atomic_replace_file_checked(
            config_path,
            content,
            expected_current,
            expected_identity,
        )?)
    }

    /// The on-disk location of `config.toml`, resolved the same way `save()`
    /// writes it. Exposed so the Settings "Open config" button can hand the
    /// exact file to the shell without guessing the data dir itself.
    pub fn config_path() -> anyhow::Result<PathBuf> {
        #[cfg(test)]
        {
            if let Some(override_path) = test_hooks::CONFIG_PATH_OVERRIDE.get() {
                return Ok(override_path.clone());
            }
        }
        Ok(Self::data_dir()?.join("config.toml"))
    }

    fn resolved_app_data_root() -> anyhow::Result<PathBuf> {
        let base = dirs::data_dir().ok_or_else(|| anyhow::anyhow!("Could not find the Windows app-data directory"))?;
        std::fs::canonicalize(&base).map_err(|error| {
            anyhow::anyhow!(
                "Could not resolve the Windows app-data directory {}: {error}",
                base.display()
            )
        })
    }

    pub fn data_dir() -> anyhow::Result<PathBuf> {
        let base = Self::resolved_app_data_root()?;
        Ok(base.join("WinGlance").join("WinGlance").join("data"))
    }

    /// Creates (or verifies) only WinGlance-owned descendants beneath the
    /// OS-resolved AppData root. The root itself is trusted after Windows'
    /// redirection has been resolved; every child we own is then pinned and
    /// rejected if it is a reparse point before traversal continues.
    pub(crate) fn ensure_data_dir() -> anyhow::Result<PathBuf> {
        let base = Self::resolved_app_data_root()?;
        Ok(crate::winutil::ensure_owned_subdirectories(
            &base,
            &["WinGlance", "WinGlance", "data"],
        )?)
    }

    pub(crate) fn ensure_logs_dir() -> anyhow::Result<PathBuf> {
        let data = Self::ensure_data_dir()?;
        Ok(crate::winutil::ensure_owned_subdirectories(&data, &["logs"])?)
    }

    pub fn logs_dir(&self) -> PathBuf {
        // Fall back next to the executable when %APPDATA% cannot be
        // resolved: the process CWD can be anywhere, and a stray
        // `data\logs` there is easy to miss. The exe's own directory is at
        // least discoverable.
        let base = Self::data_dir().ok().or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(|p| p.to_path_buf()))
        });
        base.unwrap_or_else(|| PathBuf::from("data")).join("logs")
    }

    /// The pill-duration clamp range, in milliseconds. The single source of
    /// truth for both `normalize()` and the custom-duration dialog's input
    /// range, so the two can never drift apart.
    pub(crate) const DURATION_MIN_MS: u64 = 500;
    pub(crate) const DURATION_MAX_MS: u64 = 60_000;

    fn normalize(&mut self) {
        self.overlay.duration_ms = self
            .overlay
            .duration_ms
            .clamp(Self::DURATION_MIN_MS, Self::DURATION_MAX_MS);
        self.overlay.animation_ms = self.overlay.animation_ms.clamp(100, 1000);
        self.overlay.max_width = self.overlay.max_width.clamp(180, 800);
        self.overlay.max_tick_hz = self.overlay.max_tick_hz.map(|hz| hz.clamp(60, 1000));
        self.overlay.margin = self.overlay.margin.clamp(0, 500);
        self.overlay.compact_margin = self.overlay.compact_margin.clamp(0, 500);
        self.overlay.glass_blur_amount = self.overlay.glass_blur_amount.min(64);
        self.overlay.glass_opacity_percent = self.overlay.glass_opacity_percent.min(100);
        self.behavior.debounce_ms = self.behavior.debounce_ms.clamp(150, 250);
        self.behavior.history_tooltip_dwell_ms = self.behavior.history_tooltip_dwell_ms.clamp(0, 2_000);
        // `pinned_source` is a single source pattern: trim it (a hand-edited
        // value with stray whitespace must match the same way the picker's
        // patterns do) and treat an empty string as "no pin" — the same
        // normalization the settings UI applies when it clears the pin.
        if let Some(pinned) = &self.behavior.pinned_source {
            let trimmed = pinned.trim().to_string();
            self.behavior.pinned_source = (!trimmed.is_empty()).then_some(trimmed);
        }
        // A pattern that normalizes to nothing is inert under the matchers'
        // empty guard; warn so a hand-edited entry is visibly doing nothing
        // instead of silently meaning "allow every app".
        for pattern in self
            .behavior
            .media_sources
            .iter()
            .chain(self.behavior.auto_compact_sources.iter())
        {
            if normalize_for_match(pattern).is_empty() {
                warn!("config behavior pattern {pattern:?} normalizes to nothing and will never match");
            }
        }
        // f32 appearance fields go through `finite_clamp`: a non-finite value
        // declared in config.toml (TOML accepts nan/inf spellings) must fall
        // back to the documented default instead of passing through f32::clamp
        // untouched. Defaults come from the struct's own Default
        // impl, so a future default change stays authoritative here too.
        let appearance_defaults = AppearanceConfig::default();
        self.appearance.corner_radius = finite_clamp(
            self.appearance.corner_radius,
            appearance_defaults.corner_radius,
            4.0,
            48.0,
        );
        self.appearance.compact_corner_radius = finite_clamp(
            self.appearance.compact_corner_radius,
            appearance_defaults.compact_corner_radius,
            4.0,
            48.0,
        );
        self.appearance.padding = finite_clamp(self.appearance.padding, appearance_defaults.padding, 4.0, 32.0);
        self.appearance.art_size = self.appearance.art_size.clamp(24, 96);
        self.appearance.font_size_title = finite_clamp(
            self.appearance.font_size_title,
            appearance_defaults.font_size_title,
            8.0,
            32.0,
        );
        self.appearance.font_size_artist = finite_clamp(
            self.appearance.font_size_artist,
            appearance_defaults.font_size_artist,
            8.0,
            28.0,
        );
    }

    /// Logs every setting in effect for this run, one line per section in the
    /// same on-disk form a hand-edited `config.toml` uses, plus a warning for
    /// each unknown key the file contained (top level or nested under a
    /// section). Unknown keys are preserved across saves (see `unknown`) and
    /// must never pass silently. Called once at startup, right after load.
    pub fn log_settings(&self) {
        info!("config in effect for this run (persistable={})", self.persistable);
        info!("config [overlay] {}", toml_line(&self.overlay));
        info!("config [behavior] {}", toml_line(&self.behavior));
        info!("config [appearance] {}", toml_line(&self.appearance));
        warn_unknown_keys("(top level)", &self.unknown);
        warn_unknown_keys("[overlay]", &self.overlay.unknown);
        warn_unknown_keys("[behavior]", &self.behavior.unknown);
        warn_unknown_keys("[appearance]", &self.appearance.unknown);
    }

    /// Strings describing every numeric setting that `normalize()` moved off
    /// the value the user wrote, one per clamped field. Pure (no logging), so
    /// callers control the emission and tests can assert the report.
    fn normalized_changes(before: &Self, after: &Self) -> Vec<String> {
        fn diff<T: PartialEq + std::fmt::Debug>(key: &str, before: T, after: T) -> Option<String> {
            (before != after)
                .then(|| format!("config {key} was outside its allowed range; normalized {before:?} -> {after:?}"))
        }
        [
            diff(
                "overlay.duration_ms",
                before.overlay.duration_ms,
                after.overlay.duration_ms,
            ),
            diff(
                "overlay.animation_ms",
                before.overlay.animation_ms,
                after.overlay.animation_ms,
            ),
            diff("overlay.max_width", before.overlay.max_width, after.overlay.max_width),
            diff(
                "overlay.max_tick_hz",
                before.overlay.max_tick_hz,
                after.overlay.max_tick_hz,
            ),
            diff("overlay.margin", before.overlay.margin, after.overlay.margin),
            diff(
                "overlay.compact_margin",
                before.overlay.compact_margin,
                after.overlay.compact_margin,
            ),
            diff(
                "overlay.glass_blur_amount",
                before.overlay.glass_blur_amount,
                after.overlay.glass_blur_amount,
            ),
            diff(
                "overlay.glass_opacity_percent",
                before.overlay.glass_opacity_percent,
                after.overlay.glass_opacity_percent,
            ),
            diff(
                "behavior.debounce_ms",
                before.behavior.debounce_ms,
                after.behavior.debounce_ms,
            ),
            diff(
                "behavior.history_tooltip_dwell_ms",
                before.behavior.history_tooltip_dwell_ms,
                after.behavior.history_tooltip_dwell_ms,
            ),
            diff(
                "appearance.corner_radius",
                before.appearance.corner_radius,
                after.appearance.corner_radius,
            ),
            diff(
                "appearance.compact_corner_radius",
                before.appearance.compact_corner_radius,
                after.appearance.compact_corner_radius,
            ),
            diff(
                "appearance.padding",
                before.appearance.padding,
                after.appearance.padding,
            ),
            diff(
                "appearance.art_size",
                before.appearance.art_size,
                after.appearance.art_size,
            ),
            diff(
                "appearance.font_size_title",
                before.appearance.font_size_title,
                after.appearance.font_size_title,
            ),
            diff(
                "appearance.font_size_artist",
                before.appearance.font_size_artist,
                after.appearance.font_size_artist,
            ),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

/// One-line rendering of a config section in its on-disk form, for the
/// startup dump. Sections serialize through their own serde impls, so the
/// dump shows exactly the keys and spellings a user's config.toml uses.
fn toml_line<T: Serialize>(value: &T) -> String {
    toml::to_string(value)
        .map(|text| text.replace('\n', " ").trim_end().to_string())
        .unwrap_or_else(|_| "<unserializable>".to_string())
}

/// Warns once per unknown key a config file section contained. The keys were
/// captured into the section's `unknown` table and are preserved on save, but
/// they must not pass silently at startup.
fn warn_unknown_keys(section: &str, unknown: &toml::Table) {
    for key in unknown.keys() {
        warn!("config {section} holds unknown field {key:?}; it is ignored and preserved on save");
    }
}

/// The effective pill display duration: the configured value, or —
/// while `respect_system_message_duration` is on — the larger of the
/// configured and the system message-duration values. `false` is the explicit
/// user override. The overlay clamps the result to its accepted range on
/// receipt.
pub(crate) fn effective_display_duration(config_ms: u64, system_message_ms: u32, respect_system: bool) -> u64 {
    if respect_system {
        config_ms.max(system_message_ms as u64)
    } else {
        config_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn invalid_display_values_are_bounded() {
        let mut config = Config::default();
        config.overlay.max_width = u32::MAX;
        config.appearance.art_size = 0;
        config.behavior.debounce_ms = 1;
        config.behavior.history_tooltip_dwell_ms = 5_000;
        config.normalize();
        assert_eq!(config.overlay.max_width, 800);
        assert_eq!(config.appearance.art_size, 24);
        assert_eq!(config.behavior.debounce_ms, 150);
        assert_eq!(config.behavior.history_tooltip_dwell_ms, 2_000);
    }

    #[test]
    fn normalized_changes_reports_only_clamped_values() {
        let mut raw = Config::default();
        raw.overlay.max_width = 1000; // clamps to 800
        raw.behavior.debounce_ms = 1; // clamps to 150
        raw.behavior.history_tooltip_dwell_ms = 5_000; // clamps to 2_000
        raw.appearance.art_size = 0; // clamps to 24
        raw.overlay.duration_ms = 12_000; // in range: must not be reported
        let after = {
            let mut config = raw.clone();
            config.normalize();
            config
        };
        let changes = Config::normalized_changes(&raw, &after);
        assert_eq!(changes.len(), 4, "{changes:#?}");
        assert!(
            changes
                .iter()
                .any(|c| c.contains("overlay.max_width") && c.contains("1000") && c.contains("800")),
            "{changes:#?}"
        );
        assert!(
            changes
                .iter()
                .any(|c| c.contains("behavior.debounce_ms") && c.contains("150")),
            "{changes:#?}"
        );
        assert!(
            changes.iter().any(|c| {
                c.contains("behavior.history_tooltip_dwell_ms") && c.contains("5000") && c.contains("2000")
            }),
            "{changes:#?}"
        );
        assert!(
            changes
                .iter()
                .any(|c| c.contains("appearance.art_size") && c.contains("24")),
            "{changes:#?}"
        );
        assert!(
            !changes.iter().any(|c| c.contains("duration_ms")),
            "an in-range value must not be reported: {changes:#?}"
        );
    }

    #[test]
    fn max_tick_hz_defaults_to_60_and_normalizes_to_bounds() {
        // Default is the 60 Hz cap requested; it is always present.
        let config = Config::default();
        assert_eq!(config.overlay.max_tick_hz, Some(60));

        // Below the floor clamps up to 60 (including 0, which must not disable
        // the cap). Above the ceiling clamps down to 1000.
        let mut low = Config::default();
        low.overlay.max_tick_hz = Some(0);
        low.normalize();
        assert_eq!(low.overlay.max_tick_hz, Some(60));

        let mut high = Config::default();
        high.overlay.max_tick_hz = Some(5000);
        high.normalize();
        assert_eq!(high.overlay.max_tick_hz, Some(1000));

        // A value inside the band is preserved.
        let mut mid = Config::default();
        mid.overlay.max_tick_hz = Some(144);
        mid.normalize();
        assert_eq!(mid.overlay.max_tick_hz, Some(144));
    }

    #[test]
    fn session_behaviors_default_to_silent_tray() {
        let config = Config::default();
        assert!(!config.behavior.start_on_login);
        assert!(config.behavior.start_in_tray);
        assert!(config.behavior.close_to_tray);
    }

    #[test]
    fn metrolist_cover_fallback_defaults_off_and_loads_an_explicit_on() {
        let config = Config::default();
        assert!(!config.behavior.metrolist_cover_fallback);
        let omitted: Config = toml::from_str("[behavior]\nnotifications_enabled = true\n").unwrap();
        assert!(!omitted.behavior.metrolist_cover_fallback);
        let explicit_on: Config = toml::from_str("[behavior]\nmetrolist_cover_fallback = true\n").unwrap();
        assert!(explicit_on.behavior.metrolist_cover_fallback);
    }

    #[test]
    fn capture_exclusion_defaults_off_and_loads_an_explicit_on() {
        let config = Config::default();
        assert!(!config.overlay.exclude_from_capture);

        let explicit_on: Config = toml::from_str("[overlay]\nexclude_from_capture = true\n").unwrap();
        assert!(explicit_on.overlay.exclude_from_capture);
    }

    #[test]
    fn click_through_defaults_off_and_loads_an_explicit_on() {
        let config = Config::default();
        assert!(!config.overlay.click_through);

        let explicit_on: Config = toml::from_str("[overlay]\nclick_through = true\n").unwrap();
        assert!(explicit_on.overlay.click_through);
    }

    #[test]
    fn unknown_config_fields_survive_a_save_round_trip() {
        // Simulates a config.toml written by a newer build or by hand: unknown
        // keys at every level must survive load → save → reload. In-memory
        // strings stand in for save()/load(), which touch the real %APPDATA%
        // config path.
        let source = r#"
future_feature = true

[overlay]
duration_ms = 4000
nested_overlay = "kept"

[behavior]
start_in_tray = false
nested_behavior = 42

[appearance]
art_size = 64
nested_appearance = [1, 2, 3]
"#;
        let mut config: Config = toml::from_str(source).unwrap();
        // A real settings change must not delete the unknown fields either.
        config.overlay.duration_ms = 5000;
        let saved = toml::to_string_pretty(&config).unwrap();
        let reloaded: Config = toml::from_str(&saved).unwrap();
        // The additive key defaults on when the source omitted it,
        // survives a round trip, and an explicit false loads through.
        assert!(reloaded.overlay.respect_system_message_duration);
        let explicit_off = "[overlay]\nrespect_system_message_duration = false\n";
        let config_off: Config = toml::from_str(explicit_off).unwrap();
        assert!(!config_off.overlay.respect_system_message_duration);
        assert_eq!(
            reloaded.unknown.get("future_feature").and_then(|v| v.as_bool()),
            Some(true)
        );
        assert_eq!(
            reloaded.overlay.unknown.get("nested_overlay").and_then(|v| v.as_str()),
            Some("kept")
        );
        assert_eq!(
            reloaded
                .behavior
                .unknown
                .get("nested_behavior")
                .and_then(|v| v.as_integer()),
            Some(42)
        );
        assert!(reloaded.appearance.unknown.contains_key("nested_appearance"));
        assert_eq!(reloaded.overlay.duration_ms, 5000);
    }

    /// A uniquely-named temporary directory removed on drop, so config tests
    /// can exercise the real filesystem without touching %APPDATA%.
    struct TempDir {
        dir: PathBuf,
    }

    impl TempDir {
        fn new(tag: &str) -> Self {
            let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
            let dir = std::env::temp_dir().join(format!("winglance-test-{tag}-{}-{stamp}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self { dir }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn sibling_names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn invalid_config_file_is_left_untouched() {
        let guard = TempDir::new("invalid-config");
        let config_path = guard.dir.join("config.toml");
        let original = b"this is not valid toml {{{ [unclosed".to_vec();
        std::fs::write(&config_path, &original).unwrap();

        let mut config = Config::load_from_path(&config_path).unwrap();
        // Defaults apply in memory only...
        assert!(!config.persistable);
        // ...and the user's file is byte-identical, with no backup or temp
        // file created next to it.
        assert_eq!(std::fs::read(&config_path).unwrap(), original);
        assert_eq!(sibling_names(&guard.dir), vec!["config.toml"]);
        // The non-persistable guard makes save_checked report disabled
        // without touching the file and without erroring.
        assert_eq!(
            config.save_checked_to(&config_path).unwrap(),
            SaveOutcome::PersistenceDisabled
        );
        assert_eq!(std::fs::read(&config_path).unwrap(), original);
    }

    #[test]
    fn partially_invalid_section_disables_persistence_and_preserves_original_bytes() {
        let guard = TempDir::new("partial-invalid-config");
        let config_path = guard.dir.join("config.toml");
        let original = br#"future_top = "kept"

[overlay]
monitor = "not-a-real-monitor"
future_overlay = "must-survive"

[behavior]
start_in_tray = false
"#;
        std::fs::write(&config_path, original).unwrap();

        let mut config = Config::load_from_path(&config_path).unwrap();
        // Valid siblings still apply in memory, but the invalid overlay cannot
        // be faithfully round-tripped because its raw future key would be lost.
        assert!(!config.behavior.start_in_tray);
        assert_eq!(config.overlay.monitor, MonitorMode::ActiveWindow);
        assert!(!config.persistable);
        assert!(config.revision.is_none());
        assert_eq!(std::fs::read(&config_path).unwrap(), original);

        config.behavior.start_in_tray = true;
        assert_eq!(
            config.save_checked_to(&config_path).unwrap(),
            SaveOutcome::PersistenceDisabled
        );
        assert_eq!(
            std::fs::read(&config_path).unwrap(),
            original,
            "a Settings save must not rewrite or discard unknown keys from an invalid section"
        );
        assert_eq!(sibling_names(&guard.dir), vec!["config.toml"]);
    }

    #[test]
    fn first_run_is_true_only_for_the_creating_launch() {
        let guard = TempDir::new("first-run");
        let config_path = guard.dir.join("config.toml");

        let config = Config::load_from_path(&config_path).unwrap();
        assert!(config.first_run, "the launch that creates the config is the first run");
        // The flag is never serialized, so it cannot leak into the file.
        assert!(!std::fs::read_to_string(&config_path).unwrap().contains("first_run"));

        let reload = Config::load_from_path(&config_path).unwrap();
        assert!(!reload.first_run, "every later launch is a normal launch");
    }

    #[test]
    fn unreadable_config_path_is_left_untouched() {
        let guard = TempDir::new("unreadable-config");
        let config_path = guard.dir.join("config.toml");
        // A directory cannot be read as a file, so every retry fails.
        std::fs::create_dir(&config_path).unwrap();

        let config = Config::load_from_path(&config_path).unwrap();
        assert!(!config.persistable);
        assert!(config_path.is_dir(), "the path must be left exactly as it was");
    }

    #[test]
    fn save_replaces_an_existing_config_file() {
        let guard = TempDir::new("save-replace");
        let config_path = guard.dir.join("config.toml");
        std::fs::write(&config_path, "overlay.duration_ms = 1000\n").unwrap();

        let mut config = Config::load_from_path(&config_path).unwrap();
        config.overlay.duration_ms = 5000;
        assert!(
            matches!(config.save_checked_to(&config_path).unwrap(), SaveOutcome::Saved(_)),
            "first save against the freshly loaded revision must succeed"
        );
        // Saving twice in a row must replace, never append or corrupt, and the
        // revision must track the newest written bytes (own consecutive saves
        // update the revision).
        config.overlay.duration_ms = 7000;
        assert!(
            matches!(config.save_checked_to(&config_path).unwrap(), SaveOutcome::Saved(_)),
            "a second save with no external edit must still succeed"
        );

        let reloaded: Config = toml::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert_eq!(reloaded.overlay.duration_ms, 7000);
        assert_eq!(
            sibling_names(&guard.dir),
            vec!["config.toml"],
            "no temp file may remain after the rename"
        );
    }

    #[test]
    fn injected_save_failure_errors_and_leaves_the_file_byte_identical() {
        // A generic I/O failure during the commit (disk full, permission
        // denied) must surface as an Err from save_checked_to — the caller
        // shows the persistent SaveFailed banner — and must leave the on-disk
        // file byte-identical with no temp state behind.
        let guard = TempDir::new("save-fail");
        let config_path = guard.dir.join("config.toml");
        let original = b"overlay.duration_ms = 4000\n";
        std::fs::write(&config_path, original).unwrap();
        let mut config = Config::load_from_path(&config_path).unwrap();
        config.overlay.duration_ms = 5000;

        test_hooks::set_fail_next_save(&config_path);
        let result = config.save_checked_to(&config_path);
        assert!(result.is_err(), "the injected failure must surface as a save error");
        assert_eq!(
            std::fs::read(&config_path).unwrap(),
            original,
            "the disk must still hold the previous value"
        );
        assert_eq!(sibling_names(&guard.dir), vec!["config.toml"], "no temp may remain");
        // The armed flag is consumed in one shot; a second save succeeds.
        assert!(matches!(
            config.save_checked_to(&config_path).unwrap(),
            SaveOutcome::Saved(_)
        ));
    }

    #[test]
    fn injected_failures_arm_independently_per_path() {
        // Two saves armed for different paths, before either save runs, must
        // each fail exactly once: a parallel test arming another path must
        // not clobber this test's arm (the regression the single-slot
        // injector had). The arms are also consumed by the save to their own
        // path only — the production call path is the witness, not the hook.
        let guard_a = TempDir::new("save-fail-a");
        let path_a = guard_a.dir.join("config.toml");
        let guard_b = TempDir::new("save-fail-b");
        let path_b = guard_b.dir.join("config.toml");
        std::fs::write(&path_a, "overlay.duration_ms = 4000\n").unwrap();
        std::fs::write(&path_b, "overlay.duration_ms = 4000\n").unwrap();
        let mut config_a = Config::load_from_path(&path_a).unwrap();
        let mut config_b = Config::load_from_path(&path_b).unwrap();
        config_a.overlay.duration_ms = 5000;
        config_b.overlay.duration_ms = 5000;

        test_hooks::set_fail_next_save(&path_a);
        test_hooks::set_fail_next_save(&path_b);

        assert!(
            config_a.save_checked_to(&path_a).is_err(),
            "path A's arm must not be clobbered by the arm for path B"
        );
        assert!(
            config_b.save_checked_to(&path_b).is_err(),
            "path B's arm must not be clobbered by the arm for path A"
        );
        assert!(
            matches!(config_a.save_checked_to(&path_a).unwrap(), SaveOutcome::Saved(_)),
            "each arm fails exactly one save"
        );
    }

    #[test]
    fn repeated_arms_for_the_same_path_each_fail_once() {
        // Arming the same path twice must fail two saves, not collapse into
        // one arm (a same-path double arm happens when the main-window banner
        // test arms twice across two failed saves).
        let path = std::env::temp_dir().join(format!("winglance-inject-repeat-{}", std::process::id()));
        test_hooks::set_fail_next_save(&path);
        test_hooks::set_fail_next_save(&path);
        assert!(test_hooks::take_fail_next_save(&path), "first arm consumed");
        assert!(test_hooks::take_fail_next_save(&path), "second arm must not be lost");
        assert!(!test_hooks::take_fail_next_save(&path), "both arms consumed");
    }

    #[test]
    fn default_monitor_mode_is_active_window() {
        let config = Config::default();
        assert_eq!(config.overlay.monitor, MonitorMode::ActiveWindow);
    }

    #[test]
    fn save_checked_conflicts_on_an_external_known_value_edit() {
        // An external writer changes a KNOWN field after we loaded: the save
        // must refuse and the external version must stay on disk.
        let guard = TempDir::new("conflict-known");
        let config_path = guard.dir.join("config.toml");
        std::fs::write(&config_path, "overlay.duration_ms = 4000\n").unwrap();
        let mut config = Config::load_from_path(&config_path).unwrap();
        config.overlay.duration_ms = 5000;
        // The external edit lands after our load.
        std::fs::write(&config_path, "overlay.duration_ms = 9000\n").unwrap();

        assert_eq!(
            config.save_checked_to(&config_path).unwrap(),
            SaveOutcome::Conflict,
            "a hand-edited file must never be silently overwritten"
        );
        assert_eq!(
            std::fs::read_to_string(&config_path).unwrap(),
            "overlay.duration_ms = 9000\n"
        );
        assert_eq!(sibling_names(&guard.dir), vec!["config.toml"]);
    }

    #[test]
    fn save_checked_conflicts_if_target_is_replaced_with_identical_bytes_during_commit() {
        let guard = TempDir::new("conflict-identity");
        let config_path = guard.dir.join("config.toml");
        let displaced = guard.dir.join("config-old.toml");
        let original = "overlay.duration_ms = 4000\n";
        std::fs::write(&config_path, original).unwrap();
        let mut config = Config::load_from_path(&config_path).unwrap();
        config.overlay.duration_ms = 5000;
        let probe_path = config_path.clone();
        let probe_displaced = displaced.clone();
        crate::winutil::test_hooks::arm_replace_probe(move || {
            std::fs::rename(&probe_path, &probe_displaced).unwrap();
            std::fs::write(&probe_path, original).unwrap();
        });

        assert_eq!(config.save_checked_to(&config_path).unwrap(), SaveOutcome::Conflict);
        assert_eq!(std::fs::read_to_string(&config_path).unwrap(), original);
        assert_eq!(std::fs::read_to_string(&displaced).unwrap(), original);
    }

    #[test]
    fn save_checked_conflicts_on_an_external_unknown_field_edit() {
        // An external writer adds an UNKNOWN key (a newer build or a hand
        // edit). The save must refuse and keep the unknown key on disk; the
        // in-memory config already preserves it via the unknown table, and a
        // blind save would still have been a silent clobber of the edit.
        let guard = TempDir::new("conflict-unknown");
        let config_path = guard.dir.join("config.toml");
        std::fs::write(&config_path, "overlay.duration_ms = 4000\n").unwrap();
        let mut config = Config::load_from_path(&config_path).unwrap();
        config.overlay.duration_ms = 5000;
        std::fs::write(&config_path, "overlay.duration_ms = 4000\nfuture_key = 1\n").unwrap();

        assert_eq!(config.save_checked_to(&config_path).unwrap(), SaveOutcome::Conflict);
        assert!(
            std::fs::read_to_string(&config_path)
                .unwrap()
                .contains("future_key = 1")
        );
    }

    #[test]
    fn oversized_config_is_left_untouched_and_nonpersistable() {
        // A config file beyond the size bound is never parsed, never captured
        // into a revision, and never overwritten.
        let guard = TempDir::new("oversized-config");
        let config_path = guard.dir.join("config.toml");
        let blob = vec![b'x'; MAX_CONFIG_BYTES + 1];
        std::fs::write(&config_path, &blob).unwrap();

        let mut config = Config::load_from_path(&config_path).unwrap();
        assert!(!config.persistable);
        assert!(config.revision.is_none());
        assert_eq!(std::fs::read(&config_path).unwrap(), blob);
        assert_eq!(
            config.save_checked_to(&config_path).unwrap(),
            SaveOutcome::PersistenceDisabled
        );
        assert_eq!(std::fs::read(&config_path).unwrap(), blob);
    }

    #[test]
    fn replacement_failure_leaves_the_original() {
        // The rename cannot replace a directory with a file: the write must
        // fail, clean up its temp, and leave the original directory entry
        // exactly as it was.
        let guard = TempDir::new("replace-fail");
        let config_path = guard.dir.join("config.toml");
        std::fs::create_dir(&config_path).unwrap();
        std::fs::write(guard.dir.join("other"), b"keep").unwrap();

        assert!(Config::write_temp_and_rename(&config_path, b"[overlay]\n").is_err());
        assert!(config_path.is_dir(), "the target must be left as-is");
        assert_eq!(
            sibling_names(&guard.dir),
            vec!["config.toml", "other"],
            "no temp file may remain after a failed replace"
        );
    }

    #[test]
    fn failed_write_leaves_no_temp_state() {
        // The parent of the target is a regular FILE, so the earliest
        // write-through step (creating the parent directory, then the temp
        // next to it) fails: whatever step of the write-through path fails,
        // no partial state may remain behind.
        let guard = TempDir::new("write-fail");
        let blocker = guard.dir.join("blocker");
        std::fs::write(&blocker, b"not a directory").unwrap();
        let config_path = blocker.join("config.toml");

        assert!(Config::write_temp_and_rename(&config_path, b"[overlay]\n").is_err());
        assert_eq!(
            sibling_names(&guard.dir),
            vec!["blocker"],
            "no temp file may exist after the failed write"
        );
    }

    #[test]
    fn deleted_config_is_reported_as_conflict() {
        // The file vanishes between load and save: the verification re-read
        // fails, which must surface as a conflict (never a blind write) and
        // must not re-create the file.
        let guard = TempDir::new("deleted-config");
        let config_path = guard.dir.join("config.toml");
        std::fs::write(&config_path, "overlay.duration_ms = 4000\n").unwrap();
        let mut config = Config::load_from_path(&config_path).unwrap();
        config.overlay.duration_ms = 5000;
        std::fs::remove_file(&config_path).unwrap();

        assert_eq!(config.save_checked_to(&config_path).unwrap(), SaveOutcome::Conflict);
        assert!(!config_path.exists(), "a deleted config must not be re-created");
        assert_eq!(sibling_names(&guard.dir), Vec::<String>::new());
    }

    #[test]
    fn grown_config_at_save_conflicts_and_is_untouched() {
        // The file is replaced by one past the size bound after load: the
        // save must refuse to touch it (the metadata pre-check avoids even
        // buffering it) and report a conflict.
        let guard = TempDir::new("grown-config");
        let config_path = guard.dir.join("config.toml");
        std::fs::write(&config_path, "overlay.duration_ms = 4000\n").unwrap();
        let mut config = Config::load_from_path(&config_path).unwrap();
        config.overlay.duration_ms = 5000;
        let blob = vec![b'x'; MAX_CONFIG_BYTES + 1];
        std::fs::write(&config_path, &blob).unwrap();

        assert_eq!(config.save_checked_to(&config_path).unwrap(), SaveOutcome::Conflict);
        assert_eq!(std::fs::read(&config_path).unwrap(), blob);
    }

    #[test]
    fn monitor_mode_defaults_round_trips_and_rejects_unknown_forms() {
        // A config.toml written before the monitor setting existed has no
        // `[overlay] monitor` key and must keep today's behavior while the
        // rest of the section still loads.
        let config: Config = toml::from_str("[overlay]\nduration_ms = 4000\n").unwrap();
        assert_eq!(config.overlay.monitor, MonitorMode::ActiveWindow);
        assert_eq!(config.overlay.duration_ms, 4000);

        // The exact on-disk forms, as a user would hand-edit them.
        for (form, expected) in [
            ("active-window", MonitorMode::ActiveWindow),
            ("primary", MonitorMode::Primary),
            ("index-0", MonitorMode::Index(0)),
            ("index-2", MonitorMode::Index(2)),
        ] {
            let config: Config = toml::from_str(&format!("[overlay]\nmonitor = \"{form}\"\n")).unwrap();
            assert_eq!(
                config.overlay.monitor, expected,
                "monitor = \"{form}\" in [overlay] must map to {expected:?}"
            );
        }

        // Within a table, a mode serializes to a plain string value and
        // parses back to the same variant.
        #[derive(Serialize, Deserialize)]
        struct Wrapper {
            m: MonitorMode,
        }
        for mode in [
            MonitorMode::ActiveWindow,
            MonitorMode::Primary,
            MonitorMode::Index(0),
            MonitorMode::Index(3),
        ] {
            let text = toml::to_string_pretty(&Wrapper { m: mode }).unwrap();
            let back: Wrapper = toml::from_str(&text).unwrap();
            assert_eq!(back.m, mode, "round trip of {text:?} must preserve the mode");
        }

        // A full config save keeps the hand-editable string form.
        let mut config = Config::default();
        config.overlay.monitor = MonitorMode::Index(2);
        let saved = toml::to_string_pretty(&config).unwrap();
        assert!(
            saved.contains("monitor = \"index-2\""),
            "the mode must serialize in its hand-editable string form:\n{saved}"
        );
        let reloaded: Config = toml::from_str(&saved).unwrap();
        assert_eq!(reloaded.overlay.monitor, MonitorMode::Index(2));

        // Unknown strings and malformed indices are hard deserialization
        // errors (the load path then applies defaults in memory and leaves
        // the user's file untouched), never a silent reinterpretation.
        for bad in [
            "\"bogus\"",
            "\"Index(1)\"",
            "\"index\"",
            "\"index-\"",
            "\"index--1\"",
            "\"index-abc\"",
        ] {
            assert!(
                toml::from_str::<MonitorMode>(bad).is_err(),
                "{bad} must not parse as a monitor mode"
            );
        }
    }

    #[test]
    fn pinned_source_defaults_to_none_and_round_trips() {
        // The default config has no pin.
        assert_eq!(Config::default().behavior.pinned_source, None);
        // A config that never mentions the key deserializes to None.
        let config: Config = toml::from_str("[behavior]\n").unwrap();
        assert_eq!(config.behavior.pinned_source, None);
        // An explicit value loads and survives a save round trip.
        let mut config: Config = toml::from_str("[behavior]\npinned_source = \"spotify\"\n").unwrap();
        assert_eq!(config.behavior.pinned_source.as_deref(), Some("spotify"));
        let saved = toml::to_string_pretty(&config).unwrap();
        let reloaded: Config = toml::from_str(&saved).unwrap();
        assert_eq!(reloaded.behavior.pinned_source.as_deref(), Some("spotify"));
        // Clearing the pin (None) serializes to an omitted key, so an unset
        // pin never leaves a stale empty string in config.toml.
        config.behavior.pinned_source = None;
        let cleared = toml::to_string_pretty(&config).unwrap();
        assert!(!cleared.contains("pinned_source"), "{cleared}");
    }

    #[test]
    fn pinned_source_normalizes_trim_and_empty_to_none() {
        // normalize() trims stray whitespace around a hand-edited pattern.
        let mut padded = Config::default();
        padded.behavior.pinned_source = Some("  spotify  ".to_string());
        padded.normalize();
        assert_eq!(padded.behavior.pinned_source.as_deref(), Some("spotify"));
        // An empty (or whitespace-only) value means no pin — the same rule
        // the settings UI relies on when it clears the selection.
        let mut empty = Config::default();
        empty.behavior.pinned_source = Some(String::new());
        empty.normalize();
        assert_eq!(empty.behavior.pinned_source, None);
        let mut blank = Config::default();
        blank.behavior.pinned_source = Some("   ".to_string());
        blank.normalize();
        assert_eq!(blank.behavior.pinned_source, None);
    }

    #[test]
    fn layout_defaults_to_expanded_with_separation_off() {
        let config = Config::default();
        assert_eq!(config.overlay.layout, LayoutMode::Expanded);
        assert!(!config.overlay.compact_position_separate);
        assert_eq!(
            config.overlay.compact_effective(),
            CompactPosition {
                vertical: VerticalPosition::Top,
                horizontal: HorizontalPosition::Center,
                margin: 8,
                x: None,
                y: None,
                monitor: MonitorMode::ActiveWindow,
            }
        );
    }

    #[test]
    fn layout_round_trips_through_toml() {
        for (form, expected) in [
            ("expanded", LayoutMode::Expanded),
            ("compact", LayoutMode::Compact),
            ("auto", LayoutMode::Auto),
            ("persistent-compact", LayoutMode::PersistentCompact),
        ] {
            let config: Config = toml::from_str(&format!("[overlay]\nlayout = \"{form}\"\n")).unwrap();
            assert_eq!(
                config.overlay.layout, expected,
                "layout = \"{form}\" in [overlay] must map to {expected:?}"
            );
            let saved = toml::to_string_pretty(&config).unwrap();
            assert!(
                saved.contains(&format!("layout = \"{form}\"")),
                "the mode must serialize in its hand-editable string form:\n{saved}"
            );
        }
        // Unknown modes are hard deserialization errors, never a silent
        // reinterpretation.
        assert!(toml::from_str::<Config>("[overlay]\nlayout = \"bogus\"\n").is_err());
    }

    #[test]
    fn hover_toggles_default_on_and_round_trip_through_toml() {
        // Both default to true. This is a deliberate model change from the
        // old single compact_hover_action: compact pills now expand on the
        // first hover and dismiss on the second, and hovering an expanded
        // pill arms a 500 ms dismiss — the previous model deferred an
        // expanded pill's countdown while the cursor stayed on it, and had
        // no equivalent of dismiss-on-hover at all.
        let defaults = Config::default();
        assert!(defaults.overlay.dismiss_on_hover);
        assert!(defaults.overlay.expand_compact_on_hover);
        for (key, value) in [("dismiss_on_hover", "false"), ("expand_compact_on_hover", "false")] {
            let config: Config = toml::from_str(&format!("[overlay]\n{key} = {value}\n")).unwrap();
            let loaded = if key == "dismiss_on_hover" {
                config.overlay.dismiss_on_hover
            } else {
                config.overlay.expand_compact_on_hover
            };
            assert!(!loaded, "{key} = {value} in [overlay] must load as false");
            let saved = toml::to_string_pretty(&config).unwrap();
            assert!(
                saved.contains(&format!("{key} = {value}")),
                "the toggle must serialize back:\n{saved}"
            );
        }
    }

    #[test]
    fn compact_effective_mirrors_expanded_unless_separation_is_on() {
        // Separation off: the Compact position mirrors the Expanded one, and
        // a stale/customized independent Compact position must not leak
        // through.
        let mut config = Config::default();
        config.overlay.vertical = VerticalPosition::Bottom;
        config.overlay.horizontal = HorizontalPosition::Right;
        config.overlay.margin = 24;
        config.overlay.position_x = Some(120);
        config.overlay.position_y = Some(40);
        config.overlay.monitor = MonitorMode::Index(1);
        config.overlay.compact_vertical = VerticalPosition::Top;
        config.overlay.compact_horizontal = HorizontalPosition::Left;
        assert_eq!(
            config.overlay.compact_effective(),
            CompactPosition {
                vertical: VerticalPosition::Bottom,
                horizontal: HorizontalPosition::Right,
                margin: 24,
                x: Some(120),
                y: Some(40),
                monitor: MonitorMode::Index(1),
            }
        );

        // Separation on: the independent Compact fields win, and the Expanded
        // position itself is untouched by the flag.
        let mut config = Config::default();
        config.overlay.vertical = VerticalPosition::Bottom;
        config.overlay.compact_vertical = VerticalPosition::Top;
        config.overlay.compact_horizontal = HorizontalPosition::Left;
        config.overlay.compact_position_x = Some(80);
        config.overlay.compact_position_separate = true;
        assert_eq!(config.overlay.compact_effective().vertical, VerticalPosition::Top);
        assert_eq!(config.overlay.compact_effective().x, Some(80));
        assert_eq!(config.overlay.vertical, VerticalPosition::Bottom);

        // `compact_is_default` tracks any Compact customization.
        let mut config = Config::default();
        assert!(config.overlay.compact_is_default());
        config.overlay.compact_horizontal = HorizontalPosition::Right;
        assert!(!config.overlay.compact_is_default());
    }

    #[test]
    fn auto_compact_sources_survive_a_save_round_trip() {
        let mut config = Config::default();
        config.behavior.auto_compact_sources = vec!["youtube-music".into(), "netflix".into()];
        let saved = toml::to_string_pretty(&config).unwrap();
        assert!(saved.contains("auto_compact_sources"), "{saved}");
        let reloaded: Config = toml::from_str(&saved).unwrap();
        assert_eq!(
            reloaded.behavior.auto_compact_sources,
            vec!["youtube-music".to_string(), "netflix".to_string()]
        );
    }

    #[test]
    fn switching_layout_keeps_auto_compact_sources() {
        // Auto-compact sources are persisted regardless of the selected
        // layout and must never be cleared by a layout switch.
        let mut config = Config::default();
        config.behavior.auto_compact_sources = vec!["spotify".into()];
        for mode in [
            LayoutMode::Expanded,
            LayoutMode::Compact,
            LayoutMode::Auto,
            LayoutMode::PersistentCompact,
        ] {
            config.overlay.layout = mode;
            let saved = toml::to_string_pretty(&config).unwrap();
            let reloaded: Config = toml::from_str(&saved).unwrap();
            assert_eq!(reloaded.behavior.auto_compact_sources, vec!["spotify".to_string()]);
        }
    }

    #[test]
    fn compact_margin_is_bounded() {
        let mut config = Config::default();
        config.overlay.compact_margin = 10_000;
        config.normalize();
        assert_eq!(config.overlay.compact_margin, 500);
    }

    #[test]
    fn compact_corner_radius_defaults_round_trips_and_clamps() {
        // Defaults: expanded and Compact radii are independent knobs.
        let config = Config::default();
        assert_eq!(config.appearance.corner_radius, 26.0);
        assert_eq!(config.appearance.compact_corner_radius, 12.0);

        // A config written before this key existed must load successfully and
        // use the new default, with the existing radius untouched.
        let config: Config = toml::from_str("[appearance]\ncorner_radius = 26.0\n").unwrap();
        assert_eq!(config.appearance.corner_radius, 26.0);
        assert_eq!(config.appearance.compact_corner_radius, 12.0);

        // Any combination is valid, including equal values for both layouts;
        // each radius round-trips independently.
        for (corner, compact) in [(26.0, 12.0), (20.0, 8.0), (26.0, 26.0)] {
            let config: Config = toml::from_str(&format!(
                "[appearance]\ncorner_radius = {corner}\ncompact_corner_radius = {compact}\n"
            ))
            .unwrap();
            assert_eq!(config.appearance.corner_radius, corner);
            assert_eq!(config.appearance.compact_corner_radius, compact);
            let saved = toml::to_string_pretty(&config).unwrap();
            assert!(saved.contains("compact_corner_radius"), "{saved}");
            let reloaded: Config = toml::from_str(&saved).unwrap();
            assert_eq!(reloaded.appearance.corner_radius, corner);
            assert_eq!(reloaded.appearance.compact_corner_radius, compact);
        }

        // `compact` is the already-resolved effective layout, so Auto that
        // resolved to Expanded/Compact selects the matching radius without
        // any Auto-specific logic here.
        let mut config = Config::default();
        config.appearance.corner_radius = 20.0;
        config.appearance.compact_corner_radius = 8.0;
        assert_eq!(config.appearance.effective_corner_radius(false), 20.0);
        assert_eq!(config.appearance.effective_corner_radius(true), 8.0);

        // Normalize clamps both ends of the Compact radius.
        for (input, expected) in [(1000.0, 48.0), (-5.0, 4.0)] {
            let mut config = Config::default();
            config.appearance.compact_corner_radius = input;
            config.normalize();
            assert_eq!(config.appearance.compact_corner_radius, expected);
        }
    }

    #[test]
    fn docs_and_config_example_cover_every_config_field() {
        // Every serializable field must be documented in both
        // docs/configuration.md and config.example.toml. The key set is
        // derived from a fully-populated default config, so no struct field
        // can be added without this test failing until both files mention
        // it — the schema drift the review found cannot recur.
        let mut config = Config::default();
        // Populate the Option fields that skip_serializing_if would omit.
        config.overlay.position_x = Some(0);
        config.overlay.position_y = Some(0);
        config.overlay.compact_position_x = Some(0);
        config.overlay.compact_position_y = Some(0);
        let serialized = toml::to_string_pretty(&config).unwrap();
        let keys: Vec<&str> = serialized
            .lines()
            .filter_map(|line| line.split_once('=').map(|(key, _)| key.trim()))
            .collect();
        assert!(
            keys.len() >= 30,
            "the fully-populated default must expose the whole field set, got {keys:?}"
        );
        let example = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/config.example.toml"))
            .expect("config.example.toml must exist at the crate root");
        let doc = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/configuration.md"))
            .expect("docs/configuration.md must exist at the crate root");

        let missing_in_example: Vec<&str> = keys
            .iter()
            .copied()
            .filter(|key| !example.contains(&format!("{key} =")))
            .collect();
        let missing_in_docs: Vec<&str> = keys
            .iter()
            .copied()
            .filter(|key| !doc.contains(&format!("`{key}`")))
            .collect();

        assert!(
            missing_in_example.is_empty(),
            "config.example.toml does not cover: {missing_in_example:?}"
        );
        assert!(
            missing_in_docs.is_empty(),
            "docs/configuration.md does not cover: {missing_in_docs:?}"
        );
    }

    #[test]
    fn config_example_values_equal_the_code_defaults() {
        // The coverage test above proves the example mentions every key; this
        // test proves it carries the same *values* as the code defaults, so a
        // default changed in code (or a value edited in the example) fails the
        // suite at the drifting key instead of passing silently. A commented-
        // out key in the example means "the default value" (how max_tick_hz is
        // documented), so unset Option fields are filled from the defaults
        // before the pair-by-pair comparison.
        let example = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/config.example.toml"))
            .expect("config.example.toml must exist at the crate root");
        let mut parsed: Config =
            toml::from_str(&example).expect("config.example.toml must deserialize into the Config schema");
        parsed.normalize();
        let defaults = Config::default();
        if parsed.overlay.max_tick_hz.is_none() {
            parsed.overlay.max_tick_hz = defaults.overlay.max_tick_hz;
        }
        let parsed_text = toml::to_string_pretty(&parsed).expect("parsed config must serialize");
        let defaults_text = toml::to_string_pretty(&defaults).expect("default config must serialize");
        fn pairs(text: &str) -> Vec<(&str, &str)> {
            text.lines()
                .filter_map(|line| line.split_once('=').map(|(key, value)| (key.trim(), value.trim())))
                .collect()
        }
        assert_eq!(
            pairs(&parsed_text),
            pairs(&defaults_text),
            "config.example.toml values must equal the code defaults"
        );
    }

    #[test]
    fn tray_menu_lists_in_readme_and_docs_cover_every_entry() {
        // The tray menu offers more than the preset durations and the three
        // classic layouts: a custom duration entry (Custom…), the Persistent
        // Compact layout, and a Preview Notification command. Both user-facing
        // documents must mention all three so the tray list cannot silently
        // drift from the menu again.
        let readme = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/README.md"))
            .expect("README.md must exist at the crate root");
        let doc = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/configuration.md"))
            .expect("docs/configuration.md must exist at the crate root");
        for (file, text) in [("README.md", &readme), ("docs/configuration.md", &doc)] {
            for needle in ["Custom…", "Persistent Compact", "Preview Notification"] {
                assert!(text.contains(needle), "{file} must mention the tray {needle:?} entry");
            }
        }
    }

    #[test]
    fn finite_clamp_falls_back_to_default_for_non_finite_values() {
        // NaN and ±inf must not pass through f32::clamp (which leaves NaN
        // untouched and has no opinion on inf): they fall back to the
        // documented default.
        assert_eq!(finite_clamp(f32::NAN, 26.0, 4.0, 48.0), 26.0);
        assert_eq!(finite_clamp(f32::INFINITY, 26.0, 4.0, 48.0), 26.0);
        assert_eq!(finite_clamp(f32::NEG_INFINITY, 26.0, 4.0, 48.0), 26.0);
        // Finite values clamp exactly like f32::clamp, including the
        // boundaries and a value already in range.
        assert_eq!(finite_clamp(2.0, 26.0, 4.0, 48.0), 4.0);
        assert_eq!(finite_clamp(100.0, 26.0, 4.0, 48.0), 48.0);
        assert_eq!(finite_clamp(26.0, 26.0, 4.0, 48.0), 26.0);
        // Negative zero is finite and clamps to the floor, like clamp.
        assert_eq!(finite_clamp(-0.0, 26.0, 4.0, 48.0), 4.0);
    }

    #[test]
    fn non_finite_appearance_values_fall_back_to_defaults() {
        // TOML accepts nan/inf spellings for floats; a config declaring them
        // must end up at the documented defaults (each reported as a
        // normalization change), never at a NaN/inf value that would poison
        // rendering and layout math.
        let source = r#"
[appearance]
corner_radius = nan
compact_corner_radius = inf
padding = -inf
font_size_title = nan
font_size_artist = inf
"#;
        let mut config: Config = toml::from_str(source).unwrap();
        let before = config.clone();
        config.normalize();
        let defaults = AppearanceConfig::default();
        assert_eq!(config.appearance.corner_radius, defaults.corner_radius);
        assert_eq!(config.appearance.compact_corner_radius, defaults.compact_corner_radius);
        assert_eq!(config.appearance.padding, defaults.padding);
        assert_eq!(config.appearance.font_size_title, defaults.font_size_title);
        assert_eq!(config.appearance.font_size_artist, defaults.font_size_artist);
        let changes = Config::normalized_changes(&before, &config);
        assert_eq!(changes.len(), 5, "{changes:#?}");
        assert!(
            changes
                .iter()
                .any(|c| c.contains("appearance.corner_radius") && c.contains("NaN")),
            "{changes:#?}"
        );
    }

    #[test]
    fn config_at_the_exact_size_bound_still_loads() {
        // MAX_CONFIG_BYTES is an inclusive bound: a valid file of exactly that
        // size loads normally (persistable, revision captured); only a file
        // past the bound becomes nonpersistable defaults.
        let guard = TempDir::new("boundary-config");
        let config_path = guard.dir.join("config.toml");
        let head = "[appearance]\npadding = 20.0\ncomment = \"";
        let pad = MAX_CONFIG_BYTES - head.len() - 1; // the closing quote
        let source = format!("{head}{}\"", "x".repeat(pad));
        assert_eq!(source.len(), MAX_CONFIG_BYTES);
        std::fs::write(&config_path, &source).unwrap();

        let config = Config::load_from_path(&config_path).unwrap();
        assert!(config.persistable, "an exactly-bound file must still load");
        assert!(config.revision.is_some());
        assert_eq!(config.appearance.padding, 20.0);
    }

    #[test]
    fn effective_display_duration_prefers_the_larger_value_only_when_respecting_the_system() {
        // Respect on: the larger of the two values wins in both directions.
        assert_eq!(effective_display_duration(2000, 5000, true), 5000);
        assert_eq!(effective_display_duration(8000, 5000, true), 8000);
        assert_eq!(effective_display_duration(5000, 5000, true), 5000);
        // Respect off: the configured value is the explicit override, even
        // when shorter than the system preference.
        assert_eq!(effective_display_duration(2000, 5000, false), 2000);
        assert_eq!(effective_display_duration(8000, 5000, false), 8000);
        // A zero/degenerate system sample must never shorten the pill.
        assert_eq!(effective_display_duration(3000, 0, true), 3000);
    }
}
