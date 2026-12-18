# WinGlance

A passive, always-on-top media overlay for Windows 10/11. When the track or
playback state changes, WinGlance shows a small rounded pill with the album art,
a palette-tinted glow, and the app that's playing — without ever stealing
focus. Built for gaming and fullscreen use: it never interrupts and never needs
interaction. Click-through is optional and off by default; see below.

## Features

- **Track and playback pills** — a full notification on track change (art,
  title, artist, duration, album, source app) and a compact state pill on
  play/pause/stop, with a music note on new tracks and ▶/‖/■ on state
  changes.
- **Per-track theming** — two vibrant colors are extracted from the album art
  and drive the accent symbols, the artist/source text tint, the album-art
  rim, a subtle tint in the pill fill, and a soft C₁→C₂ **aura glow** around
  the pill, brighter on the album-art side. A directional edge highlight
  traces the pill's boundary. No palette in the artwork? Falls back to the
  configured accent.
- **Source-app icons** — the app's icon (from its Windows AUMID) renders
  next to the source name.
- **Completely passive** — `WS_EX_NOACTIVATE`: no focus steal, no Alt-Tab
  entry, no click actions. Click-through is a setting (`overlay.click_through`,
  off by default): when enabled, the pill is a layered `WS_EX_TRANSPARENT`
  window so clicks pass straight through to your game; when disabled, clicks
  over the pill do nothing and do not reach the app behind it.
- **Hover interaction** — hover a compact pill and it expands in place so
  you can read it (a second hover dismisses it); hover an expanded pill and
  it dismisses within 500 ms instead of waiting out its full duration. Leave
  before that hover cap fires and the original remaining lifetime is restored.
  Queueing a newer notification caps the current pill at 500 ms the same
  way. Both behaviors are tunable in the Settings pane.
- **Marquee titles** — long titles scroll only when they actually overflow
  the visible band, then stop when shown.
- **Placement** — anchor to any of six screen edges with a configurable
  margin, or drag to a custom spot with the built-in positioner.
- **Persistent Compact layout** — unlike the transient Expanded, Compact, and
  Auto layouts, Persistent Compact keeps a compact status pill present between
  notifications. While media is active it settles to the current source at idle
  opacity; with no active media it shows the passive `No media playing` status,
  or `Notifications paused` when notifications are disabled.
- **Preferred source (pin)** — with a pin set, the persistent pill returns
  to that app's current track whenever it would fade out, while that source
  is actually playing; a paused/stopped pin is never resurrected, and with
  no pin the pill settles on the most recent source that is still playing.
- **Bounded progress bar** — when the playing app reports timeline position
  via SMTC, a thin accent bar along the pill's bottom edge advances with
  playback, freezes while paused, and re-bases on a seek.
- **Accessible** — the pill exposes the current track as an accessible name
  (UI Automation), and the tracking window's Settings pane is
  keyboard-navigable and exposes a full UIA provider.
- **Small footprint** — raw Win32 + GDI for the foreground, with an optional
  Windows Composition glass layer; no bundled UI framework or webview. Five
  isolated threads: SMTC worker, supervisor watchdog, event forwarder, icon
  worker, and the UI thread; the pill repaints only while
  animating or scrolling — and while media plays, the aura comet sweep keeps
  the tick loop alive at a reduced ~15 Hz cadence for its duration.

## Getting started

Download `WinGlance.exe` from the latest [release](../../releases) and run it.
The first-ever launch opens the tracking window once so you can review and adjust
Settings. After that, normal launches, logon startup, and Settings-triggered
restarts stay silent in the tray. Open the tracking window again by clicking (or
double-clicking) the tray icon. It shows the current activity and a per-source
history on the **Now Playing** pane, plus a **Settings** pane mirroring the tray
menu (notifications, duration, start-on-login, close-to-tray, allowed apps,
layout, position, monitor, preferred source, logs).

Expanded, Compact, and Auto are transient notification layouts: when their
current notification settles and there is nothing else to show, the overlay
hides. Persistent Compact is the always-present status layout. In that mode,
no active media renders the passive **No media playing** card, and disabling
notifications changes the same passive card to **Notifications paused** instead
of incorrectly claiming that media stopped. The passive card has no dismiss
deadline, progress movement, comet, marquee, or hover action, so it does not
continuously rerender. Explicit fullscreen/listed-foreground suppression can
still hide Persistent Compact when configured; the correct status/content is
restored when that suppression clears.

### Tray menu

- **Open WinGlance** — the tracking window (current activity + history list)
- **Preview Notification** — show a sample pill
- **Toggle notifications** — enable/disable pills
- **Start with Windows** — launch at logon
- **Close window to tray** — hide instead of quit when the window is closed
- **Monitor** — place the pill on the active window's display, the primary
  display, or a numbered display
- **Duration** — 2 / 3 / 5 / 10 seconds, or a custom value via **Custom…**
- **Layout** — Expanded / Compact / Auto / Persistent Compact
- **Quit**

  Placement (edge anchor, custom coordinates) is not in the tray; it is edited in
  the **Settings** pane's **Position** row, which opens the drag sample.

## Configuration

Config lives at `%APPDATA%\WinGlance\WinGlance\data\config.toml` (created on first
run; see [`config.example.toml`](config.example.toml)). It controls pill
duration/animation, edge anchor and margin, which source apps notify, the
optional Windows 11 Composition glass material, and the appearance: background,
accent color, corner radius, padding, art size and fonts. Hand-edits apply after
a restart; tray-menu changes apply immediately.
See [`docs/configuration.md`](docs/configuration.md) for the full reference.

