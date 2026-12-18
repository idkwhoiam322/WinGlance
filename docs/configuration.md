# Configuration reference

The config file is `%APPDATA%\WinGlance\WinGlance\data\config.toml`. It is created
automatically with the defaults below on first run. `Config::normalize()`
clamps every value to the safe ranges listed; out-of-range values are
clamped to the safe ranges listed and each clamp is logged as a warning, but
the file itself is not rewritten (see `docs/architecture.md`).

> **Known limitation:** a hand-edited `config.toml` is only read at startup.
> There is no live reload while the app is running — restart WinGlance after
> editing the file by hand. Settings changed from the tray menu or the
> Settings pane are applied immediately and persisted.

> **Staged parsing — syntax errors vs. field errors.** Every documented range above is clamped with a warning per field. Files larger than 1 MiB are rejected without being read (and a file that grows past that bound is treated as an external edit: settings changes stay in memory and refuse to save). A file that cannot be *parsed* — truncated TOML, an unclosed string or table, `overlay = "not-a-table"` — is rejected as a whole: defaults apply for that run, the file is left untouched, and persistence is disabled (the Settings pane shows a banner). A file that *parses* but holds a single bad value inside one section — e.g. `layout = "bogus"` or `duration_ms = "fast"` under `[overlay]` — resets that section to defaults in memory while valid sibling sections (`[behavior]`, `[appearance]`) and top-level unknown keys survive. Because this build cannot faithfully round-trip the invalid section, persistence is disabled for the run: the original file stays byte-identical and Settings shows the persistence warning banner. The bad section is `warn!`ed per section (`config [overlay] invalid …; using defaults for [overlay]`). A misspelled key is not a parse error: it is an unknown key (preserved and warned about, see below). Every rejection or staged fallback is logged at startup. Within a single section the fallback is atomic — one bad field resets the whole section, not just that field.

> **Saves are canonical.** A settings change rewrites the file in canonical
> form: unknown fields and their values are preserved (each is warned about
> at startup), but comments, key order and formatting are not. Unknown
> integer values are preserved up to the 64-bit signed range; anything
> larger makes the file unparsable (see above).

## [overlay]

| Key            | Default | Range   | Effect                                            |
|----------------|---------|---------|---------------------------------------------------|
| `duration_ms`  | `5000`  | 500–60000 | How long the pill stays visible before collapsing |
| `respect_system_message_duration` | `true` | bool | While on, the pill stays up at least as long as Windows' "show notifications for" preference (the larger of it and `duration_ms` wins). `false` makes `duration_ms` the exact duration. The Settings pane's Duration row shows the effective value (e.g. `2s (system 5s)`) when the preference wins, and a **Respect system message duration** toggle edits this key |

