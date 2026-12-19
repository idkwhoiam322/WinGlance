# WinGlance Full Technical Audit

- **Audit date:** 2026-12-18
- **Completion date:** 2026-12-19
- **Repository:** `C:\Users\admin\random_dev\WinGlance`
- **Audited base:** `dev` at `207fed9` (`Raise the artwork decode dimension cap to 4096`)
- **Report / fix branch:** `dev-fixes-2026-12-18` (per user instruction; audit performed read-only on `dev`, then this report and approved fixes live on the fix branch)
- **Scope:** Full audit program from `docs/reviews/FULL_CODE_REVIEW_PROMPT.md`: coverage floor, depth passes A–F, all 14 scenario walkthroughs, enhancement program, risk register, and coverage statement.
- **Result:** **8 findings** — 0 Critical, 0 High, **3 Medium**, **5 Low**.
  - Section 1 (safe optimization, no behavior change): `GDI-001`, `CLOCK-001`, `MORPH-001`.
  - Section 2 (behavioral / architectural): `A11Y-001`, `POS-001`, `COPY-001`, `COPY-002`, `TOOLTIP-001`.
- **Fix status:** All 8 findings implemented and verified headless on this branch; see Implementation & Verification Status below.

No code was changed during the audit. GUI behavior (pill rendering, hover, positioner, tooltips, tray, Settings pane, history listbox, and audio/SMTC integration) was not launched or exercised because this environment is headless and repository rules forbid launching the app or helper processes. Code-trace findings are labeled **Reasoned but not executed**; baseline build/test gates that actually ran are labeled **Verified**.

## Baseline Verification

All commands below were run in the audit environment against lockfile state; no application, helper, GUI, screenshot, or `create_exe.ps1` launch was performed.

| Gate | Result | Basis |
|---|---|---|
| `cargo fmt --all --check` | Clean (no diff) | **Verified** |
| `cargo clippy --all-targets --locked -- -D warnings` | Clean, no warnings | **Verified** |
| `cargo test -j4 --locked` | **700 passed, 0 failed** | **Verified** |
| `cargo build --release --locked` | Succeeded | **Verified** |
| `cargo deny check` | Succeeded; policy in `deny.toml` satisfied | **Verified** |
| `cargo tree -d` | Only the documented duplicate `syn` v2 / v3 pair | **Verified** |

The environment did not write to the live `%APPDATA%\WinGlance` data directory during these gates. Runtime handle counts and live pill/window behavior were not measured headless (see Pass B5).

## Implementation & Verification Status

All eight user-approved findings were implemented as separate logical commits on `dev-fixes-2026-12-18` (base `dev` at `207fed9`). No public config schema, CLI surface, or unrelated behavior was changed beyond the approved findings.

| Finding | Commit | Change summary |
|---|---|---|
| `GDI-001` | `9dd1588` (test-only follow-up `db63df1`) | `src/gdi.rs` reuses one thread-local compatible measurement DC for `string_width`; `SelectedObjectGuard` moved to `src/winutil.rs`, and its test-only restore probe is gated behind `cfg(test)`. Reuse/restore tests added. |
| `CLOCK-001` | `d712eb6` | `src/overlay/frame_clock.rs` computes the next deadline with O(1) period arithmetic instead of an O(elapsed period) catch-up loop; zero/large-elapsed/stall tests added. |
| `MORPH-001` | `190e33c` | `src/overlay/morph.rs` sanitizes non-finite/out-of-range progress and clamps both axes of symbol position, title band, size, and radius; `src/overlay/render.rs` sanitizes shape progress; edge-case tests added. |
| `POS-001` | `bbbf27c` | `src/positioner.rs` instruction text uses the middle-dot escape and a regression test rejects the mojibake sequence. |
| `TOOLTIP-001` | `8f09daf` | `src/main_window.rs` centralizes the idempotent tooltip hide transition; close-to-tray, pane switches, and hidden-window syncs clear hover state and deactivate the active tooltip. Test added. |
| `A11Y-001` | `62265df` | `src/main_window.rs` splits Settings keyboard focus (`settings_keyboard_focus`) from pointer hover (`settings_pointer_hover`); UIA snapshot focus and keyboard navigation use keyboard focus, while pointer hover only drives highlighting. Focus/hover tests added. |
| `COPY-002` | `790173f` | `src/main_window.rs` returns typed Copy logs failures, logs the detailed cause once, and maps each cause to a distinct truthful tray note; success feedback/timing preserved. Mapping and read/UTF-8 tests added. |
| `COPY-001` | `48cd4d2` | `src/main_window.rs` moves bounded (`LIVE_LOG_CAP`) log reading, UTF-8 validation, and UTF-16 `HGLOBAL` preparation to a cancellable worker posted back via `WM_LOGS_COPY_RESULT_MSG`; request generations reject stale completions, the button shows `Copying…`, only clipboard ownership/hand-off stays on the UI thread, and stale timers re-arm for newer `Copied` feedback. Added typed `TooLarge`/`WorkerUnavailable` handling and tests. |

### Final Verification

| Gate | Result | Basis |
|---|---|---|
| `cargo fmt --all --check` | Clean (no diff) | **Verified** |
| `cargo clippy --all-targets --locked -- -D warnings` | Clean, no warnings | **Verified** |
| `cargo test -j4 --locked` | **723 passed, 0 failed** | **Verified** |
| `cargo build --release --locked` | Succeeded in an alternate target directory (`--target-dir` under the allowed temp folder) | **Verified** (the default `target\release\WinGlance.exe` could not be removed due to access denied; the app was not stopped, relaunched, or launched by this verification) |
| `cargo deny check` | `advisories ok, bans ok, licenses ok, sources ok` | **Verified** |
| `cargo tree -d` | Only the documented duplicate `syn` v2 / v3 pair | **Verified** |

### Runtime Verification Limits

No application, helper process, GUI tooling, screenshot, or `create_exe.ps1` was launched (headless policy). Live behavior — including pill rendering, Settings hover/focus/UIA interaction, positioner instruction rendering, close-to-tray tooltip hiding, and Copy logs pending/success/failure clipboard flows — is **Unable to verify** live beyond the unit tests and static tracing above.

---

# Pass A — Security & Threat Model

**Threat model (explicit):** WinGlance is a single-user, offline Windows desktop app running with the user's own privileges. It has no accounts, keys, or telemetry. The only network path is the opt-in `behavior.metrolist_cover_fallback` (default `false`), which reads Metrolist's local queue state read-only and, for a Metrolist track without a published thumbnail, performs an HTTPS GET to one of three explicitly allowlisted image hosts. The practical attacker is any other process in the same Windows session:

- any co-running process can register an SMTC session, so every SMTC string and thumbnail byte stream is untrusted input;
- any same-user process or the user can write to `%APPDATA%\WinGlance\WinGlance\data` and can replace files/directory entries with reparse points;
- the app must not crash or corrupt memory on hostile metadata/config, must not delete/damage user data, must not write through a reparse point to an unintended destination, must not disclose secrets/raw thumbnail data in logs, and must behave safely when a hostile second instance appears.

### Pass A checklist evidence

- **A1 — SMTC metadata as untrusted input — clean by trace.** `cap_meta` (`src/smtc.rs:5069-5099`) trims, strips C0/C1/DEL/bidi commands/Zl/Zp and caps at `MAX_META_CHARS = 256` (`src/smtc.rs:5138`), with tests covering controls, bidi, ZWJ/emoji, combining marks, RTL, and 256-character boundary (`src/smtc.rs:6242-6284`, `6486-6573`). Thumbnail streams are bounded before decode: `MAX_THUMBNAIL_BYTES` = 4 MiB (`src/smtc.rs:300`), `MAX_RETAINED_ARTWORK_BYTES` = 64 MiB (`src/smtc.rs:306`), `MAX_IN_FLIGHT_ARTWORK_BYTES` = 64 MiB (`src/smtc.rs:328`), and decode dimensions are capped at 4096 (base commit `207fed9`; `decode_limited` in `src/events.rs:683` and tests in `src/events.rs:1245-1265`). Zero/corrupt/oversized streams fail closed with placeholder/empty art and are logged (`with_decoded_art`, `src/smtc.rs:4843-4849`). Numeric progress is clamped in `src/overlay/mod.rs:3249,3809`. No crash, truncation, or injection finding was found in this path.
- **A2 — `config.toml` as untrusted input — clean by trace and unit tests.** `MAX_CONFIG_BYTES` = 1 MiB (`src/config.rs:63`) is enforced from declared length before buffering (`src/config.rs:618,664-723`). Unparseable/partially invalid config keeps defaults, logs the failure, and preserves original bytes (`partially_invalid_section_disables_persistence_and_preserves_original_bytes`, `src/config.rs:1444`; `load` error path). Unknown keys round-trip through `unknown: toml::Table` fields (`src/config.rs:114,270,415,436`) with tests (`unknown_config_fields_survive_a_save_round_trip`, `src/config.rs:1339`). Invalid values are normalized/clamped with bounds (`src/config.rs:640-645,1009`), and `warn_unknown_keys` logs unknown fields (`src/config.rs:1194`). No silent-default-without-log finding was confirmed.
- **A3 — Filesystem / TOCTOU / reparse points — clean by trace and tests.** Config load/save uses verified bounded I/O and verified parent identity (`read_verified_file_bounded`, `atomic_replace_file_checked` in `src/winutil.rs:662-684,924-925,1051-1052`), with symlink/junction tests at `src/winutil.rs:1797-2504`. Log opening/append uses verified handles (`src/logging.rs:32-42,141-150,171-173`). `crash.log` uses a retained append-only handle reserved against its cap (`src/main.rs:107-153`). The only startup truncation is `log-Live.log`, which is intended by `AGENTS.md`. The destructive `create_exe.ps1 -FreshInstall` flag is a documented developer-only manual exception and is not reported as a production defect.
- **A4 — Spawn / shell-open surfaces — clean by trace.** Open-logs/open-config use `ShellExecuteW` through `shell_open` with fixed app paths and checked failure codes (`src/main_window.rs:5125-5178`); no user-controlled command line or string-interpolated shell command exists. Copy-logs does not spawn a process.
- **A5 — Single-instance protocol — clean by trace.** Named mutex scope/security descriptor and fail-closed acquisition are in `src/main.rs:385-421,533-563,631-850`. Abandonment/hand-off uses the guard and bounded handoff channel (`src/main.rs:965`); a second instance exits without touching config/log, and acquisition failure records to `crash.log` rather than showing a dialog.
- **A6 — Information disclosure / log and crash.log bounds — clean by trace.** `log-Live.log` has a 64 MiB append cap (`LIVE_LOG_CAP`, `src/logging.rs:15,171-173`) and preserves a restart boundary after in-app restart (`src/logging.rs:47-62`). `crash.log` has an 8 MiB cap (`CRASH_LOG_CAP`, `src/main.rs:90`) and an allocation-free CAS reservation path (`crash_log_write_retained`, `src/main.rs:107-153`). Panic payloads are sanitized and length/control-bounded (`install_panic_hook`, `src/main.rs:346-370`). No raw thumbnail bytes, tokens, or secret material was found being written to logs; embedded controls/newlines are stripped from metadata by `cap_meta`.
- **A7 — Save integrity — clean by trace and unit tests.** Config save is atomic via verified temp-file creation/write/sync/replace and verifies the current on-disk revision before replacing (`src/config.rs:825-955`; `winutil::atomic_replace_file_checked`). External-edit conflicts test covers known and unknown fields (`save_checked_conflicts_on_an_external_known_value_edit`, `src/config.rs:1620`; `save_checked_conflicts_on_an_external_unknown_field_edit`, `src/config.rs:1665`). Unknown keys are preserved, oversized/partially invalid content keeps the original file, and the logs directory is untouched by save.
- **A8 — `unsafe` boundary audit — clean by trace.** Window state is stored/released through `set_window_state`/`release_window_state` and `StateClaim` (`src/winutil.rs:113-160,376-476`); every WNDPROC entry is panic-contained through `guarded_wndproc` (e.g., `src/main_window.rs:7340-7347`, `src/positioner.rs:430`), UIA/provider entries use `catch_uia`, and COM objects remain on the SMTC/UI thread that created them. State boxes are freed in `WM_NCDESTROY` (`src/positioner.rs:633-635`) and window teardown (`src/main_window.rs:4960-4978`). No double-free, cross-thread COM drop, or unchecked raw-pointer dereference finding was confirmed.