Logs: `%APPDATA%\WinGlance\WinGlance\data\logs\log-Live.log` (current run, truncated
at startup and capped at 1 MiB during a run) — useful for answering "why
did/didn't a notification fire".

## Building from source

Requires the stable MSVC Rust toolchain (or use the CI/release builds):

```powershell
.\create_exe.ps1 -Release -Start
```

The script format-checks, lints, tests, builds an optimized `WinGlance.exe`,
runs `cargo-audit`/`cargo-deny`, stops any running instance, and relaunches
it into the tray. Flags: `-NoRestart` (don't relaunch), `-SkipAudit` (fast
loop), `-NoThrottle` / `-Jobs N` (parallelism). `-FreshInstall` is an explicit,
destructive developer-only first-run simulation: it removes WinGlance's app-data
tree before the build and is never a normal runtime, CI, or release path. Direct
checks: `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`,
`cargo test --locked`, `cargo build --release --locked`.

## How it works

- `src/smtc.rs` — the SMTC worker thread: subscribes to every session,
  reads metadata/artwork, extracts app icons, and deduplicates (content
  diff, session-recreation, churn cool-down, artwork-change time-gate).
  Async reads are time-bounded, and a source whose session hangs a read is
  excluded from tracking for a cool-down window instead of stalling the
  worker.
- `src/overlay/` — the raw Win32 layered pill, split into `mod` (state,
  tick, window glue), `morph` (springs, hover decisions, geometry),
  `render` (frame composition, text, vector primitives), `backdrop`
  (optional Windows Composition glass), `frame_clock` (animation timer
  posting), and `fullscreen` (display enumeration and fullscreen detection):
  expand/light/collapse animation, palette + aura
  rendering, vector glyphs, marquee rows, hover expand/dismiss, the
  persistent-compact idle rest, and the progress bar.
- `src/accessibility.rs` — the UI Automation providers: the pill's read-only
  name provider, the Settings-pane fragment provider, and the picker
  provider.
- `src/metrolist_cover.rs` — optional Metrolist album-cover fallback. Off by
  default (`behavior.metrolist_cover_fallback`, toggled live in Settings or
  enabled in `config.toml`); when explicitly enabled it
  reads Metrolist's local queue state read-only and, only for a Metrolist
  track without a published thumbnail, performs an HTTPS GET to one of three
  allowlisted image hosts. See
  [`docs/configuration.md`](docs/configuration.md#metrolist-cover-fallback-and-network-use).
- `src/palette.rs` / `src/icon.rs` — the color quantizer and the shell icon
  extraction.
- `src/main_window.rs` — tracking window, tray icon/menu, history, the
  Settings pane (keyboard-navigable, UIA-provided).
- `src/process_picker.rs` — the owner-drawn popups (allowed apps,
  auto-compact apps, and the single-select pinned-source picker).
- `src/winapi.rs` / `src/winutil.rs` — a version-stable facade over the raw
  Win32 calls plus shared helpers (window-state boxes, NUL-terminated wide
  copies).
- `src/localtime.rs` / `src/logging.rs` — local timestamps and the bounded
  live/crash log writers.
- `src/positioner.rs` — the drag-to-place sample window.

The foreground overlay is a layered window rendered with GDI and
`UpdateLayeredWindow`. With `overlay.click_through` enabled it also carries
layered `WS_EX_TRANSPARENT`, so mouse input passes to the window underneath;
when disabled (the default) it keeps mouse input over its bounds. When
`overlay.glass_effect` is enabled and supported,
a non-activating Windows Composition companion HWND sits directly behind the
pill body and supplies live desktop Backdrop Gaussian blur plus a restrained tint;
the GDI foreground keeps artwork, text, progress, edge light, aura and comet
sharp. The palette aura remains visible outside the glass clip and, while glass
is active, a shallow palette glow also washes inward from the rounded edge so
the material reads as illuminated rather than uniformly tinted. During active
playback, the orbiting comet lightly boosts that same inner band under its
current arc, making the moving outer light appear to pass through the glass.
Unsupported or
accessibility-restricted systems fail closed to the existing solid pill. The
`image` crate only decodes the SMTC artwork. Events cross the worker/UI
boundary through a channel. See
[`docs/architecture.md`](docs/architecture.md) for the threading model,
rendering pipeline and dedup design.

## CI and releases

`ci.yml` runs the Windows format/lint/test/release-build/audit/deny gate plus a
pinned Rust static-metrics and unused-dependency gate on pushes to
`main`/`checkpoint`/`dev` and on pull requests. Cyclomatic/cognitive complexity below
22 and Halstead difficulty below 80 are the project targets. Historical
platform-boundary functions that already exceed a target are grandfathered by a
monotonic ratchet: CI rejects new/worsened overages instead of forcing risky
metric-only rewrites. Release mutation testing likewise requires zero surviving
viable mutants in the explicitly documented deterministic audit/remediation
core, not an unsubstantiated repository-wide claim. Metrics that cannot be
measured credibly (for example CRAP without trustworthy function-level coverage
mapping) are not fabricated. See `docs/quality.md` for the exact policy.

## License

MIT OR Apache-2.0.