> **Progress bar.** When the playing app reports timeline position via SMTC
> (Spotify, Groove, MusicBee, and a few others — not browsers), the pill draws
> a thin accent bar along its bottom edge that advances with playback, freezes
> while paused, and re-bases on a seek. The `⏱` clock glyph in the meta row is
> suppressed in favor of the bar while it is visible (the `m:ss` text remains).
> Apps that do not report position show no bar and behave exactly as before.
| `animation_ms` | `500`   | 100–1000 | Expand/collapse animation length                  |
| `layout`       | `"expanded"` | `expanded` \| `compact` \| `auto` \| `persistent-compact` | Which pill layout is used (see below) |
| `vertical`     | `"top"` | `top` \| `bottom` | Which monitor edge the pill anchors to |
| `horizontal`   | `"center"` | `left` \| `center` \| `right` | Horizontal anchor within the work area |
| `margin`       | `8`     | 0–500   | Distance from the chosen edge (logical px)        |
| `max_width`    | `340`   | 180–800 | Maximum pill width in logical pixels              |
| `position_x`   | *(unset)* | integer | Absolute X override (96-DPI logical px); set by *Adjust position…* |
| `position_y`   | *(unset)* | integer | Absolute Y override (96-DPI logical px); set by *Adjust position…* |
| `max_tick_hz`  | `60`    | 60–1000 | Animation tick-rate cap in Hz (config.toml only; see below) |
| `monitor`      | `"active-window"` | string | Which display the pill is placed on (see below) |
| `monitor_device_id` / `monitor_device_index` | *(managed)* | string / integer | WinGlance-managed identity metadata for an explicit `index-N` selection; normally omit these keys |
| `compact_position_separate` | `false` | bool | Give the Compact layout its own position (see below). The settings toggle displays the *inverse* polarity: ON = Compact follows Expanded (`false`), OFF = independent (`true`) |
| `compact_vertical` | `"top"` | `top` \| `bottom` | Compact layout's vertical anchor (only consulted while `compact_position_separate` is on) |
| `compact_horizontal` | `"center"` | `left` \| `center` \| `right` | Compact layout's horizontal anchor (same condition) |
| `compact_margin` | `8`   | 0–500   | Compact layout's edge distance (same condition)   |
| `compact_position_x` | *(unset)* | integer | Absolute X override for the Compact layout; set by the compact *Adjust position…* |
| `compact_position_y` | *(unset)* | integer | Absolute Y override for the Compact layout        |
| `compact_monitor` | `"active-window"` | string | Which display the Compact layout is placed on     |
| `compact_monitor_device_id` / `compact_monitor_device_index` | *(managed)* | string / integer | Managed identity metadata for the independent Compact monitor slot |
| `dismiss_on_hover` | `true` | bool | Hovering a pill in the Expanded layout arms a 500 ms dismissal cap; leaving before it fires cancels that hover cap and restores the prior deadline. For Compact pills it makes the second hover dismiss (see below) |
| `expand_compact_on_hover` | `true` | bool | Hovering a pill in the Compact layout expands it in place; with `dismiss_on_hover` on, the second hover dismisses (see below) |
| `glass_effect` | `false` | bool | Opt in to the Windows 11 Composition glass body: live desktop Backdrop Gaussian blur with a restrained tint behind the existing sharp layered foreground. Artwork/text/progress remain unblurred and the palette aura/comet bleed outside the rounded glass clip. High Contrast, the system reduced-overlap preference, or unavailable Composition support fall back to the existing solid material |
| `glass_blur_amount` | `16` | 0–64 | Composition Gaussian blur amount, in pixels. The Settings row cycles 32 → 24 → 20 → 16 → 12 → 8; the glass tuning guide includes recommended blur/opacity combinations |
| `glass_opacity_percent` | `10` | 0–100 | Material-density percentage shared by the Composition tint and faint foreground wash. The Settings row cycles 30 → 20 → 14 → 10 → 5 → 0; the default pair is 16 px / 10% |
| `fade_persistent_pill` | `true` | bool | With `layout = "persistent-compact"`, fade the pill to idle opacity once `duration_ms` passes without cursor interaction. Off: the pill stays at full opacity while media is playing or paused (no idle fade), and hides only when the source has stopped. Hiding for fullscreen/listed foregrounds (`hide_for_auto_compact_sources`) applies either way |
| `exclude_from_capture` | `false` | bool | Exclude the overlay from supported screen-capture APIs while keeping it visible on the local desktop. The single overlay window serves both the Compact and Expanded layouts, so the setting covers both. Uses `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`; requires Windows 10 version 2004 or later. Support varies by capture method, and this is not DRM or a guarantee against every capture path |
| `click_through` | `false` | bool | When true, mouse input over the pill passes to the window underneath, including a fullscreen game. When false (the default), the overlay keeps mouse input over its bounds: a click there does nothing and does not reach the app behind it. The pill remains passive either way; it never activates or handles clicks |

`layout` accepts one of:

- `"expanded"` — the classic pill: title, artist, source app and a small
  album-art square.
- `"compact"` — a slim pill: album art, single title line, app icon and the
  playback symbol, no artist/source rows.