**Pass A finding count:** none.

---

# Section 1 — Safe Optimizations (no behavior change)

These items preserve the public behavior, configuration schema, and visible UI semantics. They reduce avoidable work or defensively bound already-invalid geometry inputs.

## GDI-001 — `string_width` creates and destroys a compatible DC on every measurement

- **ID:** GDI-001
- **Severity:** Low
- **Pass/Area:** Pass B (GDI/USER handle & hot-path hygiene) / GDI
- **Location:** `src/gdi.rs:173-202` (`CreateCompatibleDC(None)` at `src/gdi.rs:189`; `DcGuard` at `:193`; callers in owner-draw measurement at `src/main_window.rs:8208-8232`, specifically `string_width` calls at `:8217,:8221,:8232`)
- **Basis:** **Reasoned but not executed**
- **Scenario trigger:** The tray popup menu is opened or re-measured and the owner-draw `WM_MEASUREITEM` path (`dispatch_owner_draw_message`, `src/main_window.rs:8194-8245`, with `ODT_MENU` entries) calls `gdi::string_width` for each card title/detail or menu item. Every call creates a fresh compatible DC via `CreateCompatibleDC(None)`, selects the measurement font, calls `GetTextExtentPoint32W`, restores the old font, and deletes the DC. Under rapid re-measurements this is needless object churn; under GDI handle pressure, creation can fail and the function silently returns width `0`, collapsing owner-drawn menu measurements to their minimum/clamped widths.
- **Description:** The lifetime is correctly paired (`DcGuard` deletes the DC, and the previous font is restored before the guard drops), so this is not a leak. It is an avoidable per-measurement Win32 object creation/deletion on the tray-menu measurement path (`src/main_window.rs:8217,8221,8232`), and a transient failure degrades layout to zero width. The same `GetTextExtentPoint32W` measurement can reuse a thread-local compatible DC, or use the caller's DC when available, without changing returned widths when creation succeeds. This is a safe optimization and robustness cleanup; no normal measurement output changes.
- **Suggested direction:** Use a thread-local reusable measurement DC owned by an RAII wrapper (or accept an existing DC from the caller), keeping the font selection guarded by `SelectedObjectGuard` so every exit restores the old font before DC teardown. Preserve the existing zero-width fallback on genuine DC/font failure and add a unit test that repeated measurements return identical widths and never change the selected object.

## CLOCK-001 — Frame-clock catch-up loop is O(elapsed period) after sleep/resume

- **ID:** CLOCK-001
- **Severity:** Low
- **Pass/Area:** Pass C (hot-path / timer performance) / Overlay frame clock
- **Location:** `src/overlay/frame_clock.rs:150-188` (missed-deadline catch-up loop at `src/overlay/frame_clock.rs:177-183`, specifically `while next <= now { next += period; }` at `:181-183`)
- **Basis:** **Reasoned but not executed**
- **Scenario trigger:** The machine sleeps/hibernates, or the UI thread is blocked by a long modal/menu loop, leaving the timer thread's `next` deadline far behind `Instant::now()`. On wake, `run` advances `next` one `period` at a time until it passes `now`. At a 60–240 Hz animation period, a multi-hour suspend can produce hundreds of thousands to millions of loop iterations on the frame-clock thread before the next timer arm, delaying the first recovered tick.
- **Description:** The comment correctly says missed deadlines should be skipped rather than bursting a backlog, but the implementation performs an O(number of missed periods) loop. This is not a correctness bug in the normal cadence, and it does not change animation frames (the UI is time-based), but it is avoidable CPU work and a recovery latency risk after long sleeps or debugger/modal stalls. Direct arithmetic can advance to the first deadline strictly after `now` in O(1) while preserving the same cadence phase for normal operation. The change must handle zero/very small periods and duration overflow defensively.
- **Suggested direction:** Compute missed whole periods with saturating/checked duration arithmetic and advance `next` in one step (for example, calculate how many periods fit in `now.saturating_duration_since(next)`, add whole multiples using `Duration::saturating_mul`, and ensure the resulting `next > now`). Add unit tests for a normal period, a 10-period stall, a very large elapsed duration, and a zero/invalid period guard.

## MORPH-001 — Morph symbol vertical position is not clamped like the width terms

- **ID:** MORPH-001
- **Severity:** Low
- **Pass/Area:** Pass C (render/morph geometry) / Overlay morph
- **Location:** `src/overlay/morph.rs:686-721` (`morph_symbol_pos`); width terms clamp `progress.width` at `src/overlay/morph.rs:714-715`, while the vertical term uses unclamped `progress.height` at `:718`
- **Basis:** **Reasoned but not executed**
- **Scenario trigger:** A spring state or future caller produces `MorphProgress.height` outside `[0, 1]` (overshoot, stale/out-of-range input, or non-finite value) during a compact↔expanded transition. The horizontal offset and padding are clamped, but the symbol's vertical coordinate is interpolated with raw `progress.height`, so the symbol can be positioned outside the pill body or clipped while the rest of the geometry stays bounded.
- **Description:** The width path explicitly clamps both terms to `[0, 1]`, so the asymmetry is suspicious. Whether the spring intentionally overshoots the vertical axis (a visual bounce) or whether weights are expected to remain in `[0, 1]` is a design question for the maintainer (see Risk Register `R-03`). In the defensive case, clamping the vertical geometry interpolation makes the symbol slot invariant and matches the width behavior without changing any in-range frame. If overshoot is intentional and desired visually, keep the spring overshoot but clamp the final symbol slot to the pill interior (and preserve the bounce through a separate bounded term). This item is in Section 1 because it only changes out-of-range/invalid input handling; a deliberate overshoot policy needs maintainer confirmation before implementation.
- **Suggested direction:** Clamp `progress.height` consistently for the position lerp (or clamp the computed slot to the safe body range if intentional bounce is confirmed), validate finite progress values at the helper boundary, and add tests for `0.0`, `1.0`, negative, `> 1.0`, and non-finite progress to prevent geometry inversion.

---

# Section 2 — Behavioral / Architectural Refactors

These items change observable UI behavior, accessibility reporting, error messaging, or threading/timing, while preserving the public configuration schema and command surface unless explicitly argued.

## A11Y-001 — Pointer hover and keyboard focus share `settings_hover`, misreporting UIA focus and losing the keyboard cursor

- **ID:** A11Y-001
- **Severity:** Medium
- **Pass/Area:** Pass D (architecture/state ownership) / Accessibility (UI Automation)
- **Location:** Shared field `settings_hover` (`src/main_window.rs:1395`), paint focus border (`src/main_window.rs:4375-4389`), keyboard focus path (`apply_settings_focus`, `src/main_window.rs:4583-4605`; `focus_settings_target`, `:4610-4617`), keyboard navigation (`navigate_settings_from_keyboard`, `src/main_window.rs:7847-7897`), pointer hover update (`update_settings_pointer_hover`, `src/main_window.rs:8119-8145`; `leave_settings_from_keyboard` `:7899-7908`; mouse leave `:8181-8191`), and UIA snapshot/focus (`build_settings_ui_snapshot`, `src/main_window.rs:8976-8990` with `focus: state.settings_hover` at `:8984`; `settings_focus`, `:9046-9048`; `accessibility.rs:164-172`, `GetFocus`-based focus at `accessibility.rs:424-439`)
- **Basis:** **Reasoned but not executed**
- **Scenario trigger:** A keyboard user Tabs to a Settings control, then moves the mouse over another row or leaves the window. `update_settings_pointer_hover` overwrites `settings_hover` with the pointer row, so the next UIA query reports `HasKeyboardFocus` on the hovered control (and `settings_focus` returns it) while the original keyboard focus is gone. Conversely, hovering a row with the pointer can make a screen reader announce that the pointer-hovered row has keyboard focus; a mouse-leave clears the field and erases keyboard focus navigation's cursor, so the next Tab starts from the wrong target.
- **Description:** `settings_hover` is doing three jobs: pointer highlight, keyboard-navigation cursor, and the source of UIA `HasKeyboardFocus`/`settings_focus`. The paint code uses the same field to draw the focus border, which hides the conflation visually. Keyboard and pointer focus are distinct accessibility states; one must not clear or impersonate the other. This is a state-ownership design flaw rather than a one-line paint bug: fixing only paint leaves UIA lies, and fixing only UIA leaves keyboard navigation losing its cursor.
- **Suggested direction:** Split the state into distinct fields, for example `settings_pointer_hover` (pointer dwell/row highlight) and `settings_keyboard_focus` (keyboard cursor, including keyboard-driven scroll/focus). Paint the hover and focus states independently (or intentionally combine them only visually), drive UIA `HasKeyboardFocus`/`settings_focus` only from keyboard focus, and keep keyboard navigation anchored to `settings_keyboard_focus`. Reset keyboard focus on pane leave explicitly, not as a side effect of pointer leave. Add pure tests for: keyboard focus survives pointer move/leave; pointer hover never sets `HasKeyboardFocus`; Tab from a focused row advances from the keyboard cursor.

## POS-001 — Positioner instruction text is mojibake

