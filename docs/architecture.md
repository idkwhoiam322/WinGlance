# Architecture

WinGlance is a Rust media overlay for Windows. It watches the System Media
Transport Controls (SMTC) and shows a small, click-through "WinGlance" pill near
the top of the screen when the track or the playback state changes.

## Design principles

- **No UI framework.** The overlay is a raw Win32 layered window rendered with
  GDI. No `winit`, no `tiny-skia`, no `tokio`. This keeps the dependency tree
  small and the binary lean.
- **Five isolated threads.** The SMTC worker runs all COM/WinRT work (session
  reads, artwork bytes, image decode); a supervisor thread watches and
  restarts it; the event forwarder drains the event channel into the two
  window queues; a bounded icon worker performs the shell calls for app
  icons; the UI thread runs every Win32 window with a classic `GetMessageW`
  loop. They communicate only through `mpsc` channels and `PostMessageW`.
- **Two windows, two queues.** There is a borderless "WinGlance" pill overlay window
  and a maximized "tracking" window; both register a `MEDIA_EVENT_MSG` handler.
  A single forwarder thread drains the SMTC `mpsc` receiver into two window-owned
  queues (`Arc<Mutex<VecDeque<Arc<MediaEvent>>>>`, one per window — the transport
  `Arc` is recovered into an owned event on drain) and pokes **both**
  windows with `PostMessageW`, so each can render from the same event stream
  without owning SMTC. Two queues are required: a single shared queue would let
  one window's drain consume events the other still needs — each window owns and
  drains its own copy.
- **Passive pill.** The overlay never takes focus, never appears in
  Alt-Tab, never intercepts mouse clicks, and stays on top of the active
  monitor's work area.
- **Config over code.** All visual and behavioral knobs live in
  `config.toml`, clamped to safe ranges by `Config::normalize()`.

## Overlay

The overlay owns one local passive status state that is deliberately **not** a `MediaEvent`, but that state is presented only by `PersistentCompact`. Expanded, Compact, and Auto are transient notification layouts and return to `Hidden` after their last notification settles. In Persistent Compact, startup/no-media renders a compact `No media playing` card; when notifications are disabled (or both notification event types are disabled) the same card reads `Notifications paused` instead. The passive status has no dismiss deadline, progress animation, comet, marquee, or hover action. Real SMTC events replace it immediately, and the correct passive/media state is restored after any configured fullscreen/listed-foreground suppression clears. Keeping this state local prevents synthetic status from entering history, deduplication, source-ledger, or worker transport semantics.


## Threading model

```
supervisor thread                        UI thread (message loop)
─────────────────────                    ─────────────────────────
watchdog on the worker                   RegisterClassExW x2
heartbeat; restarts a                    create_window x2 (pill + main)
stalled/exited worker with               install tray icon (main window)
backoff (max 5 failures,                 GetMessageW loop
then one WorkerFailed on the
status channel)                          ┌────────────────────────────┐
                                         │                           │
SMTC worker thread               events  │        forwarder thread    │
─────────────────────  ──────────────────┘───►      ─────────────────│
CoInitializeEx(MTA)   bounded mpsc channel            drain → main queue │
SystemMediaTransportControls  (cap 1024)              drain → overlay queue│
  ├─ GetCurrentSession()                              PostMessageW(MEDIA_EVENT_MSG) to BOTH
  ├─ get_playback_info()                              PostMessageW(TOGGLE_MSG) to overlay only
  ├─ subscribe PlaybackInfoChanged                    relay WorkerFailed (status channel)
  ├─ subscribe MediaPropertiesChanged
  │
  │  MEDIA_EVENT_MSG → receive_events()  (pill + main)
  │  WM_TIMER (debounce) → flush_pending()  (pill)
  │  TIMER_ANIMATION_MSG (frame clock) → tick() → render()  (pill)
  │  TOGGLE_MSG → toggle_enabled()         (pill, from tray menu)

icon worker thread
──────────────────
bounded 16-job queue, COM initialized
once per worker lifetime, 1.5 s per-job
timeout, circuit breaker (fail-fast
after one hung shell call)
```

- The SMTC worker owns its WinRT session state for its lifetime and initializes
  COM as MTA. App-controlled async reads are time-bounded; synchronous
  `GetPlaybackInfo` is executed on a reusable isolated COM helper so a wedged
  source cannot pin the worker heartbeat indefinitely.
- The supervisor watches a shared worker heartbeat. A worker that stalls
  (30 s without a beat) or exits is restarted with an increasing backoff
  (5 s → 60 s); a worker that runs for two minutes resets the failure
  counter. After five consecutive failures of any kind — spawn, exit, or
  stall — the supervisor stops restarting, logs, and sends one `WorkerFailed`
  event (history row + tray note): media notifications will not resume until
  the app restarts. A hung worker is never forcibly terminated or joined while
  blocked in COM. Every abandoned worker is charged to a process-lifetime
  `MAX_LEAKED_WORKERS` budget that never resets; once exhausted, SMTC remains
  degraded until WinGlance restarts.
- The event forwarder is a thin thread that drains the bounded event channel
  into the two window queues and pokes the UI thread with `PostMessageW`. It
  exists so the UI thread stays responsive even if several SMTC callbacks
  fire at once. It also relays the supervisor's one-shot `WorkerFailed` from
  a dedicated unbounded status channel, so that report can never be dropped
  by an overloaded event channel. Each window queue is bounded (cap 256,
  newest wins); a failed wake post clears and accounts the affected queue
  instead of stranding events in it. Between the worker and the channel sits
  a retry mailbox (cap 256): an event that cannot enqueue (channel full)
  waits there and is re-pushed on the next emit, superseding an older event
  with the same coalesce key so the newest authoritative state wins. The
  worker also budgets the artwork bytes in flight across channel + mailbox
  (`MAX_IN_FLIGHT_ARTWORK_BYTES` = 64 MiB). The charge belongs to the shared
  artwork-lifetime token and is released only when the final artwork-bearing
  clone drops; a cover that would exceed the budget is stripped from the event
  (metadata kept, pill renders a placeholder), and the first such drop per
  app run emits a one-shot `ArtworkBudgetExceeded` that the main window
  surfaces as a tray note, so the user learns the UI fell behind instead of
  covers silently vanishing.