- `"auto"` — per-foreground resolution: the pill compacts while the
  foreground app is fullscreen or its executable matches an
  `auto_compact_sources` pattern, and expands otherwise. The verdict is
  re-sampled at every show and whenever the foreground window changes.
  The fullscreen verdict compares the foreground window's rect against
  the foreground window's own monitor's full rect, which a maximized
  window only covers when the taskbar reserves no work-area space: with
  the taskbar set to auto-hide (or replaced by a third-party shell), a
  maximized window reads as fullscreen and the pill compacts for it too.
- `"persistent-compact"` — the pill is always shown, but in the Compact
  layout (a slim, lower-profile pill). Useful for a permanent status
   indicator that never auto-hides. The pill fades to idle opacity after
   `duration_ms` of no cursor interaction; with `fade_persistent_pill` off,
   it stays at full opacity while media plays or is paused and hides only
   when the source has stopped.

While `compact_position_separate` is `false`, the Compact layout follows the
live Expanded position — changing `vertical`/`horizontal`/`margin`/`monitor`
or dragging a custom placement moves the compact pill with it, and the
`compact_*` fields are retained but ignored. The settings row and the tray
submenu stay fully editable in this state: edits land in the `compact_*`
fields and take visible effect once the toggle is turned off (independent)
and the pill is actually Compact (or Auto resolving to Compact). They are
never lost: the first switch to independent copies the current Expanded
position into still-default `compact_*` fields, while later switches restore
the previously customized values.

`monitor` accepts one of:

- `"active-window"` — the display of the foreground window (the historical
  behavior; also the default for configs written before this key existed).
- `"primary"` — the display Windows marks as primary.
- `"index-N"` — the (N+1)-th display in Windows' enumeration order, so
  `"index-0"` is the first display, `"index-1"` the second, and so on.

On the first run where an `index-N` selection can be resolved, WinGlance
records Windows' per-monitor device-interface path beside the numeric index.
Future runs prefer that identity, so a display-enumeration reorder does not
silently move the pill to a different physical monitor. The numeric index stays
as the backward-compatible fallback for old configs or systems where Windows
does not expose an interface path. If a remembered monitor is temporarily
unplugged, the pill uses the primary display without erasing the identity; when
the monitor returns it is selected again even at a different enumeration
position. The `*_monitor_device_*` keys are managed metadata and normally should
not be hand-edited. Custom
`position_x`/`position_y` values keep their existing semantics: absolute
virtual-screen coordinates in 96-DPI logical pixels — not relative to the
selected display — and the resulting position is clamped into the selected
display's work area.

`max_tick_hz` caps how often the pill's animation refreshes; on higher-refresh
monitors the UI thread is throttled down to it. Motion stays time-based — the
cap only limits repaint frequency. The period is derived in nanoseconds, so
the default 60 Hz cap really is 16.666… ms rather than a rounded 16 ms, which
would beat against a 60 Hz composition and read as periodic judder. Values at
or below 60 keep the default 60 Hz cap, and values above 1000 are clamped to
1000. It is configurable only via `config.toml`, not the Settings UI.

> **Windows animation/transparency preferences.** The "animation effects"
> preference and the "minimize translucent overlapped content" preference
> (System Parameters `SPI_GETCLIENTAREAANIMATION` /
> `SPI_GETDISABLEOVERLAPPEDCONTENT`) both disable the pill's *motion*: all
> animations complete instantly and the pill behaves statically. The
> reduced-overlap preference also suppresses the optional Composition glass
> companion, because it explicitly asks applications to avoid translucent
> overlapped content; WinGlance falls back to the existing solid pill. High
> Contrast does the same. The ordinary layered-window alpha fill and aura
> remain available in that fallback.

Hovering behavior follows the pill's *effective* layout (for `"auto"`, the
layout currently in effect — an Auto pill in the expanded layout follows the
Expanded rules, in the compact layout the Compact rules):