- **ID:** POS-001
- **Severity:** Medium
- **Pass/Area:** Pass D (UI text / documentation consistency) / Positioner UI
- **Location:** `src/positioner.rs:37` (`PAINT_INSTRUCTIONS`); rendered at `src/positioner.rs:598-599` via `wide(PAINT_INSTRUCTIONS)`/`DrawTextW`
- **Basis:** **Reasoned but not executed**
- **Scenario trigger:** Open the Adjust Position dialog from Settings. The instruction line displays `Drag / arrows Â· Enter saves Â· Esc cancels` instead of `Drag / arrows · Enter saves · Esc cancels` because the source literal contains the UTF-8 bytes for `·` interpreted as `Â·`.
- **Description:** The visible label contains mojibake (`Â·`), which looks unfinished and miscommunicates the separator. This is a localized string corruption, not a positioning-runtime bug; the window still positions correctly. The accessible instructions string (`src/positioner.rs:35-36`) is clean ASCII, so only the painted copy is wrong. Because correcting the glyph changes visible UI text, this belongs in Section 2 rather than Section 1.
- **Suggested direction:** Replace the literal at `src/positioner.rs:37` with the intended clean text (`Drag / arrows · Enter saves · Esc cancels`, saved as valid UTF-8 or using `\u{00B7}` to avoid encoding ambiguity). Add a small test asserting the literal contains `·` and no `Â` sequence so a re-encoding regression is caught.

## COPY-001 — Copy logs does a full-file read, UTF-16 widening, and clipboard allocation on the UI thread

- **ID:** COPY-001
- **Severity:** Medium
- **Pass/Area:** Pass C (UI-thread performance/resource spike) / Settings diagnostics
- **Location:** `src/main_window.rs:5064-5116` (`copy_logs`): whole-file `std::fs::read_to_string` at `:5066`, duplicate UTF-16 buffer via `wide(&text)` at `:5073`, `GlobalAlloc` at `:5082`, `copy_nonoverlapping` at `:5091`
- **Basis:** **Reasoned but not executed**
- **Scenario trigger:** The user clicks **Copy logs** in Settings after a long run when `log-Live.log` is near its 64 MiB cap (`LIVE_LOG_CAP`, `src/logging.rs:15`). The UI thread synchronously reads and UTF-8-decodes the whole file, then allocates a second UTF-16 copy (roughly twice the text size), then allocates and copies a third clipboard block. This can block the message loop and the pill/main window for a noticeable period and creates a large memory spike; the clipboard copy also happens inline with no pending/cancel state.
- **Description:** This is not a correctness bug on small logs, and the failure paths are guarded (clipboard opened/closed, allocation failure frees the block). The problem is the solid synchronous pipeline on the UI thread and its multiplicative memory copies at the 64 MiB bound. A long log can make the Settings button appear frozen and stalls the overlay message loop. The exact millisecond cost is not measured in this headless environment; the 64 MiB cap is verified from source, so the order of magnitude is bounded but large.
- **Suggested direction:** Move the log snapshot read and UTF-16 conversion onto a worker/background task, with a request generation or cancellation token so only the latest click result is applied. Keep only the final clipboard ownership/hand-off on the UI thread (Windows clipboard APIs require the owning thread), post completion back to the UI, show a pending state, and bound the snapshot size consistently with the log cap. Preserve the current `"Copied"` success state and timer; ensure stale completions cannot overwrite a newer request or timer.

## COPY-002 — Copy logs collapses all failure causes into a misleading "clipboard may be busy" message

- **ID:** COPY-002
- **Severity:** Low
- **Pass/Area:** Pass D (error-handling consistency / UX truth) / Settings diagnostics
- **Location:** `src/main_window.rs:5064-5107` (`copy_logs` returns `false` for read failure at `:5066-5071`, `OpenClipboard` failure at `:5077-5079`, `GlobalAlloc`/lock/set failure at `:5082-5102`), surfaced at `src/main_window.rs:7200-7208` as one generic message: `"Copying the log to the clipboard failed — the clipboard may be busy; try again."`
- **Basis:** **Reasoned but not executed**
- **Scenario trigger:** Click **Copy logs** when `log-Live.log` is missing/unreadable (or invalid UTF-8, which `read_to_string` rejects), or when memory allocation fails, or when `OpenClipboard`/`SetClipboardData` fails. Every cause returns the same boolean and displays the same tray note blaming a busy clipboard, so the user is told to retry a clipboard operation when the problem is the log file or allocation.
- **Description:** The debugging logs distinguish some causes (`copy logs: reading ... failed`, `OpenClipboard failed`, `clipboard set failed`), but the user-facing note does not. This is a classic error-collapse UX issue: recovery advice is wrong for non-clipboard causes and the failure is not actionable. It also complicates COPY-001's async refactor because a bare `bool` cannot carry the cause to the UI thread.
- **Suggested direction:** Return a small typed error (for example, `LogRead`, `ClipboardBusy`, `ClipboardWriteFailed`, `TooLarge`) from `copy_logs`, log the detailed source error once, and map it to distinct, concise tray notes. Reserve "clipboard may be busy; try again" for the transient clipboard-open/lock case; for missing/unreadable logs, point to the logs folder or offer retry only when meaningful. Preserve the existing success note and timing.

## TOOLTIP-001 — Close-to-tray hides the window without hiding an active track tooltip

- **ID:** TOOLTIP-001
- **Severity:** Low
- **Pass/Area:** Pass E (shutdown/hide lifecycle) / Main window tooltips
- **Location:** `src/main_window.rs:4694-4712` (`on_close` close-to-tray branch calls `ShowWindow(SW_HIDE)` at `:4698`, kills `TIMER_TOOLTIPS_ID` at `:4702`, arms idle-art timer at `:4706`, but never calls `hide_track_tooltip`); tooltip hide path at `src/main_window.rs:2257-2281`; tooltip sync/timer gate at `src/main_window.rs:1997-2156`; restore path `show_window` at `src/main_window.rs:5026-5058`
- **Basis:** **Reasoned but not executed**
- **Scenario trigger:** With `behavior.close_to_tray = true`, hover a history row or the Now Playing block in the maximized window until the track tooltip is shown, then close the window (Alt+F4/close button) so it hides to the tray. `on_close` hides the window and kills the tooltip polling timer while `tooltip_shown` remains `true` and the active tooltip control is not deactivated. The tooltip can remain visible over other windows (or retain stale shown state) because the periodic `sync_tooltips` path that would hide it no longer runs while hidden; restoration only resyncs when the window is shown again.
- **Description:** The normal `sync_tooltips` path calls `hide_track_tooltip()` whenever the window is not visible or not on the Activity pane (`:1998-2000`), and `show_window` restarts the timer and calls `sync_tooltips` (`:5052-5056`). The close-to-tray path bypasses that sync and kills the timer, creating a small lifecycle hole. This is not a process-exit leak because `on_destroy` destroys the tooltip control (`src/main_window.rs:4968`) and removes the tray icon (`:4962`), but it is a visible stale-tooltip/stale-state bug in the hide path.
- **Suggested direction:** In the close-to-tray branch of `on_close`, call `self.hide_track_tooltip()` and clear `tooltip_hover`/`tooltip_hover_since` before or after hiding the window, and centralize the "window not visible -> hide tooltip" transition so every hide path (close-to-tray, tray menu, minimize/restore, pane switch) goes through the same helper. Add a test seam for the hide transition that asserts `tooltip_shown` becomes false and the tooltip is deactivated once while already hidden.

---

# Depth Pass B — Memory, GDI/USER Handle & Leak Evidence

**B5 evidence rule:** Runtime GDI/USER handle counts cannot be observed headless and were not measured. Every pairing and boundedness statement below is **Reasoned but not executed** by direct code trace, with code citations; baseline locks/build/tests are separately marked **Verified**.

## B1/B2 — Object inventory and pairing status

| Object class | Creation site(s), owner, and lifetime | Every exit path / pairing | Status |
|---|---|---|---|
| Overlay fonts | `FontProvider::new` in overlay state; rebuilt on DPI change in `refresh_fonts` (`src/overlay/mod.rs:1897-1908`) | Old fonts dropped with the `FontProvider`/`OwnedFont` replacement; scroll/marquee caches reset on the same swap (`:1901-1905`) | Paired; clean |
| Main-window/listbox/menu fonts | `OwnedFont::new` for listbox/menu fonts (`src/main_window.rs:1352,1769-1820`); font provider rebuild on DPI change (`:1795-1800`) | `OwnedFont` drops the old `HFONT` on assignment; state box teardown drops the final font | Paired; clean |
| Brushes and pens | `OwnedBrush`/state brushes and pen (`src/positioner.rs:117-119`; main-window history/settings brushes rebuilt in `rebuild_settings_appearance`, `src/main_window.rs:2332-2342`) | Positioner create-failure cleanup (`src/positioner.rs:192-196`), DPI pen recreate (`:547-549`), and `WM_NCDESTROY` (`:633-635`); old `OwnedBrush` drop on assignment | Paired; clean (see GDI-001 for transient measurement DC) |
| DCs / compatible DCs | `DcGuard` around `CreateCompatibleDC` (`src/gdi.rs:193`); `DibCache`/`create_dc_with_dib` (`src/overlay/render.rs:563-602`); `TextScratch` DC (`src/overlay/render.rs:3682-3710`); icon extraction `DcGuard` (`src/icon.rs:117-138`) | RAII delete on return; window paint uses paired `BeginPaint`/`EndPaint`; no early-return skip around `DcGuard` found. `gdi::string_width` creates per call but pairs correctly (`DcGuard`) | Paired; clean; GDI-001 is churn, not a leak |
| Reused DIBs / frame scratch / artwork blits | `frame_scratch` reused (`src/overlay/mod.rs:3320-3323`); `dib`/`create_dc_with_dib` (`src/overlay/render.rs:563-602`); `art_blit`/`icon_blit` freed on main-window destroy (`src/main_window.rs:4960-4978`) | Replaced buffers drop old `Vec`/DIB handles; `on_destroy` frees final blits; no per-frame creation of the pill DIB | Paired; bounded; clean |
| Selected GDI objects | `SelectedObjectGuard::new` (`src/overlay/render.rs:3410-3413`); manual restore in `gdi::draw_string` (`src/gdi.rs:155-165`) and `string_width` (`src/gdi.rs:194-197`) | Guard restores on every return; manual paths restore immediately after the draw/measure with no intervening early return | Paired; clean |
| Text scratch / UTF-16 buffers | `TextScratch` (`src/overlay/render.rs:3682-3710`); thread-local UTF-16 buffers in `gdi::draw_string` (`src/gdi.rs:148-154`) and `gdi::string_width` (`:181-187`) | Cleared and reused in place; no per-call `Vec` allocation in the helper hot path; owned by UI thread | Clean |
| Top-level/child windows and `GWLP_USERDATA` boxes | Main window, overlay, positioner, process picker, duration dialog; state installed via `set_window_state` and released via `release_window_state` (`src/winutil.rs:113-160`), `StateClaim` (`:432`) | Destroy paths: main `on_destroy` (`src/main_window.rs:4960-4978`), positioner `WM_NCDESTROY` (`src/positioner.rs:633-635`), picker/dialog teardown via the same helpers. Single-instance/handoff guard separate from window boxes | Paired; clean by trace |
| Tray icon / tray menu | Tray icon comes from system-owned `LoadIconW(None, IDI_APPLICATION)` (`src/main_window.rs:5833-5838`, no app-side destroy needed); tray popup menus use `TrayPopupMenu` (`:6054-6075`) with `Drop` calling `DestroyMenu` | `on_destroy` calls `remove_tray_icon`/`NIM_DELETE` (`:4962,5893-5898`); submenus attached to parent menu ownership; `TrayPopupMenu::Drop` destroys any un-attached/remaining menu. `TaskbarCreated` re-add at `:7353-7356,5881-5885` | Paired; clean |
| Timers | Tooltip poll (`TIMER_TOOLTIPS_ID`, `src/main_window.rs:1567,5052`), tray retry (`:1583`), idle-art (`:4706,5030`), logs-copied (`:5112`); overlay frame clock/fallback animation timer | Tooltip timer killed on close-to-tray (`:4702`) and destroy (`:4968`); idle-art killed on show (`:5030`); tray retry killed on destroy (`:4969`); `FrameClock::Drop` (`src/overlay/frame_clock.rs:112`) stops/joins its thread and closes timer handle; fallback timer only when clock unavailable. Tooltip hide-state gap is TOOLTIP-001, not a timer leak | Paired; clean; TOOLTIP-001 separate |
| Clipboard allocation | `GlobalAlloc` in `copy_logs` (`src/main_window.rs:5082`), owned by clipboard after `SetClipboardData` success | `GlobalUnlock`/free on lock failure (`:5084-5089`); free on set failure (`:5096-5098`); successful handle ownership transfers to clipboard (`SetClipboardData`); `CloseClipboard` always runs (`:5101`) | Paired; clean (COPY-001/002 are perf/UX) |