- The UI thread owns all Win32 windows, the queues, and GDI surfaces. The
  SMTC worker performs the metadata + artwork reads and the fixed-size
  artwork *decode* (into a fixed `ARTWORK_DECODE`² = 256² premultiplied
  BGRA buffer, once per unique cover; the cover is contained and centered in
  that square with transparent bars, and its own size travels alongside so the
  pill can draw an aspect-preserving tile). App-icon extraction runs on the
  separate icon worker (see above). A hung shell extension cannot stall it
  indefinitely: the worker waits at most `ICON_EXTRACT_TIMEOUT` (1.5 s) per
  new source's extraction before giving up and continuing without the icon. The UI thread only converts that buffer to RGBA in
  `ensure_art` (~0.1 ms, cached for the animation frames); the palette is
  derived from that same converted buffer, so no separate full-resolution
  decode is ever needed.

## Single instance and restart handoff

WinGlance allows exactly one running instance per session. Startup
(`acquire_singleton`, `src/main.rs`) creates the session-scoped named mutex
`WinGlanceSingleInstance` with initial ownership; `ERROR_ALREADY_EXISTS` is
resolved by a zero-timeout wait — `WAIT_OBJECT_0` takes ownership,
`WAIT_ABANDONED` (a crashed predecessor) is taken over so a dead instance
never blocks the next launch, `WAIT_TIMEOUT` (a live duplicate) exits
fail-closed before touching log or config, and `WAIT_FAILED` exits with an
annotated error. The mutex is held for the whole process lifetime by
`SingletonGuard`. The name is deliberately session-scoped (no `Global\`
prefix), so separate sessions get independent namespaces.

The in-app "Restart app" handoff (`relaunch_self`) spawns
`WinGlance.exe --reload-config --winglance-restart-nonce {nonce}`, where the
nonce is a fresh 128-bit random hex value (`BCryptGenRandom`) naming an
auto-reset ready event the child can open; a handoff whose event name already
exists is refused, since only the spawned successor could know it.
The child signals ready *before* waiting on the mutex; on the signal the old
process releases the mutex and exits (10 s ready timeout), and the child
takes ownership (15 s wait, `WAIT_ABANDONED` accepted — covering the old
process dying mid-handoff). A spawn failure or ready timeout leaves the old
instance fully intact; a failed handoff never leaves the app unprotected.

Same-session name squatting is a diagnosed availability issue, not a
security boundary: a duplicate launch whose wait times out probes for a live
`WinGlance.exe` (Toolhelp snapshot, own pid excluded, retried 3×) and
reports a suspected squatted name to `crash.log` (`report_suspected_squat`)
instead of exiting silently. Fail-open on a squatted mutex and a `Global\`
namespace are deliberately rejected — two instances would truncate each
other's live log and race on `config.toml`. The `is_our_instance`
classification (casing, NUL padding, own-pid exclusion) is pinned by unit
tests in `src/main.rs`; the live handoff itself is not exercised by the test
suite.

## SMTC session selection

SMTC surfaces one "current session" and a list of sessions. The worker
subscribes to **every** open session's `MediaPropertiesChanged` and
`PlaybackInfoChanged` (tracked in a `HashMap`), so changes in background
sessions are never missed — the native media widget does the same. There is no
"current session" concept on the worker side: each `(source_app, session_key)`
is tracked independently with its own `LogicalState` (title, artist, album,
artwork presence, source, duration, track numbers, genre, playback state).

A fresh read is merged into the stored `LogicalState` and diffed against it:

- Fields that actually changed are emitted (`TrackChanged` when a displayed
  content field differs, `PlaybackStateChanged` when playback differs).
- `Stopped` is a normal diffable `playback` value — it produces a pill like any
  other real transition. `Closed` does not go through the diff path at all: it
  triggers immediate eviction of the `(source_app, session_key)` entry, and a
  session that disappears from the session list is evicted at the next re-sync.
- Empty fields inherit from the stored state while the title/artist identity is
  unchanged (SMTC fills metadata progressively); a new identity starts fresh.
- Artwork presence is diffed separately: a late-arriving cover re-emits the
  track (the pill refreshes in place), a disappearing one is stored silently —
  absence is already shown as a placeholder.
- A same-media identity (`TrackInfo::same_media`: source + title + artist +
  artwork identity) drives the overlay's update-vs-new-pill decision: the same
  song with a genuinely different cover queues a fresh pill; missing art on
  either side is tolerated so a late thumbnail updates in place.
- A cover whose *bytes* differ from the last emit forces a re-emit only after
  `ARTWORK_CHANGE_MIN_INTERVAL` (3 s) — SMTC re-reads the thumbnail within a
  second and can return different bytes for the same cover, which would
  otherwise duplicate every pill.
- Events for one session arriving within the debounce window are coalesced:
  the key is marked dirty and read exactly once per window.

Two sources with identical content both notify independently; no cross-source
matching or suppression happens.

The subscribed set is bounded: the worker never tracks more than
`MAX_TRACKED_SESSIONS` sessions across `MAX_TRACKED_SOURCES` sources. Each
re-sync builds a priority-ordered candidate list — the current session first,
then the surviving subscriptions in snapshot order, then genuinely new
sessions truncated at the session cap — via the pure `prioritize_sessions`
function, so overflow candidates are never enumerated past the cap and never
subscribed (the same ordering contract the admission tests pin). A source
that keeps recreating content-free sessions (the churn signature) is charged
per content-free first read and, past the threshold, excluded from emitting
and evicted for a cool-down window. The same exclusion map also serves the
wedged-read path: every app-controlled async read
(`TryGetMediaPropertiesAsync`, `OpenReadAsync`, `ReadAsync`) is
**time-bounded** (`READ_ASYNC_TIMEOUT`, 10 s — under the 30 s stall
threshold), and a session that does not answer within the bound excludes its
source from tracking and emitting for the cool-down window. One hostile app
can therefore cost at most a single 10 s hiccup plus its own exclusion —
it can never hang the worker into a supervisor stall that burns the global
restart budget for every source.

Artwork is a stream that lags the text fields: a transition read can pair a
NEW track identity with the PREVIOUS track's thumbnail bytes (SMTC updates
the thumbnail stream after the text). The byte-equal cross-identity cover is
dropped and the emit deferred (`track emit deferred | reason=stale-art-drop`);
a budget-bounded retry (~2 s) re-reads the thumbnail, and an artwork-timeout
force shows the pill with a placeholder if the stream never recovers — the
pill always eventually shows something, but never a wrong cover on a new
track.

## Event pipeline and debounce

`MediaPropertiesChanged` / `PlaybackInfoChanged` fire frequently, sometimes
multiple times per second for a single visual change. The worker:

1. Marks the session key dirty and schedules a flush 150–250 ms later (clamped
   by config), so a burst of events for one session collapses into one read.
2. At the flush, reads each dirty key once, merges the read into the stored
   state, and emits one event per changed field.
3. A `SessionsChanged`/`CurrentSessionChanged` burst is debounced the same
   way: one subscription re-sync per burst.
4. A 2-second periodic safety net re-syncs subscriptions and re-reads every
   subscribed session (metadata only — except a bounded thumbnail re-read
   for sessions still missing artwork) so a missed event still surfaces; the
   same read reports what is already playing at startup.

The overlay holds a small pending queue (cap 4): while a pill is on screen the
next notification waits for the current one to collapse, so simultaneous
events from different sources show one after another instead of clobbering
each other. At the cap, the oldest *unshown* queued event is dropped in favor
of the incoming one; the pill on screen is never pulled.

A Stopped session keeps its stored content, so a state pill after a stop still
shows the last track.

**Source retirement and succession.** When a source settles — its last session
disappears from the list (the worker emits `SourceGone`) or it is removed from
the allow-list / evicted as churning — the overlay retires it: its content is
removed from the pill, the persistent-compact resume hold, the settings sample
pill, and any queued notification (a queued event from a source that settled
before its turn is dropped by the queue's SourceGone pre-gate, never shown).
If the retiring source's content was on the pill, the overlay may swap it: the
successor is the most recent cached track of a source whose last known
playback state is **Playing**, chosen from a per-source playback-state ledger
(fed by `TrackChanged` snapshots and `PlaybackStateChanged` events — updated
even while notifications are disabled, capped at 64 entries, evicting Stopped
entries first). Paused, stopped, or unknown sources never qualify: a settle
with nothing actually playing hides the pill instead of announcing stale
"now playing" content, and a live source re-shows the pill on its own next
event. The track cache itself is cap-bounded (8 entries, text plus one
decoded cover each) with indefinite retention — a playing source's track is
never evicted by time, only by newer inserts.

## Hostile-input hardening

SMTC is a public API: any local process, a crafted media file played by any
SMTC-aware player, or any web page can feed arbitrary metadata, artwork and
timeline values into the pill. All hardening sits at the worker boundary
(`smtc.rs`) or in the worker's outbound queues; the UI thread only ever
receives sanitized, bounded payloads:

- **Metadata strings** — `cap_meta` is the single choke point every displayed
  and logged field passes through (including the AUMID-derived source label):
  it strips C0 control characters (0x00–0x1F), DEL + C1 (0x7F–0x9F), bidi
  overrides (0x202A–0x202E, 0x2066–0x2069) and Zl/Zp line separators
  (0x2028–0x2029), trims, and caps at `MAX_META_CHARS` = 256. Raw values
  reach logs only through Debug-escaping `log_preview`. Fuzz-pinned
  (`cap_meta_never_emits_hostile_characters_or_grows_the_input`,
  `hostile_identity_fuzz`,
  `log_lines_cannot_be_injected_through_hostile_metadata`).
- **Artwork** — `read_thumbnail` caps the stream at `MAX_THUMBNAIL_BYTES` =
  4 MiB *before* creating the buffer; `decode_limited` caps dimensions at
  2048×2048; decoding runs on the worker only, once per emitted track, into a
  fixed 256×256 premultiplied buffer the UI thread converts but never
  re-decodes. Retained covers are bounded by `MAX_RETAINED_ARTWORK_BYTES` =
  64 MiB with eviction; in-flight queued covers by
  `MAX_IN_FLIGHT_ARTWORK_BYTES` = 64 MiB across the channel + retry mailbox
  (see the event-forwarder note in *Threading model*).
- **Timeline values** — `normalize_timeline` rejects non-finite values,
  clamps position to `0..=duration` and rate to `0.0..=16.0`; the overlay
  clamps again before drawing.
- **Session churn** — admission caps (`MAX_TRACKED_SESSIONS` = 64,
  `MAX_TRACKED_SOURCES` = 32) with priority ordering; a source recreating
  content-free sessions is excluded and evicted for a cool-down window.
  **Wedged async reads** — the same exclusion map covers a source whose
  session hangs an async read past `READ_ASYNC_TIMEOUT` (10 s): the read is
  abandoned with a distinct timeout marker (never retried against the wedged
  stream) and the source is excluded, so a hostile app cannot stall the
  worker into the global restart budget. The residual is the synchronous COM
  calls (`GetPlaybackInfo`, `GetTimelineProperties`, `GetSessions`), which
  cannot be timed out and still route through the supervisor restart + cap.
- **Hangs** — the supervisor watchdog restarts a worker stalled 30 s with
  backoff (5 s → 60 s), capped at `MAX_WORKER_RESTARTS` = 5, then surfaces a
  one-shot `WorkerFailed`; a hung thread is leaked but bounded by the cap.
- **Panics and ABI crossings** — every callback that crosses an ABI boundary
  routes through `catch_callback_panic` / `guarded_wndproc` /
  `contained_winrt_event`; a contained panic degrades to a logged error.
  AUMID strings pass a strict allowlist grammar (`valid_aumid`) before any
  shell parsing-name call.
- **Rendering** — the UI thread never touches raw artwork bytes; GDI fonts
  are per-DPI with `Drop` flush, and scratch DIBs are bounded by config
  maxima.

Spoofed "now playing" content is inherent, not a defect: the pill shows
whatever SMTC claims, and the `media_sources` allow-list is the only opt-in
filter. The pill itself is fully passive (no focus, no clicks, no input).

## Rendering pipeline

Each frame keeps the sharp foreground in an in-memory
premultiplied-BGRA buffer. The optional glass body is a separate Windows
Composition surface behind that foreground:

1. `render_layered` prepares and synchronizes the optional companion HWND.
   When `overlay.glass_effect` is enabled and system preferences permit
   translucent decoration, `backdrop.rs` hosts a live `desktop Backdrop` source,
   Gaussian blur, restrained palette-aware tint and rounded clip. The companion
   excludes the aura margin, never activates or accepts input, and fails closed
   to the normal solid renderer if Composition setup/update fails.
2. `render_layered` resolves the artwork and the display palette before it
   synchronizes the glass companion, so the glass tint, the chrome cache key
   and the pixel pass all read the same palette. `draw_pixels` then converts
   the worker's decoded premultiplied-BGRA buffer once per unique cover
   (`ensure_art`, keyed by the decoded pixels), and draws the palette aura in
   the DIB margin, the body wash and directional edge highlight, album art
   with its accent glow/rim, and the vector playback glyph. In solid mode the
   body uses `background_color[3]` (default 235); while Composition glass is
   active the foreground body alpha is capped at a faint wash so it does not
   bury the live blur. The aura/comet remain in the GDI foreground outside
   the glass clip.
3. `draw_text_pixels` paints the title/artist/meta/source-app rows with GDI
   `DrawTextW` into a scratch DIB and composites them alpha-correctly; rows
   marquee-scroll only while their text overflows the visible band.
4. `UpdateLayeredWindow` with `ULW_ALPHA` composites the sharp foreground;
   the foreground and Composition companion are positioned in lockstep. Sizes,
   fonts and margins use per-monitor DPI-aware scaling from
   `GetDpiForMonitor(MDT_EFFECTIVE_DPI)` of the *target* display (see
   "Placement and resolution" below), so the first frame after a display switch
   is already scaled correctly.

The window is created with `WS_EX_LAYERED | WS_EX_TRANSPARENT |
WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`, returns `HTTRANSPARENT` from
`WM_NCHITTEST`, and is shown with `SW_SHOWNOACTIVATE`. It therefore cannot
be clicked through to, activated, or tabbed to.

Animation runs through three phases — expanding (grow + fade in), light (a
short 120 ms fade for playback-state changes), collapsing (shrink + fade out)
— on the spring model described in "Morph springs" below, driven by a frame
clock matched to the monitor's refresh rate while the pill animates or a text
line scrolls (see "Frame clock" below). The aura comet sweep keeps playing
content alive too, but at its own coarse cadence: once nothing else animates,
the clock drops to `COMET_TICK_MS` (66 ms, ~15 Hz), which cuts a playing
pill's steady-state render load to about a quarter (the period is
additionally capped by `max_tick_hz`). A fully static pill drops to a coarse
250 ms tick — the dismiss countdown and hover polling do not need frame rate
— and the pill repaints only while animating or marquee-scrolling; a static
pill does no per-frame drawing. Queueing a newer notification caps the
remaining display time at 500 ms. What hovering does to the pill is described
in "Hover behavior" below.

State changes inside an already-shown pill fade; they never jump. A content
swap on a static pill cross-dissolves the previous rendered frame into the new
one over 200 ms. A palette change (a new cover, or a state pill reusing a
track's art) fades every color consumer — aura, accent, progress bar, comet,
body tint and the glass tint — from the colors actually on screen to the new
ones over the same 200 ms, including when a palette appears or disappears
(the tint weight ramps with it). A persistent-compact pill returning from its
idle fade ramps brightness back from the alpha that was on screen. Since the
content dissolve only makes sense at a fixed frame size, a swap during an
entrance, collapse or hover leg takes a masked hard cut instead — the moving
geometry hides it and the palette still fades on its own; palette changes and
brightness restores keep their own timer while they run. Reduced-motion and
High Contrast preferences, layout/geometry changes, glass material changes,
and the Settings window stay instant.

### Frame clock

`src/overlay/frame_clock.rs` posts `TIMER_ANIMATION_MSG` from a dedicated
thread that waits on a high-resolution waitable timer
(`CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`). The previous
`CreateTimerQueueTimer` approach asked for a whole-millisecond period, which
the system timer queue services at the platform clock tick (15.625 ms by
default): a requested 16 ms period delivered 13.96–30.24 ms intervals on the
development machine, so the moving edge advanced by uneven distances and
periodically skipped a frame. Two rounding losses compounded it: 60 Hz is
16.666… ms rather than 16 ms, and the queue cannot express a sub-millisecond
period at all.

The clock keeps the period in nanoseconds, re-arms each one-shot wait against
an absolute schedule (so late wake-ups never accumulate drift), and skips
missed deadlines instead of bursting a backlog. It changes no global
timer-resolution setting and does not busy-wait. The thread only posts the
tick message; all window state stays on the UI thread. When the OS or the
thread cannot be created, `ensure_anim_timer` falls back to a plain
`SetTimer` with the same tick handler.

## Hover behavior

Hovering is polled from the tick: the pill has no mouse capture, so the
cursor is hit-tested against the rendered bounds every frame. A leave is only
trusted after the cursor has stayed away for `LEAVE_DEBOUNCE` (60 ms), so
boundary jitter cannot cancel an interaction the moment it starts; re-entering
clears the leave. What a hover does follows the pill's *effective* layout
(an Auto pill follows whichever layout is currently in effect) and the two
toggles `dismiss_on_hover` and `expand_compact_on_hover`:

- **Expanded layout** — the countdown is never held merely because the
  cursor is over the pill. With `dismiss_on_hover` (default), the first hover
  tick temporarily caps the remaining lifetime at 500 ms (`EARLY_EXIT_MS`).
  Leaving before that hover cap fires restores the deadline that existed before
  the hover; staying hovered lets the cap dismiss the pill, and leaving never
  revives a deadline that had already expired. With `dismiss_on_hover` off,
  hovering changes nothing.
- **Compact layout, `expand_compact_on_hover` (default)** — the first hover
  of a showing starts an in-place morph to the expanded layout (the pill's
  layout and position stay Compact-anchored for the whole morph) and resets
  the dismissal clock to the full configured duration. The morph-origin
  expanded state is an interaction: while the cursor stays on it, its
  countdown is deferred (`held`), so it is never dismissed mid-read, and a
  queued notification waits with it (updates route in place — `held_expanded`
  gives the event-receiving paths the same hold decision between ticks).
  Leaving — mid-morph or after the pin — runs the collapse leg back to
  compact and resets the countdown to the full duration. With
  `dismiss_on_hover` (default), later hovers over the compact pill dismiss
  instead — the second hover dismisses (one-way 500 ms arm); without it,
  every hover re-expands and resets again.
- **Compact layout, `expand_compact_on_hover` off** — the pill behaves
  exactly like an Expanded-layout one: `dismiss_on_hover` applies, no morph.

The hover decisions apply only to a fully-shown pill; hovering during the
entrance/exit animations keeps the plain Expanded-rule arming (`dismiss_on_hover`
and the layout is Expanded). A due dismissal loses to an in-flight collapse
leg (which runs to completion so it cannot snap mid-shrink) but wins over an
in-flight expand leg (the pill collapses from the plain compact shape).

## Morph springs

Every size transition — the entrance grow, the exit shrink, the in-place
hover morph — runs the same damped-oscillator model. A `Spring` is a damped
harmonic oscillator (damping ratio ζ, angular frequency ω) whose closed-form
response is evaluated at normalized leg time. `value_at` pins the endpoint:
at or past the leg end the curve is exactly 1.0, so the resting pill always
renders at the exact compact/expanded size, never a hair short. The
renderers clamp the curve into the endpoint interval, so the expand spring's
~5 % overshoot (ζ = 0.7, 2.8π) never reaches the hover morph's geometry, and
the traveling title band clamps each axis the same way, so the text can
never run past its final band and come back. The entrance is a plain grow
with the same clamp, and the collapse spring is critically damped (ζ = 1),
so the return is monotonic — it decelerates into the compact size and pins
there, with no undershoot below compact and therefore no squeeze of the
finished pill. An under-damped return would reach compact early and then
keep shrinking and recover; on the static compact bar the width is the
visible axis, so that reversal reads as a lateral wobble rather than
momentum. The collapse leg runs 4/5 of the entrance duration.

The width axis leads and the height axis chases it with `MORPH_LAG` (0.12 of
the leg): the follower evaluates the leader's curve at a delayed, compressed
local time (`(t − lag) / (1 − lag)`), so the card widens before it grows tall,
never overtakes the leader, and pins at its endpoint exactly when the leg
ends. A reversal (the cursor leaves mid-expand) does not restart the
animation: the collapse leg is the expand curve's mirror, seeded with the
exact progress and per-second velocity at the reversal moment (converted
across the two leg lengths by `reversal_seed`), so the motion continues
through the flip without a kink — the pill may travel a little farther before
turning, then settles exactly at compact. A reversal from less than
`REVERSAL_MIN_PROGRESS` (0.05) drops the morph instead of running a seeded
release, which would balloon a pill that barely left compact.

During the morph the shared elements — the title, the playback symbol and
the artwork — never fade: they travel from their compact positions to their
expanded positions on each axis's own progress (the artwork's side length
lerps while it stays centered in the growing body, the title and symbol
track their bands), so the morph reads as the card unfolding in place.
Only the layout-exclusive elements fade, keyed to the *less-advanced* axis
so nothing renders outside the visible card: the compact app icon dissolves
out over 0.05..0.20 of the shape progress and the expanded extra rows
(artist, meta, app) fade in over 0.25..0.60 — disjoint windows, in both
directions, so the icon and the app row never coexist. The content is drawn
progressively into the single reusable DIB, and the expanded extra rows
unveil as the pill's animated bottom edge sweeps past their bands.

## Palette and aura

Two vibrant colors are extracted from the album art (a 4-bit-per-channel
histogram over the worker's fixed 256^2 decode, box-averaged onto a stable
16x16 grid first so the pick cannot shift with decode size or re-encoding).
Candidates pass a four-tier guard hierarchy: AndroidX-style vibrant scoring,
then a strict guard (saturation >= 0.25, luminance 0.20-0.85), a relaxed tier
for dark covers (S >= 0.10, L >= 0.10), and finally a monochrome tier for B&W
and high-key artwork - so moody portraits and white covers still yield a
palette instead of the accent default. The primary recolors the playback
symbols, the clock icon and the music note; a muted pastel variant tints the
artist and source-app rows; and a 16% blend of the primary tints the pill fill
itself, so the near-opaque body picks up a hint of the cover's hue. Derived
row colors run through `ensure_contrast`, which enforces WCAG AA (4.5:1)
against the pill fill before painting. The aura is a soft C1->C2 glow drawn in
the DIB margin around the pill, brighter on the album-art side, with peak
alpha ~140 at the pill boundary fading exponentially over a 6 logical-px halo
- the window is inflated by the halo extent so the glow extends into the
desktop rather than being clipped. When Composition glass is active, the same
palette also contributes a separate inner illumination band: it peaks at
alpha 58 (~22.7%) on the rounded boundary and smooth-fades over 20 logical px
toward the center, so the outer glow appears to pass through the glass without
turning the whole body into a color wash. While playback is active, the comet
keeps its established outer rendering and also adds a much weaker inner boost
under the same angular arc (peak alpha 88), reusing the static inner band's
radial falloff. A directional edge highlight (white,
brighter at the top-left) traces the pill's own boundary, drawn as a
supersampled coverage ring so the corners stay anti-aliased.

> **Hostile-input caution:** polling GSMTC session APIs at high frequency
> (~1 ms) crashes inside `Windows.Media.MediaControl.dll` with heap corruption
> - an OS-level bug reproduced from Rust and C# (microsoft/windows-rs#3734).
> The worker's safety-net poll runs at a 2 s cadence and must not be tightened
> without revisiting that issue; never add sub-second timeline sampling for a
> "smoother" progress bar.

## Placement and resolution

`overlay::position()` resolves the pill's screen top-left from `[overlay]`:

- `vertical` (`top`/`bottom`) × `horizontal` (`left`/`center`/`right`) pick an
  anchor on the target display's work area;
- `margin` offsets from the chosen edge in 96-DPI logical pixels (scaled by the
  target display DPI);
- `position_x`/`position_y`, when set, override the anchor with an absolute
  location (virtual-screen coordinates) and are clamped to the target work
  area so they stay on-screen.

The target display comes from `monitor`: `active-window` (the monitor of the
foreground window — see "Foreground tracking" below), `primary` (the display
flagged `MONITORINFOF_PRIMARY`), or `index-N` (the (N+1)-th display in
`EnumDisplayMonitors` order). `overlay::enumerate_displays_cached()` returns
the display snapshot from a 1-second cache (an `Arc<[DisplayInfo]>` shared
by every per-frame lookup) and `resolve_target()` maps the mode onto it;
the cache is invalidated on `WM_DISPLAYCHANGE`, so a removed or reordered
display is picked up on the next resolution. An out-of-range index falls
back to the primary (with a throttled warning) without touching the config,
so the setting reapplies when the display returns. `position_x`/`position_y` retain
their existing semantics — absolute virtual-screen coordinates in 96-DPI
logical pixels — and the resulting position is clamped into the target
display's work area.

DPI for sizing, fonts, and the margin comes from the target display via
`GetDpiForMonitor(MDT_EFFECTIVE_DPI)` (`overlay::monitor_dpi()`), not from
the monitor the overlay window currently sits on — the first frame after a
display switch is already scaled correctly. The frame clock's refresh
period is queried against the overlay window itself (it sits on the target
while animating), falling back to the target's display-mode frequency.

Because every animation tick recomputes geometry while the pill is
shown, a monitor removal or resolution change moves the pill back onto the
new work area on the next frame; `WM_DISPLAYCHANGE` additionally repositions
a visible pill immediately. The **Adjust position…** command in the Settings
pane opens `src/positioner.rs`, a draggable sample that posts the chosen
`position_x`/`position_y` to the main window via `POSITION_MSG`; the main
window — the single owner of the config — applies and persists them, and
nudges the live overlay via `overlay::set_positions` (which calls
`reposition()` without a full redraw). `OverlayPos` carries the monitor mode,
so anchor, custom-position and monitor changes all flow through the same
push path.

## Foreground tracking

`MonitorMode::ActiveWindow` and the Auto layout both depend on the foreground
window, so the overlay tracks it event-driven, with a polling fallback:

- A `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` hook, installed when the
  overlay window is created (`WINEVENT_OUTOFCONTEXT`, so the system delivers
  the callback on the UI thread), notices every foreground change. The
  callback only posts `FOREGROUND_CHANGE_MSG` — it never touches overlay
  state. The message handler re-resolves the Auto layout and the effective
  work-area anchor and repositions immediately, instead of waiting for the
  next media event or the 250 ms static tick. A switch that changes nothing
  (e.g. Alt-Tab between two normal apps on the same monitor) is skipped by
  comparing the re-resolved anchor with the last one. When the Auto layout
  flipped (Compact ↔ Expanded) the pill is fully re-rendered; the animation
  phase is preserved, so a foreground switch never restarts it.
- The 250 ms static tick is the fallback: `tick_layout_check` reacts to a
  foreground change within one static tick even when no media event arrives
  (e.g. an Alt-Tab into a fullscreen game while a pill is up). The full
  decision runs only when the foreground *HWND* changed; the same-window
  geometry (a resize into fullscreen) is re-checked at most once per second.
  The tick also covers a failed hook install (logged; the overlay degrades
  to polling) and the teardown race: the hook is unhooked in WM_NCDESTROY
  before the window state is released, and a racing callback sees a null
  overlay handle and no-ops.

The executable identity the Auto layout matches against
(`auto_compact_sources`) is cached with the foreground HWND, so the process
lookup (`exe_name_for_pid`, a targeted `OpenProcess` + image-name query
rather than a process-table walk) runs only when the foreground window
actually changes; the fullscreen verdict is recomputed cheaply from the
window rect on every sample. Both decisions feed `decide_layout`, the single
pure resolver of Auto.

## Main window: panes and the process picker

The main window (`src/main_window.rs`) is a maximized tracker with a sidebar
switching between two panes:

- **Now Playing** — the current activity (art, state, title/artist/album,
  meta) and the per-session history listbox (newest first, capped at 400
  rows; an insert follows the reader's scroll position — pinned while the
  top rows are visible, shifted by one row otherwise, so a mid-history
  position is not yanked back to the newest entry). The table's columns —
  TIME | STATE | TITLE | ARTIST | ALBUM | DURATION | TRACK | GENRE |
  SOURCE — come from one shared `HISTORY_COLUMNS` spec feeding the
  owner-draw paint, the header strings, and the tooltip hit-test together,
  so the three can never drift. Every reported
  transition is recorded, and highlighting marks the rows that reached the
  pill: a tracked source's redundant re-report (the state the activity
  already displays — exactly what the overlay suppresses) records grey like
  a rejected session, and while notifications are off nothing reaches the
  pill, so every row records grey. A native `TOOLTIPS_CLASSW` control shows
  hover details in **track mode**: one `TTF_TRACK | TTF_ABSOLUTE` tool is
  registered against the main window, and the window's own hover poll
  hit-tests the cursor — through `LB_ITEMFROMPOINT` plus the shared column
  geometry — dwelling for the configured `[behavior] history_tooltip_dwell_ms`
  over a cell before activating, positioning and feeding the tooltip its
  text (a cell answers `LABEL: value`, an unreported field `LABEL: Unknown`,
  the row's gaps the whole-row details, and the Now Playing block the
  current track's details). The control's own hit-testing and mouse
  tracking are never relied on.
- **Settings** — cards mirroring the tray menu and `[behavior]`/`[overlay]`
  config: notifications toggle, duration presets and the respect-system-
  duration toggle, start-on-login, close-to-tray, allowed apps, auto-compact
  apps, pinned source, layout, expanded + compact position anchors with
  Reset/Adjust, hover toggles (dismiss on hover, expand compact on hover),
  hide-for-auto-compact and fade-persistent flags, target display selection,
  "Show sample" preview, and a Diagnostics row (copy/open logs, open config,
  restart app). The main window is the
  single writer of the in-memory config (see the guardrail in `AGENTS.md`);
  every change goes through `mutate_config` and is persisted.

The **process picker** (`src/process_picker.rs`, ~900 lines) is an
owner-drawn popup opened from the Settings "Allowed apps" card. It lists
visible windows' processes (one Toolhelp snapshot + one `EnumWindows` pass)
plus every open SMTC session source, pre-checks the current allow-list with
the same normalization the worker uses, and posts the confirmed patterns back
to the main window via `PICKER_RESULT_MSG`, which applies them to
`behavior.media_sources` — so allow-list changes apply to the live worker
without a restart.

## Fixed-size wide-string copies

Win32 accepts wide strings through fixed-size `[u16; N]` buffers (the tray
`NOTIFYICONDATAW` fields, `GetClassNameW`, `WM_GETTEXT`, …). Every copy the
**app writes by hand** into such an array must go through
`winutil::copy_wide_terminated`, the single sanctioned path: it copies at
most `len - 1` code units and writes the NUL terminator explicitly, so a
truncated value is terminated exactly like a shorter one — never relying on
the buffer's prior contents (e.g. the zero-fill of a `..Default::default()`
struct) for termination.

Hand-rolling the copy (`copy_from_slice` with `len().min(N)`) is a review
**must-fix**: the zero-fill-reliant form leaves the array *unterminated*
exactly at the truncation boundary (`count == N`), and the Win32 reader
(`Shell_NotifyIconW`, …) reads past the end of the buffer. All three tray
sites (`szTip`, `szInfoTitle`, `szInfo`) route through the helper.

Two classes of fixed-size buffers are deliberately exempt because they are
never hand-written: **API-managed buffers** (the API itself NUL-terminates —
`GetClassNameW`, `GetWindowTextW`, `WM_GETTEXT`), and **grow-until-fits
idioms** with an explicit length check before reading. Pointer-based strings
(`wide()` Vecs, `LB_ADDSTRING`, class names) have no fixed buffer to
truncate. Only new hand-written fixed-array copies must use the helper. The
exemption is for the *fill*: the API-managed **read** side has its own rule —
read the buffer back with an explicit length (the API's return value or a
NUL scan), never the whole buffer, whose termination would rest on the
zero-fill of `[0u16; N]` and embed the terminator and padding in the string.

**Enforcement — the source-audit guard.** The must-fix is mechanical, not
just a review rule: `wide_copies_stay_in_winutil` in winutil.rs's test
module walks every `.rs` file under `src/` (excluding winutil.rs, the
helper's sanctioned home) and fails on any `copy_from_slice` whose ±3-line
window carries a wide-string marker (`u16`, `encode_utf16`, `wide(`,
`as_utf16`). The window is calibrated to the historical banned shape, whose
`wide(...)` source sits a line or two above the copy line; the guard's
self-test (`wide_copy_window_flags_the_banned_pattern_and_passes_u8_copies`)
pins both sides — the exact tray pattern is flagged, the u8 crash-log and
pixel copies pass — and the scan asserts it actually covered the tree.
Documented limitation: a source slice stored far from its copy (a struct
field) without a nearby marker can evade a lexical scan, so reviewers still
verify such buffers; but a reintroduction of the shape that actually bit the
tray path fails the suite. The read side has its own guard:
`wide_fixed_buffer_reads_use_explicit_lengths` flags any non-sliced
`from_utf16`/`from_utf16_lossy` read within ±3 lines of a wide-API fill
(`GetClassNameW`, `GetWindowTextW`, `WM_GETTEXT`, …) — a whole-buffer read
that leans on the zero-fill. Capacity-idiom APIs that report size in/out
(`QueryFullProcessImageNameW`) and struct fills (Toolhelp's `szExeFile`)
are out of scope: the former's truncate-to-size is the fix, the latter is
the same struct-field limitation as the copy side. Every current read site
is compliant (sliced or explicitly NUL-trimmed), so the guard passes today
and catches a reintroduction.

## Metrolist cover fallback

WinGlance is offline by default. The one network path is
`behavior.metrolist_cover_fallback` (default `false`; toggled live from the
Settings pane through `ControlCommand::SetMetrolistCoverFallback` on the
worker's control mailbox, and seeded from `config.toml` through
`ListenerSeed` at startup, so a hand edit needs a restart). While it is false
the worker reads no Metrolist files and starts no cover or prefetch request.
Enabling re-reads subscribed Metrolist sessions so a track already shown
without a cover starts a lookup without a duplicate track emit; disabling
clears a queued prefetch and makes the worker discard in-flight fallback and
prefetch outcomes.

When explicitly enabled, `src/metrolist_cover.rs` handles tracks whose SMTC
source is `Metrolist` and whose media properties carry no thumbnail. A
short-lived worker-owned thread reads Metrolist's queue state read-only from
`%XDG_CONFIG_HOME%\metrolist\settings-blobs` (or
`%USERPROFILE%\.config\metrolist\settings-blobs` when `XDG_CONFIG_HOME` is
unset), with byte caps on `persistentPlaybackState` and
`persistentPlaybackPosition`. It matches the current track against the queue
and fetches the cover only from an exact allowlist of three hosts
(`yt3.googleusercontent.com`, `lh3.googleusercontent.com`, `i.ytimg.com`),
over HTTPS, through the Windows system proxy, with redirects disabled, ASCII
segment-path validation, a 4 MiB response cap, and JPEG/PNG checks. A
one-entry-ahead prefetch uses the same allowlisted path. Covers are cached in
the worker under bounded entry/byte caches and keyed by the queue entry's
validated video id or validated thumbnail URL; fallback diagnostics log
timing, host, byte count and reason tokens only, never track titles or
artists.

## UI Automation event surface

Both windows expose UI Automation (UIA) providers; a screen reader only
hears changes if the window raises events for them, so the event surface is
a deliberate contract — and every raise is best-effort: no UIA client
listening is normal, and failures log at debug level. The whole surface is
passive: announcements only, never focus, activation, or click targets.

**Pill** (`src/overlay`, `accessibility::pill_name_provider`) — a read-only
name provider answering the current track as the accessible name and
nothing else (no patterns, never keyboard-focusable, click-through). On a
genuine track change, `OverlayState::resolve_pill_text` raises
`UIA_NamePropertyChangedEvent` (`accessibility::raise_pill_name_changed`)
with the old and new names, so a client tracking the pill announces the new
track. A genuine track change additionally raises
`UiaRaiseNotificationEvent` (`accessibility::raise_pill_track_notification`,
kind `ItemAdded`, processing `MostRecent`, activity id
`WinGlance.TrackChanged`) — the modern documented mechanism that active
screen readers speak without focus, where property-changed events only
reach clients already watching the element. The raise is best-effort like
every event in the surface (a fresh
provider per event, no-op without a listening client) and fires only when
the resolved name *actually differs* from what the cell held — a same-track
artwork refresh re-shows without re-announcing. It is also gated
(`announces_pill_name_change`) to `TrackChanged` content: a play/pause
transition that alters the resolved name (the source-name fallback when the
track cache misses) stays silent — while the name *cell* still mirrors
every content change, so a re-query is always correct. Raising the event is
itself passive: announcement only, never focus, activation, or a click
target.

**Settings pane** (`src/main_window`, `SettingsProvider`) — a fragment
provider built on demand from the UI thread's layout; provider threads read
immutable `SettingsUiSnapshot`s requested by message and answered under a
bounded wait (`SETTINGS_SNAPSHOT_WAIT_MS`), so the window-state box is never
dereferenced off the UI thread. The events raised, each with a fresh
provider instance (identity is the row's stable runtime id, not the
instance):

- **focus-changed** (`raise_settings_focus_event`) —
  `UIA_AutomationFocusChangedEventId` when hover/keyboard focus moves to a
  control;
- **toggle state-changed** (`raise_settings_toggle_event`) —
  `UIA_ToggleToggleStatePropertyId` when a row's ON/OFF value flips;
- **name-changed** (`raise_settings_name_changed`) — `UIA_NamePropertyId`
  when a row's displayed value changes. Announced from one central site in
  the click handler, which captures the row's name before the mutation and
  raises after (so toggles, layout/monitor/duration segments, position
  anchors and reset all announce; picker-openers and copy/open no-op), and
  from the three async picker-result handlers (`PICKER_RESULT_MSG`,
  `AUTO_SOURCES_RESULT_MSG`, `PINNED_SOURCE_RESULT_MSG`) via
  `apply_and_announce_settings_row`. Row names are built by
  `setting_row_name` — the single builder the provider also answers from —
  so an announced name can never drift from what a client reads.

Teardown mirrors the surface on the way out: `detach_hwnd_provider` (both
WM_DESTROY handlers) disconnects the provider while the window and its state
still exist, and the shared state the providers answer from is cleared at
WM_NCDESTROY — a client-held provider degrades to empty answers instead of
reading window data after the window is gone.

**Shared UIA state teardown contract.** Any window that answers UIA queries
from shared state (a slot, cell, or snapshot its providers read) must clear
that state at WM_NCDESTROY through `accessibility::clear_uia_provider_state`
— the single sanctioned pattern. UIA core holds references to a provider
across the last release, so a provider can outlive its window; clearing the
shared state it answers from makes that provider read empty rather than
stale window data. The helper locks the slot and writes `None`, recovering
a poisoned lock (`unwrap_or_else(into_inner)`) — a panic while holding it
can never keep stale data readable after teardown. The two current users are
the main window's `SETTINGS_UI_SNAPSHOT` slot and the overlay's pill name
cell, both at WM_NCDESTROY.

Hand-rolling the clear — e.g. an `if let Ok` lock that *skips* on poison,
which the overlay's teardown originally did — is a review **must-fix**: the
contract is that teardown always empties the slot, and the helper exists so
no window can drift back to a partial clear. A new window serving UIA from a
shared slot must route its teardown through the helper, and (for a
window-owned cell, like the pill's) drop its own reference alongside it.

**Window state release order.** Every window in the codebase conforms:
each one's WM_NCDESTROY releases its per-instance state box through
`winutil::release_window_state`, which clears GWLP_USERDATA first and drops
the box second — so a stale pointer is never left readable in the slot after
the box is freed. The five conforming windows are the main settings window,
the overlay, the positioner, the process picker, and the duration dialog —
the last to convert, and the only one that previously had **no** teardown at
all (its `DialogData` box leaked on every open). The order is **not
observable through e2e teardown tests**: during WM_NCDESTROY the window is
mid-destroy, nothing reads the slot between the two operations, and every
observable teardown effect (hook/timer teardown, the UIA name-cell null, GDI
deletes, registered-slot clears) precedes or follows the release
independently. Mutation-checked at all three sites that were hand-rolled
before the helper extraction (overlay, positioner, process picker):
reversing the order passes the full test suite — the exact blind spot the
compiler guard below closes.

**Enforcement — the probe-test pin and the compile-time guard.** The order
is pinned where it *is* observable — at the box's own drop. The
`release_window_state_clears_the_slot_before_dropping_the_box` test in
winutil.rs stores a probe whose `Drop` reads the slot: slot-first leaves it
null when the box drops, box-first still holds the pointer, so the test
fails under a reversed helper — the runtime half of the pair. The compile
half: `clear_window_state` is **private**, so `release_window_state` is the
only module-visible path that clears GWLP_USERDATA and a window that
inlines its teardown cannot drop the box before clearing the slot — that
exact reorder is a compile error (E0603), never a silent test-suite blind
spot. A raw `SetWindowLongPtrW` write to GWLP_USERDATA in a window file is
therefore a review **must-fix** by construction; the install side
(`set_window_state`) stays public because windows must store their box at
WM_NCCREATE.

The claim side is equally uniform: all five windows take their box in
WM_NCCREATE through the same `StateClaim` null-guard — claim only flips
alongside a non-empty slot, so a failed create always returns the unclaimed
box to the caller's failure branch.

## Configuration

`Config::load()` reads `%APPDATA%\WinGlance\WinGlance\data\config.toml`, falls back
to defaults, clamps every value in `normalize()`, and writes the file only if
it does not exist yet. See `docs/configuration.md` for the full reference.