- **Expanded layout, `dismiss_on_hover = true`** — hovering arms the
  dismissal: the remaining time is capped at 500 ms. Leaving before the
  debounced hover cap fires cancels that hover-only dismissal and restores the
  deadline that existed before the hover. Staying hovered still dismisses on
  the cap, and leaving never revives a deadline that had already expired.
  This is the inverse of the Compact hover-to-expand interaction: parking
  the cursor on an Expanded pill to *read* it starts the dismissal, so
  hovering means "I've seen it" — it never holds the pill open. With
  `dismiss_on_hover = false`, hovering does nothing.
- **Compact layout, `expand_compact_on_hover = true`** — the first hover of
  a showing expands the pill in place and resets the countdown to the full
  duration. The expanded state is an interaction: while the cursor stays on
  it, the countdown is deferred and the pill is never dismissed. Leaving
  collapses it back to compact and resets the countdown again. With
  `dismiss_on_hover` enabled (default), later hovers over the compact pill
  dismiss instead — the second hover dismisses (one-way 500 ms arm);
  without it, every hover re-expands and resets, and the pill leaves only
  when the countdown expires with no hover interaction.
- **Compact layout, `expand_compact_on_hover = false`** — the pill behaves
  exactly like an Expanded one: `dismiss_on_hover` applies.

## [behavior]

| Key                             | Default | Range  | Effect                                  |
|---------------------------------|---------|--------|-----------------------------------------|
| `enable_track_change`           | `true`  | bool   | Show the pill when the track changes    |
| `enable_playback_state_change`  | `true`  | bool   | Show a small state pill on play/pause   |
| `notifications_enabled`         | `true`  | bool   | Master switch for pill notifications; mirrors the tray "Toggle notifications" item and is persisted so the toggle survives a restart |
| `metrolist_cover_fallback`      | `false` | bool   | Explicit opt-in for the Metrolist album-cover fallback. Off by default; toggle `Metrolist cover fallback` in Settings (persisted and applied live), or edit `config.toml` and restart. See "Metrolist cover fallback and network use" below |
| `debounce_ms`                   | `200`   | 150-250 | Coalescing window for bursty SMTC events |
| `history_tooltip_dwell_ms`      | `300`   | 0-2000  | How long the cursor must rest on a history-table cell before its tooltip appears (0 = immediately) |
| `start_in_tray`                 | `true`  | bool   | Backward-compatible key retained for existing configs. The first-ever launch still opens the tracking window once for setup; later launches are silent, and `false` remains parse-compatible but no longer opens them |
| `start_on_login`                | `false` | bool   | Register a Windows startup entry to launch WinGlance at logon |
| `close_to_tray`                 | `true`  | bool   | Hide (instead of close) the window when its X is pressed |
| `media_sources`                 | `[]`    | list   | Media source apps (case-insensitive substrings) to allow; empty = all apps |
| `auto_compact_sources`          | `[]`    | list   | Apps (case-insensitive substrings) that force the Compact layout while `layout` is `"auto"`; empty = only fullscreen compacts |
| `hide_for_auto_compact_sources` | `true`  | bool   | When `layout` is `"persistent-compact"`, hide the pill while a fullscreen window or a listed `auto_compact_sources` app is the foreground window; resumes when the foreground clears |
| `pinned_source`                 | —      | string | Preferred source for the persistent pill (same matching rules as `media_sources`, single app). The pill still shows every source's events; when a pill would dismiss (idle fade) it returns to this source's last track while it is still playing. Unset = no pin. The settings picker only offers apps on the Allowed Sources list (when that list is non-empty) — a pin outside it could never fire. What the pill shows when the pinned source stops playing is described below |

### Metrolist cover fallback and network use

WinGlance is offline by default. The only network path is the opt-in
`behavior.metrolist_cover_fallback` setting, which defaults to `false`.