## B3 — Cache, buffer, and channel boundedness

| Resource | Bound and enforcement | Behavior at bound | Basis |
|---|---|---|---|
| SMTC metadata strings | `cap_meta` trims/strips unsafe chars and caps at `MAX_META_CHARS = 256` (`src/smtc.rs:5138`); test verifies 256-char cap (`src/smtc.rs:6265`) | Truncates to cap; strips controls/bidi/Zl-Zp | Reasoned but not executed (unit tests Verified) |
| Thumbnail stream bytes | `MAX_THUMBNAIL_BYTES` = 4 MiB (`src/smtc.rs:300`), stream size check (`thumbnail_stream_size_acceptable`, `src/smtc.rs:5608`, tests `:5984-5990`) | Rejects oversize stream (placeholder, no decode) | Reasoned but not executed (unit tests Verified) |
| Retained artwork bytes | `MAX_RETAINED_ARTWORK_BYTES` = 64 MiB (`src/smtc.rs:306`); `store_last_track`/track-cache budget checks (`src/smtc.rs:3424,4379`, tests `:8463-8529`) | Evicts/drops artwork bytes while keeping metadata (placeholder) | Reasoned but not executed (unit tests Verified) |
| In-flight artwork bytes | `MAX_IN_FLIGHT_ARTWORK_BYTES` = 64 MiB (`src/smtc.rs:328`); `reserve_artwork` (`src/smtc.rs:3833-3845`) | Drops payload (metadata kept) when budget exceeded | Reasoned but not executed |
| Decoded artwork dimension | `decode_limited`/commit `207fed9` raises cap to 4096; `events.rs:1245-1265` tests accept above old 2048 cap and reject oversize | Decode failure -> placeholder; bounded decode memory | Reasoned but not executed (unit tests Verified) |
| Palette cache | `PALETTE_CACHE_CAP = 256` (`src/smtc.rs:4493`), LRU cache (`:4532`, test `:7574-7584`) | Evicts oldest/least-recent entry | Reasoned but not executed (unit tests Verified) |
| History rows / sessions | `HISTORY_CAP = 400` (`src/main_window.rs:155`), history initialized with cap (`:1713`), oldest `pop_back` on overflow (`:1218-1221`), precomputed 9 cells (`:1185-1188`) | Drops oldest history entries; listbox kept in sync in `push_history` (`:2601`) | Reasoned but not executed |
| Event channel SMTC -> forwarder | `EVENT_CHANNEL_CAP = 1024` (`src/main.rs:1581`), bounded `sync_channel` (`src/main.rs:1128`) | Backpressure/no unbounded growth; artwork reservation also bounds in-flight payloads | Reasoned but not executed |
| Event queue main/overlay | `EVENT_QUEUE_CAP = 256` (`src/main.rs:1588`), `enforce_queue_cap` (`src/main.rs:1791-1804`) | Drops oldest droppable event, preferring newest; protected one-shot signals kept unless every event is protected, then oldest protected is dropped and warned (`main.rs:1794-1801`); tests `:2369-2636` | Reasoned but not executed (unit tests Verified) |
| Control channel | `sync_channel(SIGNAL_QUEUE_CAP = 256)` (`src/main.rs:1159`; `src/smtc.rs:264`) plus latest-value `ControlMailbox` (`src/smtc.rs:449-454,1348+`) | Newest per-kind value retained; control push drain cannot drop the latest state | Reasoned but not executed |
| Supervisor failure channel | Unbounded only for one-shot `WorkerFailed` (`src/main.rs:1144-1150`) | Bounded by one worker lifetime/failure; deliberately not shared with overloaded event path | Reasoned but not executed |
| Config load/save buffer | `MAX_CONFIG_BYTES = 1 MiB` (`src/config.rs:63`); declared-length check (`:664-723`) and post-read length check; write path refuses oversize (`:862`) | Rejects oversize load or refuses save, keeping original file/in-memory change without corruption (`:862-875`) | Reasoned but not executed (unit tests Verified) |
| `log-Live.log` | `LIVE_LOG_CAP = 64 MiB` (`src/logging.rs:15`), append cap check `live_log_can_append` (`:171-173`) | Stops appending at cap; `log-Live.log` truncation only at startup is an intended AGENTS.md exception; in-app restart appends boundary (`:47-62`) | Reasoned but not executed |
| `crash.log` | `CRASH_LOG_CAP = 8 MiB` (`src/main.rs:90`), allocation-free CAS reservation (`:107-153`), shared panic/vectored write path | Stops accepting appends at cap; no rotation/deletion (see Risk Register R-04) | Reasoned but not executed |
| Frame buffers / text scratch | Reused `frame_scratch`, `dib`, `TextScratch`, marquee caches; size-reuse logic (`src/overlay/render.rs:563-602,3320-3323`; `mod.rs:3320-3323`) | Reuses allocation; DPI rebuild shrinks/reallocates bounded buffers | Reasoned but not executed |

## B4 — Teardown ordering snapshot

- Main/overlay teardown stops producers, joins the forwarder/supervisor, accounts for stranded events, then destroys windows (`src/main.rs:1532-1554`); `on_destroy` removes the tray icon before freeing blits/timers/tooltip (`src/main_window.rs:4960-4978`).
- `WM_ENDSESSION` and `WM_QUERYENDSESSION` handling is present in `window_proc_body` (`src/main_window.rs:7354-7366`); `TaskbarCreated` re-registers the tray icon (`:7353-7356`).
- Frame clock thread stops via its stop handle and RAII `Drop` (`src/overlay/frame_clock.rs:112-133`); the worker may remain blocked in COM at process exit, which is explicitly documented as intentional at `src/main.rs:1532-1535` rather than an unsafe forced unwind.
- Close-to-tray hide path is the one teardown/hide ordering gap: `TOOLTIP-001` (`on_close`, `src/main_window.rs:4694-4712`) leaves the active tooltip state un-hidden until restore/destroy.
- Runtime handle/thread counts are **Unable to verify** headless; no leak finding was confirmed by static trace.

---

# Depth Pass C — Performance & Hot Paths

## C1/C2 — Hot-path trace and order-of-magnitude frame budget

- **Frame driver:** `overlay::tick` (`src/overlay/mod.rs:3754`) clamps `dt` to 0.05 s, advances progress/animation state, and only renders when needed; `FrameClock` posts `TIMER_ANIMATION_MSG` on a dedicated waitable-timer thread (`src/overlay/frame_clock.rs:150-188`). `CLOCK-001` is the catch-up loop after long stalls.
- **Frame composition:** `overlay::frame` (`src/overlay/mod.rs:4476-4578`) resolves layout (`placement`/`fullscreen`/work area), computes content size and calls `render_layered` (`src/overlay/render.rs:447-489`). The render path reuses `dib`, `frame_scratch`, `TextScratch`, marquee strips, and cached track/palette data rather than creating per-frame GDI objects. No per-frame GDI object leak was found; `GDI-001` is the redundant compatible-DC creation on owner-draw measurement calls.
- **Layered upload:** Every drawn frame calls `UpdateLayeredWindow` over the full `SIZE { cx: buf_w, cy: buf_h }` (`src/overlay/render.rs:447-467`), even when only a sub-region changed, then re-asserts topmost `SetWindowPos` with `NOMOVE|NOSIZE` when geometry is unchanged (`:468-488`). This is a valid correctness design and not a defect; it is the primary optimization opportunity in Pass F.
- **Text / marquee:** Text rasterization uses `TextScratch` and cached UTF-16 buffers; `gdi::draw_string` reuses its thread-local buffer (`src/gdi.rs:148-168`), and `pill_text_from_track` computes text fields once per track content (`src/overlay/render.rs:2333-2338`) with marquee strips cached under the font/DPI invalidation rules. No confirmed per-frame allocation finding was raised beyond `GDI-001` and the copy-log UI-thread issue (`COPY-001`).
- **Artwork decode and palette:** Decode is bounded by byte and dimension caps and occurs on the SMTC worker with `art_generation` ordering (`src/smtc.rs:2445,3241-3244`, overlay `art_generation` handling); palette caching is capped at 256 (`src/smtc.rs:4493-4532`). No stale-decode overwrite bug was confirmed in the trace.
- **Order-of-magnitude estimate (not a measurement):** For a typical compact pill at 96 DPI, a drawn frame touches on the order of tens to low hundreds of Win32/GDI calls and uploads a full layered surface of roughly width × height × 4 bytes; on 150–300% DPI the upload grows quadratically with scale. The copy-logs operation at the 64 MiB cap can allocate on the order of 300 MiB peak (roughly 64 MiB UTF-8 text + 128 MiB UTF-16 buffer + 128 MiB clipboard block) and block the UI thread for the duration of the synchronous read/convert/copy in `COPY-001`. These are order-of-magnitude estimates from the code paths, not timings collected in this headless audit.
- **C3 improvement direction:** Pass F P1-01 proposes measuring and prototyping partial/dirty-region layered uploads and no-change-frame suppression; P1-02 covers O(1) clock catch-up (`CLOCK-001`) and morph geometry bounds (`MORPH-001`); P0-03 covers off-UI-thread copy-log staging (`COPY-001`).

---

# Depth Pass D — Architecture, Structure, Dependencies, Docs

- **D1 module boundaries — clean by trace.** The pill is passive (no click targets, focus, or keyboard input; event paths in `src/overlay/mod.rs` are display-only). The SMTC worker emits `MediaEvent`s over bounded `mpsc` (`src/main.rs:1128-1160`); only the UI thread owns Win32 windows. `main_window.rs` is the config writer; settings changes go to the overlay via push functions and the positioner sends `POSITION_MSG` results rather than reloading config (`positioner.rs` never calls `Config::load`). Cross-thread wakeups use `PostMessage` (e.g., `repost_if_pending`, `src/overlay/mod.rs:2735-2738`), not blocking `SendMessage` from the worker. No invariant violation found.
- **D2 dead code / drift — clean by trace.** No TODO/FIXME/XXX/HACK or `todo!`/`unimplemented!` markers were found outside tests; no stale `#[allow(dead_code)]` masking a functional gap was found. `allow` attributes observed are for clippy argument-count/unsafe-function conventions and documented small Win32 boundaries, not suppression of warnings that hide a bug. Duplicate overlay/main-window text-rendering logic was traced and no divergent fix/regression finding was confirmed beyond `POS-001`'s literal.
- **D3 error handling — clean except COPY-002.** `unwrap`/`expect`/`panic!` outside tests are confined to proven-invariant or logging/utility contexts; initialization/load/save failures have logged degraded paths (config defaults, SMTC unavailable/worker failure, reparse failures), and GUI failure paths log or surface via tray notes. `COPY-002` is the one user-visible error-collapse finding.
- **D4 panic/unwind safety — clean by trace.** Rust callbacks invoked across `extern "system"`/COM boundaries are wrapped or panic-contained at the boundary: `guarded_wndproc` (`src/winutil.rs:340,361,376`; used in `main_window.rs:7340-7347`, `positioner.rs:430`), provider entry/`catch_uia` (`src/accessibility.rs:204-209`), picker/duration dialog callbacks (`duration_dialog.rs:384`, picker callbacks), and worker exit paths. No unwinding panic path across FFI was found.
- **D5 concurrency/atomics — clean by trace.** Atomic statics use Acquire/Release or SeqCst where ordering matters; `Relaxed` loads/stores are confined to counters/log rate-limit state/wake latch/handle values where no participant depends on ordering of other memory. No COM object crosses threads. Frame-clock wait uses `WaitForMultipleObjects` with a stop handle; worker/supervisor shutdown is bounded and documented. No race finding was confirmed.
- **D6 testability — improvements proposed, not defects.** Existing coverage includes config round-trip/conflict, metadata cap/filtering, thumbnail/decode caps, dedup/coalescing, morph geometry/springs, frame clock, atomics, and queue caps (700 tests passed). Pass F P2 items add pure seams/tests for the split focus state, config-example drift, and copy-log error mapping.
- **D7 dependency hygiene — clean.** `Cargo.toml` dependencies/features are used by compiled code; `cargo tree -d` reports only the documented `syn` v2/v3 pair; `deny.toml` allowlist/skip configuration is satisfied by `cargo deny check` (**Verified**). No unused production dependency or advisory-policy gap was found; Pass F adds no runtime dependency.
- **D8 docs/config drift — clean except POS-001 copy.** `config.example.toml`, `docs/configuration.md`, `README.md`, and `AGENTS.md` match current keys/defaults/behavior in the audited paths; `config.rs` unknown-key preservation and additive settings are documented consistently. `POS-001` is a visible source-string encoding defect, not doc/config drift. No doc mismatch was found requiring a separate Medium finding.
- **D9 repo hygiene — clean.** CI `.github/workflows/ci.yml` runs fmt, clippy, test, release build, cargo-audit/cargo-deny, quality metrics, cargo-machete, and mutation checks consistent with the local gate; `target/` and packaging outputs are gitignored; dual-license files `LICENSE-APACHE` and `LICENSE-MIT` are present. No tracked build artifact found.

---

# Depth Pass E — Scenario Walkthroughs (all 14)

Each trace names the modules involved and records clean/finding status. GUI execution was not performed; all runtime observations below are **Reasoned but not executed** with exact code paths, expected log lines, and reproduction steps for the maintainer. Baseline test results that directly cover logic are **Verified** (see Baseline Verification).

### Scenario 1 — Cold start, no media

- **Modules:** `main.rs`, `logging.rs`, `autostart.rs`, `smtc.rs`, `events.rs`, `overlay/mod.rs`, `main_window.rs`.
- **Trace:** Startup initializes crash handlers/logging, acquires the singleton, loads config, starts the SMTC worker/forwarder, and creates the overlay/main windows. With no SMTC session, the overlay remains in its idle state; when a media app starts, worker events transition it to now-playing; when the session disappears, it returns to idle. Start/stop ×3 within 2 s goes through the same debounced/coalesced session path (`src/smtc.rs:1286-1314`).
- **Status:** Clean.
- **Basis:** **Reasoned but not executed**.
- **Reproduction / expected logs:** Launch plainly (live log truncates at startup by design), confirm idle pill with no media; start/stop a media app three times quickly. Expect session resolve/debounce lines and one `track changed | …` per actual track emission, with no duplicate `track emit skipped | reason=placeholder | source=…` for stable metadata; no crash or stuck pill.

### Scenario 2 — Churn storm

- **Modules:** `smtc.rs`, `events.rs`, `main.rs`, `overlay/mod.rs`.
- **Trace:** `handle_signal` (`src/smtc.rs:1286-1314`) logs `SMTC SessionsChanged/CurrentSessionChanged (debounced)` once when setting `sessions_pending`, then `(coalesced)` for subsequent session signals before flush. Churn window logic (`src/smtc.rs:3535-3550`) inserts a cool-down into `excluded_sources` when the threshold is reached and logs the WARN; excluded session events do not emit `track changed`/`playback state changed` while on cool-down. A compliant source's events still flow through the normal emission gates (`src/smtc.rs:2341,2444,3235`).
- **Status:** Clean — contract matches `AGENTS.md`.
- **Basis:** **Reasoned but not executed**.
- **Reproduction / expected logs:** Run a session-churning app at roughly 20 sessions in 8.5 s (e.g., Riot Client behavior). Expect one `SMTC SessionsChanged/CurrentSessionChanged (debounced)` per burst with `(coalesced)` lines between; one WARN containing `is churning sessions` and `excluding it from tracking` when the cool-down trips; no `track changed` or `playback state changed` line naming the churning source while excluded. A second compliant media app must still produce its own `track changed | …` during that window.

### Scenario 3 — Hostile metadata live trace

- **Modules:** `smtc.rs`, `events.rs`, `overlay/render.rs`, `overlay/mod.rs`, `main_window.rs`, `logging.rs`.
- **Trace:** Hostile strings are constrained at ingestion by `cap_meta` (`src/smtc.rs:5069-5099`, cap `:5138`, stripping `display_unsafe` `:5121-5136`), with unit tests for C0/C1/DEL/bidi/ZWJ/combining/RTL/256-cap (`src/smtc.rs:6242-6284,6486-6573`; **Verified** by baseline tests). Thumbnail streams are constrained before decode (`MAX_THUMBNAIL_BYTES` 4 MiB, dimension cap 4096, zero/corrupt rejection via `with_decoded_art` `src/smtc.rs:4843-4849`), and in-flight/retained artwork budgets prevent accumulation. `art_generation` ordering in the event/overlay path filters reordered stale decodes for the same identity (`src/smtc.rs:3210-3212,3241-3242`; `overlay/mod.rs` art generation handling). No crash, truncation, or stale-overwrite finding was confirmed.
- **Status:** Clean.
- **Basis:** **Reasoned but not executed** (metadata/decode unit tests **Verified**).
- **Reproduction / expected logs:** Feed a test SMTC session with a 100 KiB title, embedded NUL, lone-surrogate/UTF-16 edge input, emoji/ZWJ, RTL letters, ANSI/C1 controls, an all-control title, zero-byte thumbnail, 20000×20000 declared JPEG, and corrupt thumbnail, then two rapid tracks in reverse decode order. Expect bounded/sanitized display, placeholder for invalid art, rejection log lines such as `artwork decode rejected …` (`src/smtc.rs:4849`) and thumbnail size rejection (`src/smtc.rs:5571`), no crash, and the newer track/art not overwritten by a late stale decode.

### Scenario 4 — Playback-control storm

- **Modules:** `smtc.rs`, `events.rs`, `overlay/mod.rs`, `overlay/render.rs`.
- **Trace:** Worker state merges playback/timeline changes and emits `playback state changed | state=… | source=…` (`src/smtc.rs:2341,2950`); progress is clamped to `[0, 1]` in `overlay/mod.rs:3249,3809`, so `duration = 0` and `position > duration` cannot divide-by-zero or draw outside the bar. Play/pause/seek bursts revalidate/coalesce through the worker loop; no event-loss path that strands the pill on stale state was confirmed.
- **Status:** Clean.
- **Basis:** **Reasoned but not executed**.
- **Reproduction / expected logs:** Issue 50 play/pause/seek events in 2 s through a test media app. Expect coalesced/debounced state changes, final playback state matching the last event, progress bar clamped at 0%/100%, and no crash/NaN/overflow in rendering. Log `playback state changed | state=… | source=…` for actual state transitions.

### Scenario 5 — Hover storm

- **Modules:** `overlay/mod.rs`, `overlay/morph.rs`, `overlay/frame_clock.rs`, `overlay/render.rs`.
- **Trace:** Overlay hover handling updates expansion/dismiss state; springs are computed in `morph.rs` with bounded clamps (except the vertical geometry asymmetry recorded as `MORPH-001`); `FrameClock` is a single clock per overlay, `ensure_anim_timer` avoids double-arming (`src/overlay/mod.rs:2166-2185`), and hidden phases skip per-tick work except the auto-hide watchdog (`:3754-3768`). `tick` handles stale queued ticks after hide; hover tests cover settle/overshoot. No oscillation, double-timer, or unescapable-stuck state was confirmed.
- **Status:** Clean.
- **Basis:** **Reasoned but not executed**.
- **Reproduction / expected logs:** Move the mouse in/out of the pill 10 times in 2 s, then park at the edge. Expect springs to settle without oscillation, one animation timer/clock with no repeated timer arming, dismiss/re-entry to cancel cleanly, and the pill never ending hidden/stuck. No specific log line is required for normal hover; use debug logging for timer-retry paths if needed.

### Scenario 6 — DPI changes

- **Modules:** `overlay/mod.rs`, `overlay/render.rs`, `main_window.rs`, `gdi.rs`, `positioner.rs`, `accessibility.rs`, `process_picker.rs`.
- **Trace:** `refresh_fonts` (`src/overlay/mod.rs:1897-1908`) rebuilds `FontProvider` on DPI change and invalidates scroll/marquee/font-keyed caches; DIB bounds shrink/reallocate with hysteresis (`:1903-1908`). Main window `on_dpi_changed` rebuilds listbox/menu fonts (`src/main_window.rs:1795-1820`) and appearance brushes (`:2332-2342`). Positioner recreates its scaled pen on `WM_DPICHANGED` (`src/positioner.rs:535,547-549`). Old RAII-owned handles drop with replacements; artwork/thumbnail/palette caches remain bounded. No leak or retained stale-font cache was confirmed.
- **Status:** Clean.
- **Basis:** **Reasoned but not executed**.
- **Reproduction / expected logs:** Move the pill between 100% and 150% monitors, trigger a systemwide DPI change while running, and change DPI with the maximized window + history listbox open. Expect fonts/bitmaps to recreate cleanly, text not clipped, no stale layout, no handle-count growth (measure externally), and debug log `DPI changed to …` (`src/main_window.rs:1796`) where applicable.