When enabled, a track whose SMTC source is `Metrolist` and whose media
properties carry no thumbnail triggers a cover lookup. WinGlance reads
Metrolist's local queue state read-only from
`%XDG_CONFIG_HOME%\metrolist\settings-blobs` (or
`%USERPROFILE%\.config\metrolist\settings-blobs` when `XDG_CONFIG_HOME` is
unset): `persistentPlaybackState` (capped at 4 MiB) and
`persistentPlaybackPosition` (capped at 64 KiB). It matches the track
against the queue and, if the queue entry has no local cover, issues an
outbound HTTPS GET to one of three allowlisted hosts:
`yt3.googleusercontent.com`, `lh3.googleusercontent.com`, or
`i.ytimg.com`. The request uses the Windows system proxy configuration,
the default HTTPS port only, and disables redirects. Paths are restricted
to validated ASCII segments; responses are capped at 4 MiB and must be
JPEG or PNG.

Track metadata (the matched video id or thumbnail URL, and thus the track
identity) leaves the machine in that request and reaches the third-party
image host. The fallback never logs track titles or artists in its
diagnostics. The Settings pane's `Metrolist cover fallback` row switches it
on and off live: enabling starts a lookup for a Metrolist track already on
the pill without a cover, and disabling clears any queued prefetch and
discards results still in flight. A hand edit to `config.toml` still needs a
restart. Leave it off (the default) to guarantee no outbound network traffic
from WinGlance.

**How the persistent pill behaves when the pinned source stops playing**
(mid-track, with another source active):

- **The pin pauses** (its session is still open): the pill keeps the pinned
  source's track, flips the symbol to ⏸ and freezes the progress bar, and
  rests on that paused state at idle opacity — the pin is the pill's resting
  identity, so the pill stays truthful about the pin rather than jumping to
  whatever else happens to be playing. Resuming playback flips the symbol
  back to the music note in place.
- **The pin stops for real** (its session closes): the pill shows the ⏹
  tombstone for the normal duration, then settles on the most recent source
  that is *actually still playing* — the pill keeps its persistent promise
  instead of going dark while other media is audible. Only when nothing else
  is playing does the pill collapse into the usual full hide.
- **The pin stops while the pill is showing another source**: nothing
  changes — the pin's terminal stop never disturbs the content on screen;
  the pill only ever *returns* to the pin when it is playing.

Re-enabling notifications (the tray toggle) restores the pill through a
fixed priority, most desirable first:

1. **The pinned source, while it is actually playing** — its most recent
   cached track, shown immediately instead of whatever was last shown when
   notifications were disabled. The track cache stays live while
   notifications are off — a song change on the pinned source during the
   disabled gap is still recorded — so the restore shows the *current*
   track, not the one from before the disable.
2. **The most recent cached track that is actually playing** (any source) —
   a paused/stopped/unknown pin is never restored; the pill falls through to
   the newest live source instead, so re-enabling surfaces a song change
   that happened during the disabled gap rather than stale pre-disable
   content. This step applies with no pin configured too.
3. **The pre-disable hold** — the pill content that was held when
   notifications were turned off (e.g. the persistent-compact auto-hide
   snapshot).
4. **The pre-disable last-shown track** — the final fallback when nothing
   above is available.

If every step is empty, the worker's ~2 s re-emit surfaces the current
playing track through the normal event path.

## [appearance]

| Key                | Default       | Range    | Effect                                  |
|--------------------|---------------|----------|-----------------------------------------|
| `background_color` | `[18, 20, 28, 235]` | RGBA 0–255 | Solid-mode dark-slate pill background (alpha 235 ≈ 92%). With Composition glass active, its RGB still supplies the restrained palette-aware material tint but the GDI foreground body alpha is capped to a faint wash so the live blur stays visible |
| `text_color`       | `[255, 255, 255, 255]` | RGBA 0–255 | Stored title/state color; the Activity title is rendered with the minimum lightening needed for 4.5:1 contrast on its black surface |
| `accent_color`     | `[240, 110, 155, 255]` | RGBA 0–255 | Playback symbols, music note, album-art rim; aura fallback when the artwork palette has no vibrant color |
| `corner_radius`    | `26.0`     | 4–48    | Corner rounding in logical pixels       |
| `compact_corner_radius` | `12.0` | 4–48    | Corner rounding of the Compact layout, in logical pixels (independent of `corner_radius`; see below) |
| `padding`          | `15.0`      | 4–32    | Gap between pill edge and content       |
| `art_size`         | `48`       | 24–96   | Album-art tile height (pill height is derived from this); the width follows the cover's aspect ratio within fixed bounds, so a 1:1 cover stays square |
| `font_size_title`  | `16.0`     | 8–32    | Track title font size                   |
| `font_size_artist` | `13.0`     | 8–28    | Artist (or source app) font size        |