### Scenario 7 — Multi-monitor + fullscreen toggles

- **Modules:** `overlay/fullscreen.rs`, `overlay/mod.rs`, `overlay/render.rs`, `positioner.rs`, `main_window.rs`.
- **Trace:** Display enumeration and target resolution feed `decide_layout` (`src/overlay/fullscreen.rs:840`), `effective_position_rect` (`:794`), and `anchor_unchanged` (`:806`); `fullscreen_candidate_rect` (`:718`) identifies fullscreen foreground windows; placement clamps to the work area/monitor edges. The positioner defines snap thresholds and its instruction/pen geometry (`src/positioner.rs:28-40`) and the overlay consumes the committed position via messages without reloading config. Display topology/foreground changes re-run layout; no off-screen orphan path was confirmed. `POS-001` is visible positioner instruction text only, not placement math.
- **Status:** Findings filed: `POS-001` (when the positioner window is visible, its instruction copy shows mojibake; positioning behavior itself clean).
- **Basis:** **Reasoned but not executed**.
- **Reproduction / expected logs:** Place the pill on a secondary monitor with different scaling, drag/move it across monitors and screen edges, toggle fullscreen apps on each display, toggle fullscreen on/off five times rapidly, and place the pill straddling two monitors. Expect clamping on-screen, layout/fullscreen transitions per `decide_layout`, no lost/off-screen pill, and positioner copy to read `Drag / arrows · Enter saves · Esc cancels` after `POS-001` is fixed.

### Scenario 8 — Config torture battery

- **Modules:** `config.rs`, `winutil.rs`, `main_window.rs`, `logging.rs`.
- **Trace:**
  - (a) Corrupt/binary `config.toml` at startup: load retries bounded reads, logs failure, falls back to defaults, and does not overwrite original bytes (`src/config.rs:618-723`; test `partially_invalid_section_disables_persistence_and_preserves_original_bytes` at `:1444`).
  - (b) Unknown keys survive settings save: unknown fields are stored in `unknown: toml::Table` (`src/config.rs:114,270,415,436`) and tested (`:1339`).
  - (c) Invalid enum/out-of-range values are normalized/clamped (`:640-645,1009`); unknown fields are logged via `warn_unknown_keys` (`:1194`); no silent-default-without-log path was confirmed.
  - (d) 10 MB config exceeds `MAX_CONFIG_BYTES` (1 MiB, `src/config.rs:63`) and is rejected from declared/read length without buffering unboundedly (`:618,664-723`), preserving the original.
  - (e) External hand-edit while running conflicts on save revision check and is not clobbered (`save_checked_conflicts_on_an_external_known_value_edit` `:1620`; unknown-field conflict test `:1665`; atomic replace in `src/winutil.rs`).
  - (f) In-app/key-in-example drift: current keys/defaults match `config.example.toml`/docs; Pass F P2-01 adds an automated drift test.
- **Status:** Clean.
- **Basis:** **Reasoned but not executed** (config tests **Verified** by baseline `cargo test`).
- **Reproduction / expected logs:** Replace config with binary/garbage; start app and observe logged load failure and unchanged file bytes. Add unknown keys, change a setting in-app, verify unknown keys remain. Use out-of-range/invalid enum values and check log fallback. Use a 10 MB file and verify rejection without overwrite. Hand-edit a known/unknown key while running then save in-app and expect a conflict log/refusal rather than clobbering.

### Scenario 9 — Rapid restarts

- **Modules:** `main.rs`, `logging.rs`, `smtc.rs`, `winutil.rs`, `autostart.rs`.
- **Trace:** Singleton acquisition uses the mutex/security setup and fail-closed path (`src/main.rs:385-421,533-563,631`); in-app restart hands off the guard through `relaunch_with_guard` (`:831`) and the bounded/sync handoff slot (`:965`). Mutex abandonment after process kill allows clean reacquisition; second instances exit silently and do not touch log/config (`:1049-1053`). Crash/panic path writes bounded `crash.log` through the retained-handle CAS path (`:107-153,346-370`), which is allocation-free and cannot grow unbounded. Restart boundary logging is preserved by `logging.rs:47-62`.
- **Status:** Clean.
- **Basis:** **Reasoned but not executed**.
- **Reproduction / expected logs:** Launch and kill the process five times in 10 s (each after ~2 s). Expect each relaunch to acquire cleanly with no stale mutex blocking, no orphaned tray icon/window, and (for in-app Restart actions) a `===== restarted via the Settings 'Restart app' action at … =====` boundary line in `log-Live.log`; plain launches truncate the live log by design. Trigger a panic and confirm one sanitized entry in `crash.log` without recursive panic/unbounded growth.

### Scenario 10 — Display topology changes

- **Modules:** `overlay/fullscreen.rs`, `overlay/mod.rs`, `main_window.rs`, `positioner.rs`.
- **Trace:** Display enumeration and target resolution drive layout/placement; monitor removal/sleep-wake re-resolves a live target and clamps the pill to available work area (`effective_position_rect`, `decide_layout`, `fullscreen_candidate_rect`). Resolution change while maximized reflows layout/render using DPI/font/bitmap refresh paths. No path keeps a stale dead-monitor coordinate after re-resolution was confirmed.
- **Status:** Clean.
- **Basis:** **Reasoned but not executed**.
- **Reproduction / expected logs:** Sleep/wake monitors with the pill visible, unplug the monitor holding the pill, and change resolution/DPI while the maximized window is open. Expect pill repositioned on a live monitor/work area, no stuck off-screen window, and maximized content reflow without clipping.

### Scenario 11 — Long-run log growth

- **Modules:** `logging.rs`, `main.rs`, `smtc.rs`, `main_window.rs`, `config.rs`.
- **Trace:** `log-Live.log` is capped at `LIVE_LOG_CAP` = 64 MiB (`src/logging.rs:15,171-173`); startup truncation is intended, and in-app restart append is bounded by the same cap (`:47-62`). Write failures are rate-limited to one `crash.log` report per 30 s (`:160-169,235-252`). `crash.log` is capped at 8 MiB (`src/main.rs:90`) with allocation-free CAS byte reservation (`:107-153`); no rotation exists, so growth stops at the cap. Order-of-magnitude estimate (not measured): typical debug-line logging at 1–10 lines/s and a few hundred bytes/line writes on the order of tens of MB/day at the high end, reaching the 64 MiB cap in days; release/info traffic is much smaller because debug lines are filtered.
- **Status:** Clean for boundedness; retention-policy question recorded in Risk Register `R-04`.
- **Basis:** **Reasoned but not executed**.
- **Reproduction / expected logs:** Run a long session with event churn and inspect `log-Live.log` line count/size upward trend; once near 64 MiB, further appends stop without error spam; trigger repeated panics/crashes and verify `crash.log` stops at 8 MiB. Use Settings **Copy logs** after long run (note `COPY-001`/`COPY-002`).

### Scenario 12 — Tray lifecycle + Explorer restart

- **Modules:** `main_window.rs`, `winapi.rs`, `winutil.rs`, `autostart.rs`, `main.rs`.
- **Trace:** `TaskbarCreated` is registered/handled (`src/main_window.rs:7353-7356`, `5881-5885`), re-adding the tray icon after Explorer restarts (`install_tray_icon` `:5852`, `remove_tray_icon` `:5893-5898` with `NIM_DELETE`). Tray menus use `TrayPopupMenu` RAII (`:6054-6075`), so rapid open/close cannot leak/destroy menus twice; exit removes the icon before window destroy (`:4962`). Autostart writes/deletes only the app's own HKCU Run value (`src/autostart.rs:9,115`), and `StartupApproved` is read-only with drift logging (`:150-205`), never overwritten.
- **Status:** Clean.
- **Basis:** **Reasoned but not executed**.
- **Reproduction / expected logs:** Restart Explorer and confirm the tray icon reappears; open/close the tray menu rapidly; exit while the menu is open; toggle Start on login and inspect HKCU `Run` value only. Expect no orphaned tray icon/menu, only WinGlance's own `Run` value changed, and a warning line containing `start-on-login drift: StartupApproved marks WinGlance` if Task Manager's startup toggle disagrees.

### Scenario 13 — Shutdown ordering

- **Modules:** `main.rs`, `main_window.rs`, `overlay/mod.rs`, `positioner.rs`, `accessibility.rs`, `smtc.rs`, `logging.rs`, `winutil.rs`.
- **Trace:** Normal process shutdown stops producers, joins forwarder/supervisor, reports stranded events (`N buffered event(s) dropped at shutdown (queues were not fully drained)`, `src/main.rs:1543-1545`), and destroys windows (`:1548-1554`). Main `on_destroy` removes tray icon, frees artwork/icon blits, kills timers, destroys tooltip (`src/main_window.rs:4960-4978`). `WM_ENDSESSION`/`WM_QUERYENDSESSION` is handled in the main window proc (`:7354-7366`). Overlay frame clock drops/stops its thread (`src/overlay/frame_clock.rs:112-133`); UIA provider state is window-owned and degrade-safe. In-app restart preserves `log-Live.log` with boundary (`src/logging.rs:47-62`); hard kill leaves no cleanup path but live log is truncated on plain relaunch (intended), and no user-data deletion occurs outside that allowed live-log exception.
- **Status:** Findings filed: `TOOLTIP-001` for the close-to-tray hide path (`on_close`, `src/main_window.rs:4694-4712`), which hides the maximized window and kills the tooltip timer without hiding an active tooltip. Process teardown/normal tray exit paths are otherwise clean.
- **Basis:** **Reasoned but not executed**.
- **Reproduction / expected logs:** For each exit path — tray exit with media playing, with Settings open, with maximized window open, with an artwork decode in flight — verify clean exit and log tail. Test `WM_ENDSESSION`/shutdown while running; hard-kill and relaunch to confirm live-log truncation on plain launch; use in-app Restart and confirm the restart boundary line. Separately, show a history tooltip, close the maximized window to tray, and verify the tooltip disappears (currently expected to fail per `TOOLTIP-001`). If queues held events at process exit, expect `N buffered event(s) dropped at shutdown (queues were not fully drained)`.

### Scenario 14 — History window long-run

- **Modules:** `main_window.rs`, `overlay/mod.rs`, `palette.rs` (via worker), `winutil.rs`.
- **Trace:** History is capped at `HISTORY_CAP = 400` (`src/main_window.rs:155,1713`); overflow drops the oldest entry (`:1218-1221`), entries precompute nine cells (`:1185-1188`), and listbox synchronization happens in `push_history` (`:2601`) without an O(n²) full rebuild. Per-session source state uses bounded LRU/caps (`SourceIdentity` state LRU, `overlay` track cache bounded, palette cap 256 in `src/smtc.rs:4493-4532`). Tooltip lookups use listbox `LB_ITEMFROMPOINT`/`LB_GETITEMRECT` and entry lookup (`src/main_window.rs:2063-2097,2166-2181`), bounded by the visible/held entries. No unbounded listbox/history growth or quadratic append was confirmed.
- **Status:** Clean.
- **Basis:** **Reasoned but not executed**.
- **Reproduction / expected logs:** Feed 100s of sessions through media churn; observe history listbox item count stays bounded at header + 400 entries with oldest evicted, scrolling remains responsive, and memory/handle counts stay stable externally (not measured headless). Tooltip dwell/hover works on old/new rows; close-to-tray tooltip issue is tracked under `TOOLTIP-001`.

---

# Depth Pass F — Perfect-State Enhancement Program

**Already-present protections (acknowledged, not re-proposed as missing):** typed RAII primitives (`OwnedBrush`, `OwnedFont`, `DcGuard`, `SelectedObjectGuard`, `FontProvider`, `DibCache`, `TextScratch`, `FrameClock`, `TrayPopupMenu`, `WinHttpHandle`); atomic verified config save with conflict detection and unknown-key preservation; bounded channels and per-window event queue caps with drop-oldest/protected-signal policy; palette cap, history cap, track/session caps, thumbnail/decode/artwork byte caps; bounded crash.log (8 MiB) and live-log cap (64 MiB); guarded WNDPROC/COM/UI Automation panic boundaries; bounded reparse-safe I/O. The program below targets remaining gaps, hardening, and measurable improvements. Every proposal preserves the single-exe, additive-config, and no-telemetry rules; behavior-changing proposals are aligned with Section 2 findings.

### P0 — Class-preventing architecture/hardening

- **[P0-01] `src/winutil.rs` + `src/gdi.rs` + `src/positioner.rs` + `src/process_picker.rs` — Extend the typed RAII ownership vocabulary to remaining manual GDI/USER sites (thread-local reusable measurement DC owned by an RAII wrapper, guarded font selection, and any remaining manual create/select/delete paths); prevents the whole resource-leak and delete-while-selected/handle-starvation bug class, and removes the per-measurement compatible-DC creation from GDI-001; (effort M; public-surface impact: preserved — internal Rust-only helpers, no Win32/config/CLI/UI behavior change).**
- **[P0-02] `src/main_window.rs` + `src/accessibility.rs` — Split Settings keyboard focus from pointer hover into separate state, paint/snapshot from the correct states, and make UIA `HasKeyboardFocus` authoritative for keyboard focus only; prevents the accessibility state-conflation bug class where pointer movement falsely reports focus or erases the keyboard cursor (A11Y-001); (effort M; public-surface impact: preserved — no config/CLI change; UIA properties now match documented meaning, a deliberate correctness fix).**
- **[P0-03] `src/main_window.rs` — Move Copy logs snapshot read, UTF-16 conversion, and preparation off the UI thread with request generation/cancellation and typed completion posted back to the UI; keep clipboard ownership/hand-off on the UI thread and bound the snapshot; prevents the whole UI-thread freeze/memory-spike and stale-result-overwrites-newer-request bug class (COPY-001/COPY-002), (effort M/L; public-surface impact: preserved — same Settings action/success feedback, asynchronous pending behavior and clearer error messages).**
- **[P0-04] `src/winutil.rs` + `src/main_window.rs` + `src/positioner.rs` + `src/process_picker.rs` + `src/duration_dialog.rs` — Harden the `GWLP_USERDATA` window-state contract into a typed, single-owner teardown wrapper and add focused tests for every window class's destroy/re-entrant-`WM_NCDESTROY` path; prevents the double-free/use-after-free/stale-state-pointer bug class at window teardown while keeping existing `StateClaim`/`set_window_state`/`release_window_state` behavior compatible; (effort M; public-surface impact: preserved).**

### P1 — Measurable performance/quality wins

- **[P1-01] `src/overlay/render.rs` + `src/overlay/mod.rs` — Prototype and measure dirty-rect/partial layered-window upload (`UpdateLayeredWindowIndirect`) or a cached unchanged-frame fast path, and skip no-change invalidations; order-of-magnitude target: replace full W×H×4-byte uploads with changed regions on marquee-only/pulse frames (estimate, not a measurement); keeps text/artwork cache invariants; (effort L; public-surface impact: preserved).**
- **[P1-02] `src/overlay/frame_clock.rs` + `src/overlay/morph.rs` — Replace the per-period catch-up loop with O(1) missed-deadline arithmetic (CLOCK-001), validate/clamp morph vertical geometry consistently or bound the slot if overshoot is intentional (MORPH-001), and add long-suspend and out-of-range progress tests; prevents timer-thread recovery spin and off-body symbol geometry; (effort S; public-surface impact: preserved — valid-cadence behavior is unchanged; only defensive bounds for out-of-range geometry and recovery timing change).**
- **[P1-03] `src/main_window.rs` — Centralize tooltip show/hide lifecycle across close-to-tray hide, restore, pane switch, and destroy so every window-hide path calls `hide_track_tooltip` and clears hover state; fixes TOOLTIP-001 and prevents the stale/ghost-tooltip class; (effort S; public-surface impact: preserved, tooltip correctly disappears on hide).**
- **[P1-04] `src/main_window.rs` — Return a typed Copy logs error (file read/too large vs clipboard busy/write failure) and show distinct user-facing tray notes while keeping detailed debug logs; prevents misleading recovery advice (COPY-002); (effort S; public-surface impact: changed error copy only; success path preserved).**
- **[P1-05] `src/overlay/render.rs` + `src/events.rs` — Evaluate a bounded per-DPI scaled-artwork cache (count + byte budget integrated with retained artwork caps, invalidated on DPI/palette/art change) only after profiling `draw_art_scaled` confirms it is hot; order-of-magnitude estimate: removes repeated software scaling/cropping work on unchanged cover at high DPI at the cost of a few MB of bounded cache; (effort M; public-surface impact: preserved).**
- **[P1-06] `src/main.rs` + `src/logging.rs` — Keep crash.log's 8 MiB cap as the no-deletion default; add an opt-in/diagnostic retention review (documented cap behavior + maintainer-approved retention policy) rather than implicit rotation, because deleting/rotating user files would conflict with AGENTS.md's no-delete rule absent an explicit exception; prevents unbounded growth without creating a data-loss class; (effort S; public-surface impact: preserved unless the maintainer explicitly approves a changed retention policy).**

### P2 — Maintainability, tests, docs, hygiene

- **[P2-01] `src/config.rs` + `config.example.toml` + docs/test harness — Add an automated test that validates every `Config`/defaults key against `config.example.toml` and docs/configuration.md, including additive keys and unknown-key preservation; prevents the documentation/config drift class (D8) by construction; (effort S; public-surface impact: preserved).**
- **[P2-02] `src/overlay/morph.rs` + `src/main_window.rs` + `src/smtc.rs` — Extract pure seams for morph geometry clamping, settings focus/hover transition rules, and dedup/coalescing decisions, and add table-driven unit tests covering edge cases (hover/focus separation, out-of-range progress, zero/oversized metadata); prevents regression class where UI logic is only testable via live desktop; (effort M; public-surface impact: preserved).**
- **[P2-03] `src/positioner.rs` + CI/docs — Fix the POS-001 literal with an encoding-regression test and extend CI/static checks to catch UTF-8 mojibake in source UI strings; prevents visible text-corruption regressions; (effort S; public-surface impact: preserved except corrected visible text).**
- **[P2-04] `src/main_window.rs` + `src/accessibility.rs` + docs — Add UIA/settings focus-state tests and document the focus-vs-hover distinction plus copy-log/tooltip behavior in the relevant docs; causes the accessibility contract to remain testable and reviewable; (effort S; public-surface impact: preserved).**

**Pass F family coverage:** (1) RAII wrappers for GDI objects are extended by P0-01; (2) the bounded/drop-oldest event channel already exists (`sync_channel` caps and `enforce_queue_cap`), so this program retains it and adds regression tests through P2-02; (3) artwork decode already runs on the SMTC worker with an `art_generation` ordering watermark and bounded in-flight/retained artwork budgets, so no off-thread decode refactor is proposed—P2-02 adds ordering tests; (4) atomic verified config save already exists, covered by baseline tests and P2-01 drift validation; (5) the typed single-owner `GWLP_USERDATA`/teardown wrapper is P0-04; (6) allocation-free render fast path/cached text rasterization is served by existing `TextScratch`/scratch buffers plus P1-01's no-change/partial-upload work; (7) bounded per-DPI scaled-artwork cache is P1-05; (8) palette caching already exists (`PALETTE_CACHE_CAP = 256`); (9) timer/invalidate coalescing is served by the single frame clock/tick dirty checks plus P1-01 and CLOCK-001; (10) crash.log is already bounded at 8 MiB, and P1-06/deferred rotation explicitly avoids an unapproved deletion policy; (11) the per-session history cap already exists (`HISTORY_CAP = 400`, Risk Register R-01); (12) test seams are P2-02, config-example drift validation is P2-01, CI/static checks are P2-03/P2-04, and doc/risk maintenance is covered by R-04/R-05/R-07 and P2-04.

---

# Findings Summary Table

| ID | Severity | Area | Location | Issue (one line) | Scenario | Basis |
|---|---|---|---|---|---|---|
| A11Y-001 | Medium | Pass D / Accessibility | `src/main_window.rs:1395,4583-4605,7847-7897,8119-8145,8976-8990,9046-9048`; `src/accessibility.rs:164-172,424-439` | Pointer hover and keyboard focus share `settings_hover`, so UIA reports hover as keyboard focus and pointer leave clears the keyboard cursor. | Settings keyboard/pointer interaction with UIA query | Reasoned but not executed |
| POS-001 | Medium | Pass D / UI text | `src/positioner.rs:37`; rendered `src/positioner.rs:598-599` | Positioner instruction displays mojibake `Â·` instead of a middle dot. | 7 | Reasoned but not executed |
| COPY-001 | Medium | Pass C / UI-thread performance | `src/main_window.rs:5064-5116` (`:5066,:5073,:5082,:5091`) | Copy logs synchronously reads the 64 MiB log, widens to UTF-16, allocates/copies clipboard data on the UI thread. | 11, Settings diagnostics | Reasoned but not executed |
| COPY-002 | Low | Pass D / Error UX | `src/main_window.rs:5064-5107,7200-7208` | All Copy logs failures collapse to one misleading "clipboard may be busy" note. | 11, Settings diagnostics | Reasoned but not executed |
| TOOLTIP-001 | Low | Pass E / Hide lifecycle | `src/main_window.rs:4694-4712,2257-2281,1997-2156,5026-5058` | Close-to-tray hides window and kills tooltip timer without hiding an active track tooltip. | 13, 14 (close-to-tray) | Reasoned but not executed |
| GDI-001 | Low | Pass B / GDI performance | `src/gdi.rs:173-202` (`:189,:193`); callers `src/main_window.rs:8208-8232` | `string_width` creates/deletes a compatible DC on every owner-draw tray-menu measurement and can return 0 under handle pressure. | 12 (tray menu measure/open) | Reasoned but not executed |
| CLOCK-001 | Low | Pass C / Frame timer | `src/overlay/frame_clock.rs:150-188` (`:181-183`) | Missed-deadline catch-up loop is O(elapsed period), spinning after long sleep/modal stall. | 10 (sleep/resume), modal stalls | Reasoned but not executed |
| MORPH-001 | Low | Pass C / Morph geometry | `src/overlay/morph.rs:686-721` (`:714-715` vs `:718`) | Vertical symbol interpolation uses unclamped `progress.height` while horizontal terms clamp. | 5, 6 (morph animation) | Reasoned but not executed |