Colors are `[R, G, B, A]` with 0–255 components. The alpha channel is used
for compositing; the default (235, ~92%) keeps the pill near-opaque while
letting a hint of the backdrop through. Text, album art and symbols stay
fully opaque regardless of the body alpha.

`compact_corner_radius` rounds the Compact layout independently of
`corner_radius` (which keeps controlling Expanded). The default of `12.0`
makes the slim Compact pill a moderately rounded media card rather than a
capsule; values near `6.0` read as a nearly square rectangle. Setting both
keys to the same value makes the layouts look alike — e.g. both `26.0` —
though on the shorter Compact pill a high radius visually approaches a
capsule (the render clamps it to half the smaller pill dimension). Both
radii use the same DPI scaling, aura, fill, border and clipping pipeline —
only the corner amount differs.

## Per-track theming (not configurable)

Beyond these knobs the pill derives its look from the playing track:

- **Palette** — two vibrant colors extracted from the album art (from the
  worker's decoded buffer, computed once per cover in the UI thread): a
  4-bit-per-channel histogram, filtered through
  a four-tier guard chain — vibrant scoring, strict guard (saturation ≥ 0.25,
  luminance 0.20–0.85), a relaxed fallback for dark covers (S ≥ 0.10,
  L ≥ 0.10),   and a monochrome tier for B&W and high-key covers (any pixel with Y ≥ 0.18)
  — so moody portraits and bright white covers get their own tint
  instead of the accent default. The primary recolors the playback
  symbols, the clock icon and the music note; a muted variant tints the
  artist and source-app rows; and the pill fill itself is tinted toward
  the primary at 16% weight, so the background picks up a hint of the
  cover's hue. When the artwork yields no qualifying color, the accent
  above is used.
- **Aura** — a soft C₁→C₂ glow around the pill boundary, brighter on the left
  where the art sits, fading exponentially over a ~6 px outer halo. With
  Composition glass active, a separate ~20 px inner palette bleed peaks at
  alpha 58 (~22.7%) on the boundary and fades into the glass, leaving the
  center/backdrop blur largely untouched. During active playback, the outer
  comet also adds a visible moving inner boost under the same arc (peak alpha
  88), so its light appears to continue through the glass. Aura intensity,
  inner-bleed strength, and the inner-comet boost are currently hardcoded, not
  in the config.
- **Edge highlight** — a subtle white stroke along the pill's own boundary,
  brighter at the top-left than the bottom-right, so the pill reads as a
  physical cut edge. Not configurable.
- **App icon** — the source app's icon (from its AUMID) renders next to the
  source-app name.
- **Album-art rim** — an accent stroke around the art square that scales
  optically with the cover: about 1.0 logical px in Compact and 1.5 px in
  Expanded, interpolating continuously with the artwork size during the
  Compact ↔ Expanded morph.
- **Content type** — the type SMTC reports for the session (music, video,
  image) does two things, with no config knob:
  - Track-change pills from sources that report `Video` swap the music note
    for a video-player glyph. State pills (play/pause/stop) never change.
  - `Image` content (slideshows, photo apps) is suppressed entirely: no
    track or state pill fires while the image session is current. The
    worker logs one `pill suppressed | reason=image-content` line per
    transition.

## Logging

Logging has no configuration. A single `log-Live.log` file in
`<data_dir>\logs` captures the current run; it is truncated at startup and
capped at 1 MiB during the run (a churn-heavy session cannot grow the file
without bound). The in-app **Restart app** action is the exception: it
preserves the previous session's lines and appends a restart boundary, so a
reloaded run stays diagnosable.

## [main window] and the system tray

WinGlance keeps a maximized tracking window alongside the WinGlance pill. The window shows
the current activity (art, state, title/artist/album) and the per-session history;
it is opened from the tray icon (single click, double-click, or the **Open WinGlance**
menu item). The first-ever launch — the run that creates `config.toml` — opens
the tracking window once so the user can review Settings. Every later launch,
logon startup, and the Settings **Restart app** action create it hidden. The
legacy `start_in_tray` key remains readable for backward compatibility, but
`false` is normalized to the effective silent policy and no longer opens later
launches. After first-run setup, tray interaction is the explicit way to raise
the tracking window.

The tray menu mirrors the `[behavior]` toggles in real time:

- **Open WinGlance** — restore the tracking window.
- **Preview Notification** — show a sample pill.
- **Toggle notifications** — enable/disable SMTC track-change + state-change events.
- **Start with Windows** — write/remove the `%APPDATA%\...\Run` registry entry.
- **Close window to tray** — on-off (mirrors `close_to_tray`).
- **Monitor** — which display the pill is placed on (Active window, Primary, or
  a numbered Display).
- **Duration** — 2 s / 3 s / 5 s / 10 s, or **Custom…** for an arbitrary
  value (the chosen duration applies immediately). When the system "show
  notifications for" preference exceeds the selection, a grayed
  `Currently applied: 5s (system)` line shows the effective value.
- **Layout** — Expanded / Compact / Auto / **Persistent Compact** (mirrors
  `overlay.layout`; Persistent Compact keeps the pill on screen in the
  Compact layout, fading to idle instead of collapsing).
  Pill placement — the edge anchor, the custom coordinates, and the per-layout
  Compact position — is edited in the **Settings** pane, not the tray: the
  **Position** row offers edge anchors and **Adjust position…** opens the drag
  sample; the **Compact Position follows Expanded Position** toggle sets the
  `compact_position_separate` polarity (ON = follow).
- **Quit** — stop the process and remove the tray icon.

## Compact WinGlance defaults

The shipped `[overlay]`/`[appearance]` defaults (`config.rs`:
`OverlayConfig::default`/`AppearanceConfig::default`) produce a slim card-sized
pill:

- **Width** is capped at `max_width` (340 logical px). The compact body is one
  title row wide — art tile + title viewport (half `max_width`, floored at 180)
  + app icon + playback symbol + padding — so the pill never exceeds `max_width`
  and a long title marquees in place rather than truncating.
- **Height** is one title row (`font_size_title` × `ROW_HEIGHT`, 16 × 1.35 ≈ 22
  px) plus padding top and bottom (15 px each) — about 52 px at the shipped
  defaults. (The 48 px `art_size` tile clamps to the row-band height on the
  default font, so the art does not set the compact height.)
- **Anchor** `vertical = top`, `horizontal = center`, `margin = 8`, on the
  `monitor` display (`active-window` by default). With
  `compact_position_separate = false`, Compact tracks the live Expanded
  placement; enabling separation copies the current Expanded position in and
  lets the compact anchor diverge.
- **Visuals**: rounded rect at `compact_corner_radius` (12 px). In the
  default solid mode it is filled with `background_color`
  (`[0x12, 0x14, 0x1C]`, alpha 235 ≈ 92 % opaque). With
  `glass_effect = true` on supported Windows 11 systems, the body instead
  exposes a full live Composition backdrop blur under a restrained tint and
  faint GDI wash. In both modes the palette aura ring lives in the DIB margin
  outside the body (cover primary/secondary hues, falling back to the hardcoded
  pink `accent_color` `[240, 110, 155]`) with a white
  top-left→bottom-right directional edge highlight. Artwork and text stay
  sharp above the material.

All of these can be widened or recolored here.