---

# Major Refactors Table

| ID | Refactor | Behavior change? | Modules touched | Effort | Priority (P0/P1/P2) | Why it matters |
|---|---|---|---|---|---|---|
| MR-01 | Extend typed RAII wrappers to remaining manual GDI/USER ownership sites; fix GDI-001 measurement DC churn | No (except robustness under handle pressure) | `winutil.rs`, `gdi.rs`, `positioner.rs`, `process_picker.rs` | M | P0 | Makes leak and delete-while-selected classes structurally impossible; removes per-measurement DC creation. |
| MR-02 | Split Settings pointer hover from keyboard focus; make UIA focus derive from keyboard state (A11Y-001) | Yes (corrected UIA/focus behavior; public surface preserved) | `main_window.rs`, `accessibility.rs` | M | P0 | Prevents accessibility state conflation where pointer hover lies about focus or erases keyboard cursor. |
| MR-03 | Off-UI-thread Copy logs pipeline with generation/cancellation and typed result (COPY-001/002) | Yes (asynchronous pending/error UX; action preserved) | `main_window.rs` (plus UI state/tests) | M/L | P0 | Prevents 64 MiB UI-thread stall/memory spike and gives truthful failure feedback. |
| MR-04 | Typed single-owner `GWLP_USERDATA` teardown contract and teardown tests | No | `winutil.rs`, `main_window.rs`, `positioner.rs`, `process_picker.rs`, `duration_dialog.rs` | M | P0 | Prevents double-free/UAF/re-entrant-destroy window-state bug class. |
| MR-05 | Partial/dirty-rect layered-window upload prototype + no-change-frame skip (P1-01) | No (visual parity) | `overlay/render.rs`, `overlay/mod.rs` | L | P1 | Cuts full-surface upload bytes/copy work on animation frames; measurable hot-path win. |
| MR-06 | O(1) frame-clock catch-up + morph geometry clamp/validation (CLOCK-001/MORPH-001) | No for valid runs; bounds invalid extremes | `overlay/frame_clock.rs`, `overlay/morph.rs` | S | P1 | Eliminates post-sleep spin and off-body symbol geometry. |
| MR-07 | Unified tooltip hide/show lifecycle across all window-hide paths (TOOLTIP-001) | Yes (tooltip now hides on close-to-tray) | `main_window.rs` | S | P1 | Prevents stale/floating tooltip after hiding main window. |
| MR-08 | Bounded per-DPI scaled-artwork cache after profiling (P1-05) | No | `overlay/render.rs`, `events.rs` | M | P1 | Removes repeated cover scaling at high DPI with a bounded memory ceiling. |
| MR-09 | Config-example/drift test, pure focus/morph/dedup seams, positioner encoding test (P2-01..04) | No | `config.rs`, `config.example.toml`, `overlay/morph.rs`, `main_window.rs`, `smtc.rs`, `positioner.rs` | S/M | P2 | Prevents docs/config drift and regressions in UI-only logic. |

---

# Risk Register

| ID | Area | Open question / suspected deliberate design | Why it matters | How to confirm (live step, expected log line, or maintainer decision) |
|---|---|---|---|---|
| R-01 | History retention | Is `HISTORY_CAP = 400` (`src/main_window.rs:155`) the intended product cap, with oldest-entry eviction (`:1218-1221`)? | Users with long sessions lose older history by design; if intentional it is not a bug, but an accidental cap would be a functional limitation. | Maintainer decision; or feed 401+ entries and confirm the oldest row drops while listbox stays responsive. |
| R-02 | Pill visibility / `start_in_tray` | Is the pill remaining visible while the maximized tracking window is open deliberate? Is `start_in_tray` default intentional for logon/no-popup behavior? | Affects how users find/exit the pill and whether both surfaces are expected simultaneously; documented intent must match actual tray/logon behavior. | Maintainer decision against `docs/configuration.md`/README and a live start/logon check; verify tray/hide expectations. |
| R-03 | Morph overshoot | Does the spring intentionally overshoot vertically, making `progress.height` unclamped at `src/overlay/morph.rs:718` deliberate, or should it match the clamped width terms? | `MORPH-001`'s clamp could remove an intended bounce or, if not intended, leave clipping at overshoot; cannot be decided headless. | Maintainer decision after viewing a slow-motion morph, expected visible bounce vs strict body-bounded symbol; then choose clamp vs bounded-overshoot fix. |
| R-04 | Crash log retention | `crash.log` stops accepting at 8 MiB (`src/main.rs:90,107-153`); no rotation/deletion. Is retaining earliest diagnostics until the cap intentional, or is rotation expected? | Rotation/deletion could conflict with AGENTS.md's "never delete user data" rule; unbounded growth is already prevented, but retention policy affects post-mortem usefulness. | Maintainer decision on retention policy; live check appending until 8 MiB and confirming appends stop. Do not add implicit deletion/rotation without an explicit exception. |
| R-05 | Startup autostart drift | `StartupApproved` is read-only and only logged as drift (`src/autostart.rs:150-205`); is that deliberate to avoid writing Explorer-managed state? | Users toggling startup in Task Manager see a mismatch that WinGlance deliberately does not correct; writing it could violate user expectations/OS ownership. | Maintainer decision; live toggle Start on login in Task Manager and observe `start-on-login drift: StartupApproved marks WinGlance …` log line. |
| R-06 | Documented `-FreshInstall` exception | `create_exe.ps1 -FreshInstall` deletes the app data tree when explicitly invoked by a developer; it is a documented manual-only exception, not an app-runtime path. | Auditors might mis-report it as a data-loss violation; keeping the exception limited to the script flag is essential. | Maintainer/release review confirms normal packaging/CI/runtime never passes `-FreshInstall`; keep AGENTS.md exception documented. |
| R-07 | `#[allow]` attributes | Are the observed `#[allow(clippy::too_many_arguments)]`/`#[allow(unsafe_op_in_unsafe_fn)]` attributes genuinely confined to small Win32/argument-convenience boundaries with no hidden warning? | An allow could mask a latent bug or evolve into cover for a wider unsafe region. | Source review/CI `-D warnings`; keep `allow` scoped to individual items and re-review new attributes. |

---

# Coverage Statement

## Per-pass accounting

- **Pass A (Security & threat model):** Clean — evidence: threat model stated above; A1–A8 evidence shows bounded/sanitized SMTC input, bounded/reparse-safe config/log I/O, atomic verified save with unknown-key preservation, fixed-path `ShellExecuteW`, fail-closed singleton, bounded log/crash paths, and panic-contained unsafe boundaries; no security/data-loss finding.
- **Pass B (Memory, GDI/USER handles & leaks):** Findings filed: **GDI-001** — evidence: per-measurement compatible-DC churn/robustness documented in inventory/bounds. Inventory/pairing/bounds completed; no unbounded cache, channel, history, or handle leak found by trace (runtime counts **Unable to verify** headless).
- **Pass C (Performance & hot paths):** Findings filed: **CLOCK-001**, **MORPH-001**, **COPY-001** — evidence: frame/timer/render/decode hot paths traced with order-of-magnitude estimates labeled as estimates; no frame-object leak or stale-decode finding confirmed.
- **Pass D (Architecture, dependencies, docs):** Findings filed: **A11Y-001**, **POS-001**, **COPY-002** — evidence: module invariants, panic boundaries, atomics, dependencies (`cargo tree -d`/`cargo deny check` **Verified**), and docs/config consistency checked; no other drift or unused-dependency finding.
- **Pass E (Scenario walkthroughs):** Findings filed: **POS-001** (scenario 7 positioner copy) and **TOOLTIP-001** (scenario 13 close-to-tray hide path) — evidence: all 14 scenario entries below are present and traced.
- **Pass F (Enhancement program):** Clean (no defect findings) — evidence: program delivered — P0-01 through P0-04, P1-01 through P1-06, and P2-01 through P2-04 in the required format, respecting single-exe/additive-config/no-telemetry constraints and acknowledging existing protections. No runtime dependency proposed.

## Per-scenario accounting

| Scenario | Status | Evidence / findings |
|---|---|---|
| 1. Cold start, no media | Clean — evidence | Idle/no-session and start/stop×3 trace clean; see Scenario 1 entry and expected `track changed \| …` / debounce behavior. |
| 2. Churn storm | Clean — evidence | Debounce/coalesce and churn cool-down trace match AGENTS.md; expected `SMTC SessionsChanged/CurrentSessionChanged (debounced)`, `(coalesced)`, and WARN `is churning sessions` / `excluding it from tracking`; see Scenario 2. |
| 3. Hostile metadata live trace | Clean — evidence | `cap_meta` cap/strip tests, 4 MiB/4096 decode caps, budget caps, and `art_generation` ordering traced; see Scenario 3. |
| 4. Playback-control storm | Clean — evidence | Playback coalescing and progress clamps (`overlay/mod.rs:3249,3809`) traced; see Scenario 4. |
| 5. Hover storm | Clean — evidence | Hover/spring/clock trace; single timer/clock invariant; `MORPH-001` is geometry edge case, not oscillation; see Scenario 5. |
| 6. DPI changes | Clean — evidence | Font/brush/DIB/pen rebuilds invalidate caches and drop old RAII handles; see Scenario 6. |
| 7. Multi-monitor + fullscreen toggles | Findings filed: POS-001 | Evidence: display/fullscreen/placement trace clean; visible positioner copy has mojibake `POS-001`; see Scenario 7. |
| 8. Config torture battery | Clean — evidence | Bounded load, defaults without overwrite, unknown-key preservation, conflict tests, atomic verified save; see Scenario 8. |
| 9. Rapid restarts | Clean — evidence | Singleton/handoff/abandonment and bounded crash-log path traced; see Scenario 9. |
| 10. Display topology changes | Clean — evidence | Display enumeration/target re-resolution and work-area clamping traced; see Scenario 10. |
| 11. Long-run log growth | Clean — evidence | 64 MiB live cap and 8 MiB crash cap traced; retention policy is Risk Register R-04; see Scenario 11. |
| 12. Tray lifecycle + Explorer restart | Clean — evidence | `TaskbarCreated`/`NIM_DELETE`/`TrayPopupMenu`/autostart own-key trace clean; see Scenario 12. |
| 13. Shutdown ordering | Findings filed: TOOLTIP-001 | Evidence: normal/process/restart paths clean; close-to-tray hide path leaves active tooltip per TOOLTIP-001; see Scenario 13. |
| 14. History window long-run | Clean — evidence | `HISTORY_CAP=400`, oldest eviction, precomputed cells, bounded state/caches traced; see Scenario 14. |
