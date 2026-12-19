use crate::autostart;
use crate::config::{Config, HorizontalPosition, LayoutMode, MonitorMode, SaveOutcome, VerticalPosition};
use crate::events::{
    COMPACT_POSITION_MSG, MEDIA_EVENT_MSG, MediaEvent, POSITION_MSG, PlaybackState, RESTART_RESULT_MSG, SourceIdentity,
    TOGGLE_MSG, TrackInfo, media_event_into_owned,
};
use crate::gdi::{FontProvider, draw_string, string_width};
use crate::localtime::{format_hms, local_now};
use crate::overlay::{
    EventQueue, OverlayPos, enumerate_displays_cached, invalidate_display_cache, preview_settings_change,
    set_capture_exclusion, set_click_through, set_dismiss_on_hover, set_duration, set_expand_compact_on_hover,
    set_fade_persistent_pill, set_glass_effect, set_glass_tuning, set_hide_for_auto_compact_sources, set_layout,
    set_pinned_source, set_positions, show_sample,
};
use crate::process_picker;
use crate::process_picker::{AUTO_SOURCES_RESULT_MSG, PICKER_RESULT_MSG, PINNED_SOURCE_RESULT_MSG};
use crate::smtc::{ControlCommand, ControlMailbox, Signal};
use crate::winapi::{
    create_dib_section, create_font, delete_object, global_free, insert_menu_item, invalidate_rect, is_window,
    kill_timer, menu_item_count, post_message, select_object, send_message, set_clipboard_data, set_menu_info,
    set_timer, set_window_pos, set_window_theme, shell_execute, track_popup_menu,
};
use crate::winutil::{StateClaim, release_window_state, set_window_state, wide, window_state};
use anyhow::{Context, Result};
use log::{debug, error, info, warn};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::thread;
use std::time::{Duration, Instant};
use time::OffsetDateTime;
use windows::Win32::Foundation::{COLORREF, HANDLE, HGLOBAL, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CAPTION_COLOR, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, AlphaBlend, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, BeginPaint, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_INFOBK, COLOR_INFOTEXT,
    COLOR_MENU, COLOR_MENUTEXT, COLOR_WINDOWFRAME, COLOR_WINDOWTEXT, CreateCompatibleDC, CreateSolidBrush,
    DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DeleteDC, EndPaint, FF_DONTCARE, FillRect, FrameRect,
    GetMonitorInfoW, GetStockObject, GetSysColor, GetSysColorBrush, HBITMAP, HBRUSH, HDC, HFONT, HGDIOBJ,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SYS_COLOR_INDEX,
    ScreenToClient, SetBkColor, SetTextColor,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Threading::{CreateEventW, GetCurrentThreadId, SetEvent, WaitForSingleObject};
use windows::Win32::UI::Accessibility::{
    ToggleState_Off, ToggleState_On, UIA_AutomationFocusChangedEventId, UIA_ButtonControlTypeId,
    UIA_CheckBoxControlTypeId, UIA_NamePropertyId, UIA_ToggleToggleStatePropertyId, UiaRaiseAutomationEvent,
    UiaRaiseAutomationPropertyChangedEvent, UiaReturnRawElementProvider, UiaRootObjectId,
};
use windows::Win32::UI::Controls::{
    DRAWITEMSTRUCT, MEASUREITEMSTRUCT, NMHDR, NMTTDISPINFOW, ODS_CHECKED, ODS_DISABLED, ODS_GRAYED, ODS_SELECTED,
    ODT_MENU, SetScrollInfo, ShowScrollBar, TOOLTIPS_CLASSW, TTF_ABSOLUTE, TTF_TRACK, TTM_ADDTOOLW, TTM_GETBUBBLESIZE,
    TTM_SETMAXTIPWIDTH, TTM_SETTIPBKCOLOR, TTM_SETTIPTEXTCOLOR, TTM_TRACKACTIVATE, TTM_TRACKPOSITION, TTN_GETDISPINFOW,
    TTS_ALWAYSTIP, TTS_NOPREFIX, WM_MOUSELEAVE,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME,
    VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_ERROR, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFY_ICON_INFOTIP_FLAGS, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CreatePopupMenu, DefWindowProcW, DestroyMenu, DestroyWindow, GetClientRect, GetCursorPos,
    GetForegroundWindow, HICON, HMENU, HWND_TOP, IDI_APPLICATION, IsWindowVisible, IsZoomed, LB_ADDSTRING,
    LB_DELETESTRING, LB_GETCOUNT, LB_GETITEMRECT, LB_GETTOPINDEX, LB_INSERTSTRING, LB_ITEMFROMPOINT, LB_SETITEMHEIGHT,
    LB_SETTOPINDEX, LBS_HASSTRINGS, LBS_NOINTEGRALHEIGHT, LBS_OWNERDRAWFIXED, LoadIconW, MB_ICONINFORMATION, MB_OK,
    MENU_ITEM_STATE, MENUINFO, MENUITEMINFOW, MFS_CHECKED, MFS_DISABLED, MFS_ENABLED, MFT_OWNERDRAW, MIIM_DATA,
    MIIM_FTYPE, MIIM_ID, MIIM_STATE, MIIM_STRING, MIIM_SUBMENU, MIM_APPLYTOSUBMENUS, MIM_BACKGROUND, MessageBoxW,
    PostQuitMessage, RegisterWindowMessageW, SB_BOTTOM, SB_LINEDOWN, SB_LINEUP, SB_PAGEDOWN, SB_PAGEUP,
    SB_THUMBPOSITION, SB_THUMBTRACK, SB_TOP, SB_VERT, SCROLLBAR_COMMAND, SCROLLINFO, SIF_PAGE, SIF_POS, SIF_RANGE,
    SW_HIDE, SW_SHOW, SW_SHOWMAXIMIZED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow,
    ShowWindow, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_CREATE,
    WM_CTLCOLORLISTBOX, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_DRAWITEM, WM_ENDSESSION, WM_GETOBJECT,
    WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_MEASUREITEM, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCREATE,
    WM_NCDESTROY, WM_NOTIFY, WM_NULL, WM_PAINT, WM_RBUTTONUP, WM_SETFONT, WM_SETREDRAW, WM_SETTINGCHANGE, WM_SIZE,
    WM_TIMER, WM_VSCROLL, WS_CHILD, WS_CLIPCHILDREN, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW, WS_POPUP, WS_VISIBLE,
    WS_VSCROLL, WindowFromPoint,
};
use windows::core::{BSTR, PCWSTR, PWSTR};

pub(crate) const WM_TRAY: u32 = WM_APP + 2;

/// UIA activation: a Settings control's stable runtime id, posted by the
/// provider's Invoke/Toggle. The id is re-resolved against the live layout in
/// the handler, so a scrolled or rebuilt pane can never act on a different
/// control than the one invoked.
pub(crate) const WM_SETTINGS_ACTIVATE_MSG: u32 = WM_APP + 13;
/// UIA provider threads post this to ask the UI thread (the only thread that
/// may touch the window-state box) to rebuild the Settings snapshot. The
/// requesting thread waits on `SETTINGS_SNAPSHOT_EVENT` for the answer.
pub(crate) const WM_SETTINGS_SNAPSHOT_MSG: u32 = WM_APP + 10;
/// A UIA `SetFocus` handoff: the focus state lives in the window-state box,
/// so provider threads post this instead of mutating it themselves.
pub(crate) const WM_SETTINGS_FOCUS_MSG: u32 = WM_APP + 8;
/// Deferred live-preview pass posted after a Settings mutation. Running on the
/// next message-loop turn lets the setting's specialized overlay push finish
/// first, then forces one coherent repaint with a fresh dismiss deadline.
pub(crate) const WM_SETTINGS_PREVIEW_MSG: u32 = WM_APP + 16;
/// Posted by the Copy logs background worker after it stores the prepared
/// clipboard snapshot (or its typed failure) in the shared result slot. The
/// worker never touches window state or clipboard APIs directly.
pub(crate) const WM_LOGS_COPY_RESULT_MSG: u32 = WM_APP + 17;
const TRAY_ID: u32 = 1;
/// Tray tooltip before the first track arrives (and for a track with no title).
const TRAY_TIP_FALLBACK: &str = "WinGlance media overlay";
/// `NOTIFYICONDATAW.szTip` holds 128 UTF-16 units, including the terminator.
const TRAY_TIP_MAX_CHARS: usize = 127;
/// Per-line UTF-16 cap for the two-line track card at the top of the tray
/// menu; the menu measure pass also caps the card's pixel width.
const TRAY_MENU_HEADER_MAX_CHARS: usize = 100;
/// Logical pixel sizes for the owner-drawn tray menu and its track card.
const TRAY_MENU_ITEM_PX: f32 = 14.0;
const TRAY_MENU_CARD_TITLE_PX: f32 = 14.0;
const TRAY_MENU_CARD_DETAIL_PX: f32 = 12.0;
/// Cap for the card's measured text width: Windows adds its own menu padding
/// on top of owner-drawn item widths, so bounding the card text here keeps a
/// long title from stretching the whole popup menu.
const TRAY_MENU_CARD_MAX_TEXT_WIDTH: f32 = 260.0;
const MENU_OPEN_ID: usize = 1001;
const MENU_PREVIEW_NOTIFY_ID: usize = 1029;
const MENU_NOTIFY_ID: usize = 1002;
const MENU_AUTOSTART_ID: usize = 1003;
const MENU_CLOSE_TRAY_ID: usize = 1004;
const MENU_QUIT_ID: usize = 1006;
const MENU_DURATION_2S: usize = 1017;
const MENU_DURATION_3S: usize = 1018;
const MENU_DURATION_5S: usize = 1019;
const MENU_DURATION_10S: usize = 1020;
const MENU_MONITOR_ACTIVE: usize = 1021;
const MENU_MONITOR_PRIMARY: usize = 1022;
/// Display entries in the Monitor submenu use sequential ids starting here;
/// display `i` gets `MENU_MONITOR_DISPLAY_BASE + i`. The base sits in its
/// own id namespace (every fixed command id stays below it), so a display
/// entry can never collide with — and be mis-dispatched as — a fixed
/// command, no matter how many displays are attached. The collision test
/// below pins this.
const MENU_MONITOR_DISPLAY_BASE: usize = 1100;
/// Layout-mode entries of the tray "Layout" submenu.
const MENU_LAYOUT_EXPANDED: usize = 1024;
const MENU_LAYOUT_COMPACT: usize = 1025;
const MENU_LAYOUT_AUTO: usize = 1026;
const MENU_LAYOUT_PERSISTENT_COMPACT: usize = 1028;
/// Duration submenu: shown only when the current duration is not a preset.
const MENU_DURATION_CUSTOM: usize = 1027;
const LISTBOX_ID: usize = 2;
/// History rows are kept in the heap (as entries) and duplicated in the
/// listbox as UTF-16 row strings, so the cap directly sizes the app's
/// baseline memory (~1 KB per row across both copies).
const HISTORY_CAP: usize = 400;
/// Timer used to clear the "Copied" feedback on the Copy logs button.
const TIMER_LOGS_ID: usize = 101;
/// Timer used to clear the "Opened" feedback on the Open logs/Open config buttons.
const TIMER_OPENED_ID: usize = 104;
/// Timer that retries a failed initial tray add: Explorer may not have built
/// the notification area yet at logon, which makes the first `NIM_ADD` fail.
const TRAY_RETRY_TIMER_ID: usize = 105;
/// Base retry cadence for the tray add and the per-attempt cap: 2 s
/// doubling up to 60 s (see `tray_retry_delay_ms`), so a slow logon —
/// Explorer taking minutes — still gets the icon instead of the old ~8 s
/// budget giving up on it.
const TRAY_RETRY_INTERVAL_MS: u32 = 2000;
const TRAY_RETRY_INTERVAL_MAX_MS: u32 = 60_000;
/// Backoff schedule length: 2+4+8+16+32 s then 60 s steps ≈ 7.5 minutes of
/// sustained retries before the one-shot give-up error.
const TRAY_RETRY_MAX_ATTEMPTS: u32 = 12;

/// The delay before tray-add retry `attempt` (1-based): 2 s doubling to a
/// 60 s cap. Pure so the schedule is pinned by test.
fn tray_retry_delay_ms(attempt: u32) -> u32 {
    let shift = attempt.saturating_sub(1).min(5);
    (TRAY_RETRY_INTERVAL_MS << shift).min(TRAY_RETRY_INTERVAL_MAX_MS)
}
const TIMER_TOOLTIPS_ID: usize = 102;
/// One-shot timer that frees the cached artwork blit after the window has
/// been tray-hidden for `IDLE_ART_RELEASE_MS` (see `on_close`). The blit
/// rebuilds lazily at the next paint.
const IDLE_ART_TIMER_ID: usize = 103;
const IDLE_ART_RELEASE_MS: u32 = 30_000;
/// Win32 LPSTR_TEXTCALLBACK sentinel: fetch tooltip text on demand.
const LPSTR_TEXTCALLBACK: isize = -1;

/// How often the visible window's hover poll samples the cursor while the
/// track tooltip pipeline runs. 1 Hz sampling added up to a second of
/// detection latency on top of the dwell; 200 ms keeps it imperceptible at
/// a negligible cost (one GetCursorPos and a few comparisons per tick).
const TOOLTIP_POLL_MS: u32 = 200;

/// Flags shared by the track tool's registration and every activation: the
/// two TOOLINFOs must agree or the control silently fails to display.
const TRACK_TOOL_FLAGS: u32 = TTF_TRACK.0 | TTF_ABSOLUTE.0;

/// Tooltip tool id for the Now Playing block (the parent window's own
/// client area, not a listbox row). Far outside the listbox row-id space so
/// `(hwnd, u_id)` stays unambiguous within the one shared tooltip control.
const NOW_PLAYING_TOOL_ID: usize = usize::MAX;

/// Maximum tooltip width configured on the shared tooltip control.
const TOOLTIP_MAX_TIP_WIDTH: i32 = 600;
/// Gap kept between a clamped tooltip and its monitor work-area edges.
const TOOLTIP_EDGE_MARGIN: i32 = 8;
/// Offsets placing the tooltip below-right of the cursor before clamping.
const TOOLTIP_CURSOR_OFFSET_X: i32 = 12;
const TOOLTIP_CURSOR_OFFSET_Y: i32 = 20;

/// Clamps a tooltip's top-left corner into a monitor work area, keeping an
/// 8 px margin on every edge where the tooltip fits.
fn clamp_tooltip_origin(cursor: POINT, width: i32, height: i32, work: RECT) -> POINT {
    POINT {
        x: (cursor.x + TOOLTIP_CURSOR_OFFSET_X)
            .min(work.right - width - TOOLTIP_EDGE_MARGIN)
            .max(work.left + TOOLTIP_EDGE_MARGIN),
        y: (cursor.y + TOOLTIP_CURSOR_OFFSET_Y)
            .min(work.bottom - height - TOOLTIP_EDGE_MARGIN)
            .max(work.top + TOOLTIP_EDGE_MARGIN),
    }
}

/// Conservative fallback dimensions for a tooltip when the control cannot
/// report its real bubble size. Explicit newlines start new lines and long
/// lines wrap at the control's configured max tip width; glyph width, line
/// height and padding scale with DPI so the estimate does not under-report at
/// 150%/200%.
fn estimate_tooltip_size(text: &str, scale: f32) -> (i32, i32) {
    let scale = scale.max(1.0);
    let char_w = ((7.0 * scale).round() as i32).max(1);
    let line_h = ((18.0 * scale).round() as i32).max(1);
    let pad_x = ((16.0 * scale).round() as i32).max(0);
    let pad_y = ((12.0 * scale).round() as i32).max(0);
    let min_width = (60.0 * scale).round() as i32;
    let chars_per_line = ((TOOLTIP_MAX_TIP_WIDTH - pad_x).max(char_w) / char_w).max(1) as usize;
    let mut lines = 0usize;
    let mut widest_chars = 0usize;
    for line in text.split('\n') {
        let chars = line.chars().count();
        lines += chars.div_ceil(chars_per_line).max(1);
        widest_chars = widest_chars.max(chars.min(chars_per_line));
    }
    let width = ((widest_chars as i32) * char_w + pad_x)
        .max(min_width)
        .min(TOOLTIP_MAX_TIP_WIDTH);
    let height = (lines as i32) * line_h + pad_y;
    (width.max(1), height.max(1))
}

/// Native TOOLINFOW layout (64-bit), for TTM_ADDTOOLW via SendMessageW.
#[repr(C)]
struct ToolInfo {
    cb_size: u32,
    u_flags: u32,
    hwnd: HWND,
    u_id: usize,
    rect: RECT,
    hinst: HINSTANCE,
    lpsz_text: *mut u16,
    l_param: isize,
    lp_reserved: *mut c_void,
}

/// The TOOLINFO size to declare in `cb_size`: the full struct minus the
/// `lpReserved` tail (TTTOOLINFOW_V2_SIZE). Without an embedded common-
/// controls v6 manifest the process runs against comctl32 5.82, whose
/// TTM_ADDTOOLW silently rejects (returns FALSE, no LastError) a cbSize
/// covering the reserved member; the V2 size is accepted by both v5.82
/// and v6. Pinned by `tool_info_layout_tests` so a struct change cannot
/// silently desync this constant.
const TOOLINFO_CB_SIZE_V2: u32 = (std::mem::size_of::<ToolInfo>() - std::mem::size_of::<*mut c_void>()) as u32;

#[cfg(test)]
mod tool_info_layout_tests {
    use super::*;
    use windows::Win32::UI::Controls::TTTOOLINFOW;

    /// Pins the hand-rolled ToolInfo against the crate's own TTTOOLINFOW:
    /// the raw SendMessageW calls depend on this layout matching exactly,
    /// and a drift here makes the control reject tools without any error
    /// surfacing at the call site.
    #[test]
    fn hand_rolled_tool_info_matches_the_crate_binding() {
        assert_eq!(
            std::mem::size_of::<ToolInfo>(),
            std::mem::size_of::<TTTOOLINFOW>(),
            "sizes must match or comctl32 reads garbage"
        );
        assert_eq!(std::mem::align_of::<ToolInfo>(), std::mem::align_of::<TTTOOLINFOW>());
        // Round-trip through both types with representative values to prove
        // field offsets agree.
        let ours = ToolInfo {
            cb_size: 72,
            u_flags: 0x80,
            hwnd: HWND(0x1234 as _),
            u_id: 42,
            rect: RECT {
                left: 1,
                top: 2,
                right: 3,
                bottom: 4,
            },
            hinst: HINSTANCE(0x5678 as _),
            lpsz_text: 0xFFFF as *mut u16,
            l_param: -7,
            lp_reserved: std::ptr::null_mut(),
        };
        let theirs = unsafe { &*(std::ptr::addr_of!(ours) as *const TTTOOLINFOW) };
        assert_eq!(theirs.cbSize, 72);
        assert_eq!(theirs.uFlags.0, 0x80);
        assert_eq!(theirs.hwnd.0 as usize, 0x1234);
        assert_eq!(theirs.uId, 42);
        assert_eq!(theirs.rect.left, 1);
        assert_eq!(theirs.rect.bottom, 4);
        assert_eq!(theirs.hinst.0 as usize, 0x5678);
        assert_eq!(theirs.lpszText.0 as usize, 0xFFFF);
        assert_eq!(theirs.lParam.0, -7);
    }

    /// The V2 size is the struct minus the reserved tail — the only size
    /// comctl32 5.82 accepts for TTM_ADDTOOLW (v6 accepts both). Must track
    /// the struct: a field added before lp_reserved shifts the boundary.
    #[test]
    fn toolinfo_v2_size_excludes_only_the_reserved_tail() {
        assert_eq!(
            TOOLINFO_CB_SIZE_V2 as usize,
            std::mem::size_of::<ToolInfo>() - std::mem::size_of::<*mut c_void>()
        );
        // Sanity on this platform: full 72, V2 64 on x64.
        assert_eq!(TOOLINFO_CB_SIZE_V2, 64);
    }
}

fn pack_signed_point_lparam(x: i32, y: i32) -> isize {
    let x = x.clamp(i16::MIN as i32, i16::MAX as i32) as i16 as u16 as u32;
    let y = y.clamp(i16::MIN as i32, i16::MAX as i32) as i16 as u16 as u32;
    (x | (y << 16)) as isize
}

#[cfg(test)]
mod tooltip_coordinate_tests {
    use super::pack_signed_point_lparam;

    #[test]
    fn track_position_packing_preserves_negative_virtual_desktop_coordinates() {
        let packed = pack_signed_point_lparam(-1200, -300) as u32;
        assert_eq!((packed as u16) as i16, -1200);
        assert_eq!(((packed >> 16) as u16) as i16, -300);
    }

    #[test]
    fn track_position_packing_clamps_only_beyond_message_range() {
        let packed = pack_signed_point_lparam(i32::MIN, i32::MAX) as u32;
        assert_eq!((packed as u16) as i16, i16::MIN);
        assert_eq!(((packed >> 16) as u16) as i16, i16::MAX);
    }
}

const fn colorref(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | ((g as u32) << 8) | ((b as u32) << 16))
}

// Logical panel geometry (scaled by DPI at paint/layout time).
const PAD: f32 = 16.0;
const HEADER_H: f32 = 22.0;
const ART_Y: f32 = 36.0;
const ART_SIZE: f32 = 96.0;
const SEP_GAP: f32 = 20.0;
const HIST_GAP: f32 = 14.0;
const HIST_H: f32 = 18.0;
const LIST_GAP: f32 = 8.0;
const BOTTOM_GAP: f32 = 16.0;
const SIDEBAR_W: f32 = 80.0;

/// The Activity Position row's client-coordinate rectangle. Paint, hover and
/// click all derive from this one helper so DPI rounding cannot make the
/// clickable/hoverable band disagree with what is drawn.
fn activity_position_rect(content_left: i32, client_w: i32, scale: f32, pad: i32) -> RECT {
    let art = (ART_SIZE * scale).round() as i32;
    let art_y = (ART_Y * scale) as i32;
    let sep_y = art_y + art + (SEP_GAP * scale) as i32;
    let hist_bottom = sep_y + ((HIST_GAP + HIST_H) * scale) as i32;
    let pos_y = hist_bottom + (4.0 * scale) as i32;
    RECT {
        left: content_left + pad,
        top: pos_y,
        right: client_w - pad,
        bottom: pos_y + (16.0 * scale) as i32,
    }
}

/// Shared hit-test for the Activity Position row so hover and click accept
/// exactly the same pixels (right/bottom edge conventions included).
fn activity_position_hit(rect: &RECT, x: i32, y: i32) -> bool {
    x >= rect.left && x < rect.right && y >= rect.top && y <= rect.bottom
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Pane {
    Activity,
    Settings,
}

/// Persistent settings-pane status about config persistence. Painted as a
/// warning banner with the Open config / Restart app actions directly below
/// it, every repaint, until the situation clears (a later successful save
/// clears every variant; `PersistenceDisabled` lasts the whole run — the
/// startup file was invalid and is deliberately left untouched).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ConfigStatus {
    /// The on-disk file was edited outside the app after load: the session's
    /// settings changes are kept in memory only, nothing was written.
    Conflict,
    /// The startup file was invalid, unreadable, or oversized: nothing is
    /// ever persisted this run.
    PersistenceDisabled,
    /// A generic save failure (disk full, access denied, …) after the change
    /// was applied in memory: the disk still holds the previous value and the
    /// UI must not look successful. The detailed OS error stays in the log;
    /// the banner carries only the bounded category.
    SaveFailed(SaveFailKind),
}

/// The bounded, user-facing category of a generic config-save failure. Kept
/// tiny and `Copy` so the persistent status (and the layout key it feeds)
/// never grows unbounded state; the exact OS error text is logged, not shown.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SaveFailKind {
    /// `ERROR_DISK_FULL` / `ERROR_HANDLE_DISK_FULL`: the volume ran out of space.
    DiskFull,
    /// `ERROR_ACCESS_DENIED` / sharing or lock violation: the file or its
    /// parent rejects the write.
    Permission,
    /// Anything else (device errors, injected test failures, …).
    Other,
}

impl SaveFailKind {
    /// Classifies an `anyhow` save error into the bounded category. The
    /// chain is searched for a `std::io::Error` (the error type
    /// `write_temp_and_rename` propagates); anything else is `Other`. The
    /// full chain remains visible in the log line the caller writes.
    fn from_error(error: &anyhow::Error) -> Self {
        const ERROR_DISK_FULL: i32 = 112;
        const ERROR_HANDLE_DISK_FULL: i32 = 39;
        const ERROR_ACCESS_DENIED: i32 = 5;
        const ERROR_SHARING_VIOLATION: i32 = 32;
        const ERROR_LOCK_VIOLATION: i32 = 33;
        match error.downcast_ref::<std::io::Error>().and_then(|e| e.raw_os_error()) {
            Some(ERROR_DISK_FULL | ERROR_HANDLE_DISK_FULL) => Self::DiskFull,
            Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION) => Self::Permission,
            _ => Self::Other,
        }
    }
}

/// Why a Copy logs attempt failed. The detailed source string is for the
/// debug log; the tray note maps only the category so recovery advice is
/// truthful instead of blaming a busy clipboard for every cause.
#[derive(Debug, PartialEq, Eq)]
enum LogsCopyError {
    LogRead(String),
    TooLarge { bytes: u64, limit: u64 },
    ClipboardBusy(String),
    ClipboardWriteFailed(String),
    WorkerUnavailable(String),
}

/// Maximum raw live-log bytes copied into a clipboard snapshot, matching the
/// logger's own file cap so Copy logs cannot outgrow the log it copies.
const LOGS_COPY_MAX_BYTES: u64 = crate::logging::LIVE_LOG_CAP;
/// Chunk size for the cancellable background log read.
const LOGS_COPY_READ_CHUNK: usize = 32 * 1024;

/// One in-flight Copy logs request: its generation stamps the worker's
/// completion so a stale result can never overwrite a newer click, and the
/// cancellation flag lets a superseded or torn-down request stop early.
struct PendingLogsCopy {
    generation: u64,
    cancel: Arc<AtomicBool>,
}

/// A CF_UNICODETEXT `HGLOBAL` prepared off the UI thread and still owned by
/// this process. On successful `SetClipboardData` the owner calls
/// `relinquish`; otherwise `Drop` frees it, so every failure and cancellation
/// path releases the block exactly once. The handle is kept as `isize` so the
/// block can cross the worker-to-UI result slot.
struct PreparedClipboardBlock {
    handle: isize,
}

impl PreparedClipboardBlock {
    fn raw_handle(&self) -> HANDLE {
        HANDLE(self.handle as *mut c_void)
    }

    fn relinquish(mut self) {
        self.handle = 0;
    }

    #[cfg(test)]
    fn decode_for_test(&self) -> Vec<u16> {
        let mut units = Vec::new();
        unsafe {
            let ptr = GlobalLock(HGLOBAL(self.handle as *mut c_void));
            assert!(!ptr.is_null(), "prepared clipboard block must stay lockable");
            let mut cursor = ptr.cast::<u16>();
            while *cursor != 0 {
                units.push(*cursor);
                cursor = cursor.add(1);
            }
            let _ = GlobalUnlock(HGLOBAL(self.handle as *mut c_void));
        }
        units
    }
}

impl Drop for PreparedClipboardBlock {
    fn drop(&mut self) {
        if self.handle != 0 {
            unsafe {
                let _ = global_free(HGLOBAL(self.handle as *mut c_void));
            }
        }
    }
}

/// Result handed from the Copy logs worker to the UI thread.
enum LogsCopyOutcome {
    Ready(PreparedClipboardBlock),
    Failed(LogsCopyError),
}

/// Latest worker result plus its request generation. Workers only replace an
/// older stored generation, so a late worker cannot overwrite a newer result
/// before the UI thread drains the posted wake message.
type LogsCopyResultSlot = Arc<Mutex<Option<(u64, LogsCopyOutcome)>>>;

/// User-facing tray note for a failed Copy logs attempt, one per cause.
fn logs_copy_failure_note(error: &LogsCopyError) -> String {
    match error {
        LogsCopyError::LogRead(_) => {
            "Copying the log failed — the live log could not be read. Use Open logs to check the logs folder."
                .to_string()
        }
        LogsCopyError::TooLarge { .. } => format!(
            "Copying the log failed — the live log exceeds the {} MiB copy limit.",
            LOGS_COPY_MAX_BYTES / (1024 * 1024)
        ),
        LogsCopyError::ClipboardBusy(_) => "Copying the log failed — the clipboard may be busy; try again.".to_string(),
        LogsCopyError::ClipboardWriteFailed(_) => {
            "Copying the log failed — the clipboard could not be written. Try again.".to_string()
        }
        LogsCopyError::WorkerUnavailable(_) => {
            "Copying the log failed — the background copy could not start. Try again.".to_string()
        }
    }
}

/// Logs the detailed cause once and surfaces the matching concise tray note.
fn report_logs_copy_failure(hwnd: HWND, error: &LogsCopyError) {
    match error {
        LogsCopyError::LogRead(detail) => debug!("copy logs: reading the live log failed: {detail}"),
        LogsCopyError::TooLarge { bytes, limit } => {
            debug!("copy logs: live log is {bytes} bytes, above the {limit}-byte cap")
        }
        LogsCopyError::ClipboardBusy(detail) => debug!("copy logs: OpenClipboard failed: {detail}"),
        LogsCopyError::ClipboardWriteFailed(detail) => debug!("copy logs: clipboard write failed: {detail}"),
        LogsCopyError::WorkerUnavailable(detail) => {
            debug!("copy logs: background copy could not start: {detail}")
        }
    }
    show_tray_note(hwnd, "WinGlance", &logs_copy_failure_note(error), NIIF_ERROR);
}

/// How long the "Copied" button feedback stays visible, in milliseconds.
const LOGS_COPIED_FEEDBACK_MS: u32 = 2000;
const LOGS_COPIED_FEEDBACK: Duration = Duration::from_millis(LOGS_COPIED_FEEDBACK_MS as u64);

/// Remaining milliseconds before the "Copied" feedback should clear. A timer
/// message queued for an earlier copy must re-arm for the newer feedback
/// instead of clearing it early, so this returns `None` only once the full
/// window has elapsed.
fn logs_copied_feedback_remaining(elapsed: Duration) -> Option<u32> {
    let remaining = LOGS_COPIED_FEEDBACK.checked_sub(elapsed)?;
    if remaining.is_zero() {
        return None;
    }
    Some(u32::try_from(remaining.as_millis()).unwrap_or(u32::MAX).max(1))
}

/// Button label for the Copy logs control: an in-flight request owns the
/// label until its own completion applies.
fn logs_copy_button_label(pending: bool, copied: bool) -> &'static str {
    if pending {
        "Copying…"
    } else if copied {
        "Copied"
    } else {
        "Copy logs"
    }
}

/// Reads at most `max_bytes` of `path` in cancellable chunks. Returns
/// `Ok(None)` when cancelled before the snapshot completes, `TooLarge` when
/// the file exceeds `max_bytes`, and `LogRead` for open/read failures.
fn read_log_snapshot(path: &Path, max_bytes: u64, cancel: &AtomicBool) -> Result<Option<Vec<u8>>, LogsCopyError> {
    let mut file =
        std::fs::File::open(path).map_err(|error| LogsCopyError::LogRead(format!("opening {path:?}: {error}")))?;
    let declared = file.metadata().ok().map(|meta| meta.len());
    if let Some(bytes) = declared
        && bytes > max_bytes
    {
        return Err(LogsCopyError::TooLarge {
            bytes,
            limit: max_bytes,
        });
    }
    let reserve = usize::try_from(declared.unwrap_or(0).min(max_bytes)).unwrap_or(usize::MAX);
    let mut snapshot = Vec::with_capacity(reserve);
    let mut chunk = [0u8; LOGS_COPY_READ_CHUNK];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let read = file
            .read(&mut chunk)
            .map_err(|error| LogsCopyError::LogRead(format!("reading {path:?}: {error}")))?;
        if read == 0 {
            break;
        }
        let used = (snapshot.len() as u64).saturating_add(read as u64);
        if used > max_bytes {
            return Err(LogsCopyError::TooLarge {
                bytes: used,
                limit: max_bytes,
            });
        }
        snapshot.extend_from_slice(&chunk[..read]);
    }
    Ok(Some(snapshot))
}

/// Builds the NUL-terminated UTF-16 clipboard block for `text` off the UI
/// thread, matching `wide` semantics (interior NULs become U+FFFD) without an
/// intermediate `Vec<u16>` copy. The returned block frees its `HGLOBAL` on
/// drop until the UI thread transfers ownership to the clipboard.
fn prepare_clipboard_block(text: &str) -> Result<PreparedClipboardBlock, LogsCopyError> {
    let units = text.encode_utf16().count() + 1;
    let bytes = units
        .checked_mul(2)
        .ok_or_else(|| LogsCopyError::ClipboardWriteFailed("UTF-16 clipboard block size overflowed".to_string()))?;
    let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes) }
        .map_err(|error| LogsCopyError::ClipboardWriteFailed(format!("GlobalAlloc({bytes}) failed: {error}")))?;
    let ptr = unsafe { GlobalLock(hmem) };
    if ptr.is_null() {
        unsafe {
            let _ = global_free(hmem);
        }
        return Err(LogsCopyError::ClipboardWriteFailed(
            "GlobalLock returned null".to_string(),
        ));
    }
    unsafe {
        let mut out = ptr.cast::<u16>();
        for unit in text.encode_utf16() {
            *out = if unit == 0 { 0xFFFD } else { unit };
            out = out.add(1);
        }
        *out = 0;
        let _ = GlobalUnlock(hmem);
    }
    Ok(PreparedClipboardBlock {
        handle: hmem.0 as isize,
    })
}

/// Worker body: bounded snapshot read, UTF-8 validation, and UTF-16 clipboard
/// block preparation. `Ok(None)` means a newer request superseded this one.
fn prepare_logs_clipboard(
    path: &Path,
    max_bytes: u64,
    cancel: &AtomicBool,
) -> Result<Option<PreparedClipboardBlock>, LogsCopyError> {
    let Some(bytes) = read_log_snapshot(path, max_bytes, cancel)? else {
        return Ok(None);
    };
    if cancel.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let text = std::str::from_utf8(&bytes)
        .map_err(|error| LogsCopyError::LogRead(format!("live log is not valid UTF-8: {error}")))?;
    if cancel.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let block = prepare_clipboard_block(text)?;
    if cancel.load(Ordering::Relaxed) {
        return Ok(None);
    }
    Ok(Some(block))
}

/// Stores `outcome` only when its generation is newer than any result already
/// waiting, so the UI thread always drains the newest completion.
fn store_logs_copy_result(
    slot: &Mutex<Option<(u64, LogsCopyOutcome)>>,
    generation: u64,
    outcome: LogsCopyOutcome,
) -> bool {
    let mut guard = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if guard.as_ref().is_some_and(|(stored, _)| *stored >= generation) {
        return false;
    }
    *guard = Some((generation, outcome));
    true
}

/// Spawns the detached Copy logs worker. It never touches window state or
/// clipboard ownership; completion is stored in the shared slot and posted to
/// the UI thread via `WM_LOGS_COPY_RESULT_MSG`.
fn spawn_logs_copy_worker(
    hwnd: HWND,
    path: PathBuf,
    generation: u64,
    cancel: Arc<AtomicBool>,
    result: LogsCopyResultSlot,
) -> Result<(), String> {
    let hwnd_raw = hwnd.0 as isize;
    let worker_cancel = Arc::clone(&cancel);
    thread::Builder::new()
        .name("WinGlance-copy-logs".to_string())
        .stack_size(256 * 1024)
        .spawn(move || {
            if worker_cancel.load(Ordering::Relaxed) {
                return;
            }
            let outcome = match prepare_logs_clipboard(&path, LOGS_COPY_MAX_BYTES, &worker_cancel) {
                Ok(Some(block)) => LogsCopyOutcome::Ready(block),
                Ok(None) => return,
                Err(error) => LogsCopyOutcome::Failed(error),
            };
            if worker_cancel.load(Ordering::Relaxed) {
                return;
            }
            if !store_logs_copy_result(&result, generation, outcome) {
                return;
            }
            let hwnd = HWND(hwnd_raw as *mut c_void);
            if let Err(error) = unsafe { post_message(hwnd, WM_LOGS_COPY_RESULT_MSG, WPARAM(0), LPARAM(0)) } {
                warn!("copy logs: posting the completion failed (request {generation}): {error}");
            }
        })
        .map(|_| ())
        .map_err(|error| format!("spawning background copy task: {error}"))
}

/// Final clipboard hand-off on the UI thread: the only thread allowed to open
/// the clipboard and transfer the prepared `HGLOBAL`. On failure the block is
/// freed by its `Drop`; on success ownership transfers to the clipboard.
fn hand_off_clipboard_block(block: PreparedClipboardBlock) -> Result<(), LogsCopyError> {
    unsafe {
        OpenClipboard(None).map_err(|error| LogsCopyError::ClipboardBusy(format!("OpenClipboard: {error}")))?;
        let _ = EmptyClipboard();
        let result = set_clipboard_data(CF_UNICODETEXT.0 as u32, block.raw_handle())
            .map_err(|error| LogsCopyError::ClipboardWriteFailed(format!("SetClipboardData failed: {error}")));
        let _ = CloseClipboard();
        result?;
    }
    block.relinquish();
    Ok(())
}

/// Applies a worker completion on the UI thread: drops stale generations,
/// hands a prepared block to the clipboard, updates the "Copied" feedback and
/// timer, or logs and reports the typed failure.
fn finish_logs_copy(state: &mut MainWindowState, hwnd: HWND, generation: u64, outcome: LogsCopyOutcome) {
    let Some(outcome) = state.accept_logs_copy_completion(generation, outcome) else {
        debug!("copy logs: ignoring stale completion for request {generation}");
        return;
    };
    match outcome {
        LogsCopyOutcome::Ready(block) => match hand_off_clipboard_block(block) {
            Ok(()) => {
                state.logs_copied_at = Some(Instant::now());
                info!("copied the live log to the clipboard");
                unsafe {
                    let _ = set_timer(hwnd, TIMER_LOGS_ID, LOGS_COPIED_FEEDBACK_MS, None);
                }
                state.invalidate();
            }
            Err(error) => {
                report_logs_copy_failure(hwnd, &error);
                state.invalidate();
            }
        },
        LogsCopyOutcome::Failed(error) => {
            report_logs_copy_failure(hwnd, &error);
            state.invalidate();
        }
    }
}

/// Settings rows: section headers with label-left / control-right card rows.
#[derive(Clone, Copy, Debug, PartialEq)]
enum SettingId {
    Notifications,
    Duration,
    RespectSystemDuration,
    StartOnLogin,
    CloseToTray,
    AllowedApps,
    MetrolistCoverFallback,
    Layout,
    Position,
    SeparateCompact,
    DismissOnHover,
    ExpandCompactOnHover,
    HideForAutoCompactSources,
    FadePersistentPill,
    ExcludeFromCapture,
    ClickThrough,
    GlassEffect,
    GlassBlur,
    GlassOpacity,
    GlassGuide,
    PinnedSource,
    CompactPosition,
    AutoCompactApps,
    Monitor,
    ShowSample,
    CopyLogs,
    OpenConfig,
}

#[derive(Clone)]
enum SettingsItem {
    Header {
        text: &'static str,
        rect: RECT,
    },
    Row {
        id: SettingId,
        rect: RECT,
    },
    /// Non-interactive warning banner above the config/restart actions; it is
    /// never a row (hover and focus enumerations skip it like headers).
    Banner {
        text: &'static str,
        rect: RECT,
    },
}

/// The laid-out settings items plus the natural (unscrolled) document bottom in
/// client pixels. `content_extent` lets the scroll range be derived from a layout
/// that ignores the live `settings_scroll_y`, so the same geometry powers paint,
/// hit-test, focus, scroll and the UIA provider.
#[derive(Clone)]
struct SettingsLayout {
    items: Vec<SettingsItem>,
    content_extent: i32,
}

/// Memoization key for the laid-out Settings pane: every input
/// `build_settings_layout` reads that is not a constant — client width, scroll
/// offset, DPI-derived geometry, and whether the persistence banner is shown.
/// The key covers all inputs, so the cache can never serve a stale layout.
#[derive(Clone, Copy, PartialEq)]
struct SettingsLayoutKey {
    content_left: i32,
    client_w: i32,
    pad: i32,
    scale: u32,
    scroll_y: i32,
    status: Option<ConfigStatus>,
}

/// A keyboard-focusable Settings-pane control. `rect` is the exact interaction
/// rectangle (client coordinates) of the control — the same geometry the mouse
/// hit-test and the paint derive from `segment_rects`/`halve`/`position_parts`/
/// `row_split`, so keyboard focus, the focus outline and the UIA bounds all
/// agree with what is clickable. `cx`/`cy` is that rect's center; the keyboard
/// handler activates a control by posting a synthetic `WM_LBUTTONDOWN` there,
/// so it reuses the existing mouse click path verbatim. The list order
/// (top-to-bottom, left-to-right within a row) is what Tab/arrows walk.
#[derive(Clone, Copy)]
struct SettingsFocus {
    row_index: usize,
    sub: SettingSub,
    rect: RECT,
    cx: i32,
    cy: i32,
}

const SETTINGS_SURFACE: [u8; 4] = [0x1B, 0x1B, 0x1B, 0xFF];
const SETTINGS_BORDER: [u8; 4] = [0x2D, 0x2D, 0x2D, 0xFF];
const SETTINGS_HOVER: [u8; 4] = [0x24, 0x24, 0x24, 0xFF];
const SETTINGS_TEXT: [u8; 4] = [0xF0, 0xF0, 0xF0, 0xFF];
const SETTINGS_MUTED: [u8; 4] = [0xC8, 0xC8, 0xC8, 0xFF];
const SETTINGS_FAINT: [u8; 4] = [0x7A, 0x7A, 0x7A, 0xFF];
/// Muted history text still carries normal-size information, so it must meet
/// WCAG AA against both alternating dark history-row surfaces.
const HISTORY_MUTED_TEXT: [u8; 4] = [0x88, 0x88, 0x88, 0xFF];
#[cfg(test)]
mod history_contrast_tests {
    use super::*;

    #[test]
    fn muted_history_text_meets_aa_on_both_row_surfaces() {
        let muted = [HISTORY_MUTED_TEXT[0], HISTORY_MUTED_TEXT[1], HISTORY_MUTED_TEXT[2]];
        for background in [[0, 0, 0], [0x0E, 0x0E, 0x0E]] {
            let ratio = crate::overlay::contrast_ratio(muted, background);
            assert!(
                ratio >= crate::overlay::TEXT_CONTRAST_AA,
                "history muted contrast {ratio} is below AA on {background:?}"
            );
        }
    }
}

/// Warm amber for the config-persistence warning banner.
const SETTINGS_WARN: [u8; 4] = [0xFF, 0xB7, 0x4D, 0xFF];

/// An sRGB system color as an opaque RGBA array.
fn sys_color_rgba(index: SYS_COLOR_INDEX) -> [u8; 4] {
    let color = unsafe { GetSysColor(index) };
    [
        (color & 0xFF) as u8,
        ((color >> 8) & 0xFF) as u8,
        ((color >> 16) & 0xFF) as u8,
        0xFF,
    ]
}

/// The Settings pane's effective color set. Normally the
/// fixed dark theme, except the faint state text is lifted through the
/// shared contrast helper to the 4.5:1 AA floor against the surface it is
/// actually painted on (the raw `SETTINGS_FAINT` manages only ~4.0:1). Under
/// a high-contrast theme the system colors take over: window surface, window
/// text, gray text, and the window frame as border, with the same contrast
/// helper re-checking every derived value against the system surface.
#[derive(Clone, Copy)]
struct SettingsColors {
    surface: [u8; 4],
    border: [u8; 4],
    hover: [u8; 4],
    text: [u8; 4],
    muted: [u8; 4],
    faint: [u8; 4],
    warn: [u8; 4],
    /// The keyboard-focus outline color (checked at 3:1 against both the
    /// surface and the hover fill).
    focus: [u8; 4],
    /// The accent for emphasized text (ON values, the SETTINGS header, small
    /// button labels). Art-derived normally; under a high-contrast theme it
    /// is derived from the system highlight color and lifted to the AA floor
    /// against the system surface, so emphasized labels stay readable on
    /// light and dark system surfaces alike.
    accent: [u8; 4],
    /// The fill color of active segments/buttons: the art accent normally,
    /// the raw system highlight under a high-contrast theme (paired with
    /// `accent_fill_text`, whose contrast Windows itself guarantees against
    /// it).
    accent_fill: [u8; 4],
    /// The idle fill of the small outline buttons (Reset, Preview, logs,
    /// config): the fixed dark-theme value normally; under a high-contrast
    /// theme the system window color, so idle buttons stop being dark
    /// islands on a light system surface.
    small_fill: [u8; 4],
    /// The label color drawn on an `accent_fill` backdrop: `COLOR_HIGHLIGHTTEXT`
    /// under a high-contrast theme (the standard HC button pairing), unused by
    /// the normal theme (which draws active labels in the surface text color).
    accent_fill_text: [u8; 4],
    /// Whether this palette is the high-contrast system-derived set (vs. the
    /// fixed dark theme). The paint path picks the system accent only when
    /// true — the art-derived accent stays in charge of the normal theme.
    high_contrast: bool,
}

fn settings_colors_for(prefs: &crate::winutil::SystemPreferences) -> SettingsColors {
    if prefs.high_contrast {
        let surface = crate::winutil::system_window_color();
        let text = sys_color_rgba(COLOR_WINDOWTEXT);
        SettingsColors {
            border: sys_color_rgba(COLOR_WINDOWFRAME),
            hover: mix(sys_color_rgba(COLOR_HIGHLIGHT), surface, 0.25),
            faint: crate::overlay::ensure_contrast(
                sys_color_rgba(COLOR_GRAYTEXT),
                surface,
                crate::overlay::TEXT_CONTRAST_AA,
            ),
            muted: crate::overlay::ensure_contrast(text, surface, crate::overlay::TEXT_CONTRAST_AA),
            warn: crate::overlay::ensure_contrast(SETTINGS_WARN, surface, crate::overlay::TEXT_CONTRAST_AA),
            focus: crate::overlay::ensure_contrast(sys_color_rgba(COLOR_HIGHLIGHT), surface, 3.0),
            accent: crate::overlay::ensure_contrast(
                sys_color_rgba(COLOR_HIGHLIGHT),
                surface,
                crate::overlay::TEXT_CONTRAST_AA,
            ),
            // The standard HC button pairing: the raw highlight fill and the
            // system's own highlight-text color, whose contrast Windows
            // guarantees against the highlight.
            accent_fill: sys_color_rgba(COLOR_HIGHLIGHT),
            accent_fill_text: sys_color_rgba(COLOR_HIGHLIGHTTEXT),
            small_fill: surface,
            high_contrast: true,
            surface,
            text,
        }
    } else {
        SettingsColors {
            surface: SETTINGS_SURFACE,
            border: SETTINGS_BORDER,
            hover: SETTINGS_HOVER,
            text: SETTINGS_TEXT,
            muted: SETTINGS_MUTED,
            faint: crate::overlay::ensure_contrast(SETTINGS_FAINT, SETTINGS_SURFACE, crate::overlay::TEXT_CONTRAST_AA),
            warn: SETTINGS_WARN,
            focus: crate::overlay::ensure_contrast(SETTINGS_TEXT, SETTINGS_SURFACE, 3.0),
            // Unused by the paint path (which keeps the art-derived accent
            // for the normal theme); sane placeholders.
            accent: SETTINGS_TEXT,
            accent_fill: SETTINGS_TEXT,
            accent_fill_text: SETTINGS_TEXT,
            // The shipped dark-theme small-button fill, unchanged.
            small_fill: [0x12, 0x12, 0x12, 0xFF],
            high_contrast: false,
        }
    }
}

/// Banner text for a `ConfigStatus`; every variant describes the current
/// persistence state and points at the Open config / Restart app actions
/// directly below the banner. A save failure names the bounded category so
/// the user can act on it (free space, fix permissions) while the detailed
/// OS error stays in the log.
fn banner_text(status: ConfigStatus) -> &'static str {
    match status {
        ConfigStatus::Conflict => {
            "config.toml was edited on disk; changes apply in memory only — open it or restart to pick up the other edits"
        }
        ConfigStatus::PersistenceDisabled => {
            "config.toml could not be saved; settings apply in memory only for this run"
        }
        ConfigStatus::SaveFailed(kind) => match kind {
            SaveFailKind::DiskFull => {
                "config.toml could not be saved — the disk is full; changes apply in memory only — free space and change a setting to retry, or restart"
            }
            SaveFailKind::Permission => {
                "config.toml could not be saved — access denied; changes apply in memory only — fix the file permissions and change a setting to retry, or restart"
            }
            SaveFailKind::Other => {
                "config.toml could not be saved; changes apply in memory only — change a setting to retry, or restart"
            }
        },
    }
}

/// Mix weights (toward `SETTINGS_SURFACE`) for the accent soft fills. Kept
/// as named constants so the brush rebuild and the render-time contrast guard
/// below stay in lockstep — a drift between the two would silently recompute
/// the wrong backdrop for the label guard.
const SETTINGS_ACCENT_SOFT_WEIGHT: f32 = 0.28;
const SETTINGS_ADJUST_HOVER_WEIGHT: f32 = 0.45;

/// Blends `a` over `b` (0.0 = b, 1.0 = a).
fn mix(a: [u8; 4], b: [u8; 4], t: f32) -> [u8; 4] {
    [
        (a[0] as f32 * t + b[0] as f32 * (1.0 - t)) as u8,
        (a[1] as f32 * t + b[1] as f32 * (1.0 - t)) as u8,
        (a[2] as f32 * t + b[2] as f32 * (1.0 - t)) as u8,
        0xFF,
    ]
}

/// The settings window's effective accent pair from the playing song's
/// decoded artwork: the album palette's primary (brightened against the
/// settings surface so accent text stays readable, like the pill guards its
/// text) and secondary. The worker's identity-stable palette (`art_palette`,
/// derived once from the fixed-size decode) is preferred when present, so a
/// re-encoded thumbnail — different bytes, same cover — cannot shift the
/// window accent either; otherwise the palette is derived from
/// `decoded_art` (the worker's premultiplied-BGRA decode, the same buffer
/// the pill palettizes from). When neither yields a palette, both fall back
/// to the configured accent — the default pink theme.
fn accent_from_art(
    decoded_art: Option<&[u8]>,
    art_palette: Option<crate::palette::Palette>,
    fallback: [u8; 4],
) -> ([u8; 4], [u8; 4]) {
    let Some(palette) = art_palette.or_else(|| {
        decoded_art
            .and_then(crate::overlay::pm_bgra_to_rgba)
            .and_then(|rgba| crate::palette::palette_from_rgba(&rgba))
    }) else {
        return (fallback, fallback);
    };
    (
        crate::overlay::ensure_contrast(palette.primary, SETTINGS_SURFACE, crate::overlay::TEXT_CONTRAST_AA),
        palette.secondary,
    )
}

/// FNV-1a 64 hash, used to detect artwork byte changes cheaply (compared to
/// re-decoding the image to find out).
fn fingerprint(data: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in data {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
    }
    hash
}

/// Which sub-control of a settings row is being hovered/clicked.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum SettingSub {
    None,
    Seg(usize),
    Anchor(usize),
    Reset,
    Adjust,
    /// The left half of the Diagnostics row ("Open logs" button).
    Open,
    /// The right half of the Diagnostics row ("Copy logs" button).
    Copy,
    /// The left half of the Config row ("Open config" button).
    OpenConfig,
    /// The right half of the Config row ("Restart app" button).
    ReloadConfig,
}

/// Sub-rects of the Position row: value text, the six anchor segments, the
/// Reset button and the Adjust button. Paint, hit-test and hover all use this.
struct PositionParts {
    value_row: RECT,
    anchors: Vec<RECT>,
    reset: RECT,
    adjust: RECT,
}

/// The label/control split of a settings row: the label takes the first 42%
/// of the row, the control the remainder, both inset from the row edges.
/// Paint, hit-test, click and `position_parts` all derive the same rects.
struct RowSplit {
    label: RECT,
    control: RECT,
}

fn row_split(rect: &RECT, scale: f32) -> RowSplit {
    let label_w = (((rect.right - rect.left) as f32) * 0.42) as i32;
    RowSplit {
        label: RECT {
            left: rect.left + (12.0 * scale) as i32,
            top: rect.top,
            right: rect.left + label_w,
            bottom: rect.bottom,
        },
        control: RECT {
            left: rect.left + label_w + (10.0 * scale) as i32,
            top: rect.top,
            right: rect.right - (10.0 * scale) as i32,
            bottom: rect.bottom,
        },
    }
}

/// Shifts a rect vertically by `dy` client pixels, applying the shared Settings
/// scroll offset. Width and horizontal position are unchanged.
fn offset_rect(rect: RECT, dy: i32) -> RECT {
    RECT {
        top: rect.top + dy,
        bottom: rect.bottom + dy,
        ..rect
    }
}

/// Clamps a Settings-pane scroll offset to the reachable range. The largest
/// offset keeps the document bottom flush with the viewport bottom; when the
/// content fits, the only valid offset is zero. Pure and testable.
fn clamp_settings_scroll(scroll_y: i32, content_extent: i32, client_h: i32) -> i32 {
    let max = (content_extent - client_h).max(0);
    scroll_y.clamp(0, max)
}

/// Splits `rect` down the middle with a small gap, for rows that host two
/// side-by-side controls (the Diagnostics "Open logs" / "Copy logs" buttons).
fn halve(rect: &RECT, gap: i32) -> (RECT, RECT) {
    let mid = rect.left + (rect.right - rect.left) / 2;
    let half_gap = gap / 2;
    (
        RECT {
            left: rect.left,
            top: rect.top,
            right: mid - half_gap,
            bottom: rect.bottom,
        },
        RECT {
            left: mid + half_gap,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        },
    )
}

/// Whether two rects overlap in area. Used to skip repainting rows that the
/// invalid region does not cover.
fn rects_intersect(a: &RECT, b: &RECT) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

/// The overlay position as a display string: "Custom (x, y)" for a dragged
/// placement, otherwise "top-center" style. Shared by the Activity pane and
/// the settings value so the wording cannot drift.
fn position_label(config: &Config) -> String {
    if config.overlay.position_x.is_some() {
        format!(
            "Custom ({}, {})",
            config.overlay.position_x.unwrap_or(0),
            config.overlay.position_y.unwrap_or(0)
        )
    } else {
        format!(
            "{}-{}",
            match config.overlay.vertical {
                VerticalPosition::Top => "top",
                VerticalPosition::Bottom => "bottom",
            },
            match config.overlay.horizontal {
                HorizontalPosition::Left => "left",
                HorizontalPosition::Center => "center",
                HorizontalPosition::Right => "right",
            }
        )
    }
}

/// The Compact layout's effective position as a display string, via
/// `compact_effective` (independent fields when `compact_position_separate`
/// is set, otherwise the live Expanded position).
fn compact_position_label(config: &Config) -> String {
    let p = config.overlay.compact_effective();
    if p.x.is_some() {
        format!("Custom ({}, {})", p.x.unwrap_or(0), p.y.unwrap_or(0))
    } else {
        format!(
            "{}-{}",
            match p.vertical {
                VerticalPosition::Top => "top",
                VerticalPosition::Bottom => "bottom",
            },
            match p.horizontal {
                HorizontalPosition::Left => "left",
                HorizontalPosition::Center => "center",
                HorizontalPosition::Right => "right",
            }
        )
    }
}

/// Formats a pill duration for user-facing text: whole seconds render
/// without a fraction ("5s"), anything else keeps its exact sub-second value
/// ("1.5s"), so a custom 500 ms or 1500 ms duration never reads as "0s"/"1s".
fn format_duration_label(duration_ms: u64) -> String {
    if duration_ms.is_multiple_of(1000) {
        format!("{}s", duration_ms / 1000)
    } else {
        format!("{}s", duration_ms as f64 / 1000.0)
    }
}

/// The overlay's target display as a display string, e.g. "Active window",
/// "Primary", "Display 2". An index beyond the currently attached displays
/// still shows the configured intent, flagged as unavailable — the config is
/// not rewritten on a hot-unplug, so the label must not lie about it.
fn monitor_label(config: &Config, display_count: usize) -> String {
    match config.overlay.monitor {
        MonitorMode::ActiveWindow => "Active window".to_string(),
        MonitorMode::Primary => "Primary".to_string(),
        MonitorMode::Index(index) => {
            let n = index as usize;
            if n < display_count {
                format!("Display {}", n + 1)
            } else {
                format!("Display {} (unavailable)", n + 1)
            }
        }
    }
}

/// The next monitor mode when the settings row is clicked: Active window →
/// Primary → Display 1 → Display 2 → … → back to Active window. With fewer
/// than two displays the list degrades gracefully instead of offering an
/// index that could never resolve.
fn next_monitor_mode(current: MonitorMode, display_count: usize) -> MonitorMode {
    match current {
        MonitorMode::ActiveWindow => MonitorMode::Primary,
        MonitorMode::Primary => {
            if display_count > 1 {
                MonitorMode::Index(0)
            } else {
                MonitorMode::ActiveWindow
            }
        }
        MonitorMode::Index(index) => {
            if (index as usize) + 1 < display_count {
                MonitorMode::Index(index + 1)
            } else {
                MonitorMode::ActiveWindow
            }
        }
    }
}

fn position_parts(rect: &RECT, scale: f32) -> PositionParts {
    let control = row_split(rect, scale).control;
    let control_left = control.left;
    let control_right = control.right;
    let row1_h = (30.0 * scale) as i32;
    let gap = (6.0 * scale) as i32;
    let reset_w = (64.0 * scale) as i32;

    let value_row = RECT {
        left: control_left,
        top: rect.top,
        right: control_right - reset_w - (8.0 * scale) as i32,
        bottom: rect.top + row1_h,
    };
    let reset = RECT {
        left: control_right - reset_w,
        top: rect.top,
        right: control_right,
        bottom: rect.top + row1_h,
    };

    let row2_top = rect.top + row1_h + gap;
    let row2_bottom = rect.bottom - (4.0 * scale) as i32;
    let row2 = RECT {
        left: control_left,
        top: row2_top,
        right: control_right,
        bottom: row2_bottom,
    };
    let seg_gap = (4.0 * scale) as i32;
    let total = row2.right - row2.left;
    let w = (total - seg_gap * 6) / 7;
    let mut anchors = Vec::with_capacity(6);
    for i in 0..6 {
        anchors.push(RECT {
            left: row2.left + i * (w + seg_gap),
            top: row2.top,
            right: row2.left + (i + 1) * (w + seg_gap) - seg_gap,
            bottom: row2.bottom,
        });
    }
    let adjust = RECT {
        left: row2.left + 6 * (w + seg_gap),
        top: row2.top,
        right: row2.left + 7 * (w + seg_gap) - seg_gap,
        bottom: row2.bottom,
    };
    PositionParts {
        value_row,
        anchors,
        reset,
        adjust,
    }
}

const ANCHOR_LABELS: [&str; 6] = ["TL", "TC", "TR", "BL", "BC", "BR"];

/// Draws a small bordered button (active/hover highlighted with accent).
#[allow(clippy::too_many_arguments)]
/// Fixed-color brushes for the settings pane, created once with the window
/// and freed at destroy, so paints no longer create/delete ~40 brushes.
#[derive(Clone, Copy)]
struct SettingsBrushes {
    border: HBRUSH,
    surface: HBRUSH,
    hover: HBRUSH,
    accent: HBRUSH,
    /// Accent blended toward the surface at 28%, the fill of active segments.
    accent_soft: HBRUSH,
    /// Accent blended toward the surface at 45%, the hovered Adjust fill.
    adjust_hover: HBRUSH,
    /// Flat dark fill of idle outline buttons.
    small_fill: HBRUSH,
    /// Accent-blended hover fill of outline buttons.
    small_hover: HBRUSH,
}

#[allow(clippy::too_many_arguments)]
fn draw_segment_button(
    fonts: &FontProvider,
    hdc: HDC,
    rect: &RECT,
    label: &str,
    active: bool,
    hovered: bool,
    scale: f32,
    brushes: SettingsBrushes,
    colors: SettingsColors,
) {
    unsafe {
        let _ = FillRect(hdc, rect, if active { brushes.accent } else { brushes.border });
    }
    let inner = RECT {
        left: rect.left + 1,
        top: rect.top + 1,
        right: rect.right - 1,
        bottom: rect.bottom - 1,
    };
    unsafe {
        let fill = if active {
            brushes.accent_soft
        } else if hovered {
            brushes.hover
        } else {
            brushes.surface
        };
        let _ = FillRect(hdc, &inner, fill);
    }
    let mut t = inner;
    // Active labels sit on the accent fill: the system highlight-text pairing
    // under high contrast (guaranteed against the highlight), the surface text
    // otherwise. Inactive labels use the palette's muted color, which is
    // AA-lifted against the system surface under high contrast.
    let tc = if active {
        if colors.high_contrast {
            colors.accent_fill_text
        } else {
            colors.text
        }
    } else {
        colors.muted
    };
    draw_string(fonts, hdc, label, &mut t, (10.0 * scale) as i32, tc, active, true);
}

/// Draws an outline button (accent border, dark fill, accent label).
#[allow(clippy::too_many_arguments)]
fn draw_small_button(
    fonts: &FontProvider,
    hdc: HDC,
    rect: &RECT,
    label: &str,
    accent: [u8; 4],
    hovered: bool,
    scale: f32,
    brushes: SettingsBrushes,
) {
    unsafe {
        let _ = FillRect(hdc, rect, brushes.accent);
    }
    let inner = RECT {
        left: rect.left + 1,
        top: rect.top + 1,
        right: rect.right - 1,
        bottom: rect.bottom - 1,
    };
    unsafe {
        let _ = FillRect(
            hdc,
            &inner,
            if hovered {
                brushes.small_hover
            } else {
                brushes.small_fill
            },
        );
    }
    let mut t = inner;
    draw_string(fonts, hdc, label, &mut t, (10.0 * scale) as i32, accent, true, true);
}

fn segment_rects(rect: &RECT, count: usize, gap: i32) -> Vec<RECT> {
    let total = rect.right - rect.left;
    let w = (total - gap * (count as i32 - 1)) / count as i32;
    (0..count)
        .map(|i| RECT {
            left: rect.left + (i as i32) * (w + gap),
            top: rect.top,
            right: (rect.left + ((i as i32) + 1) * (w + gap) - gap).min(rect.right),
            bottom: rect.bottom,
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HistoryDisposition {
    /// This event actually reached the notification pill.
    Shown,
    /// Notifications were disabled when the event arrived.
    NotificationsPaused,
    /// The source repeated a state already represented by the pill.
    Redundant,
    /// The source/session was deliberately not tracked (allow-list or churn protection).
    Rejected,
    /// WinGlance's media worker stopped after exhausting its restart budget.
    InternalFailure,
}

impl HistoryDisposition {
    fn shown(self) -> bool {
        matches!(self, Self::Shown)
    }

    fn detail(self) -> Option<&'static str> {
        match self {
            Self::Shown => None,
            Self::NotificationsPaused => Some("track pills paused"),
            Self::Redundant => Some("redundant media update"),
            Self::Rejected => Some("source not tracked (allowed-app filter or churn protection)"),
            Self::InternalFailure => Some("internal media worker failure"),
        }
    }
}

#[derive(Debug, Clone)]
struct HistoryEntry {
    /// Monotonic per-window id, so an in-place metadata refresh can find
    /// exactly the row it belongs to — a title/artist/source match cannot
    /// distinguish two same-named media (an audio track and its video) that
    /// legitimately occupy two rows.
    id: u64,
    at: OffsetDateTime,
    /// Pre-formatted HH:MM:SS time, so the listbox paint never re-formats
    /// (or allocates) per row per repaint.
    at_label: String,
    /// All nine column strings precomputed at push time (see
    /// `history_cell_texts`): the owner-draw paint reads them directly, so a
    /// scroll repaint allocates nothing per cell.
    cells: [String; 9],
    track: TrackInfo,
    state: PlaybackState,
    /// Why this event did or did not reach the notification surface.
    /// Only `Shown` rows are highlighted; every other disposition stays
    /// visible but muted with a truthful tooltip reason.
    disposition: HistoryDisposition,
}

struct History {
    entries: VecDeque<HistoryEntry>,
    cap: usize,
    /// Id the next pushed entry receives.
    next_id: u64,
}

impl History {
    fn new(cap: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            cap,
            next_id: 0,
        }
    }

    /// Pushes a new entry at the front: the history is a reverse list, newest
    /// first, matching the listbox rendering order. Returns the entry's id.
    fn push(&mut self, mut entry: HistoryEntry) -> u64 {
        entry.id = self.next_id;
        self.next_id += 1;
        self.entries.push_front(entry);
        while self.entries.len() > self.cap {
            self.entries.pop_back();
        }
        self.next_id - 1
    }

    fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    fn iter(&self) -> impl Iterator<Item = &HistoryEntry> {
        self.entries.iter()
    }
}

struct CurrentActivity {
    track: TrackInfo,
    state: PlaybackState,
    /// Precomputed metadata row used by the Activity paint. Refreshed only
    /// when TrackChanged replaces/refreshes `track`; WM_PAINT reads it without
    /// rebuilding or allocating the derived string.
    meta_line: String,
    /// Cached GDI source for AlphaBlend of the decoded artwork: a memory DC
    /// with the premultiplied pixels in a DIB section, built once per decode
    /// so repaints blend without per-paint DC/DIB allocation. Built directly
    /// from `track.decoded_art` (the worker's premultiplied BGRA) on the
    /// first paint that needs it — no intermediate byte copy is kept.
    art_blit: Option<ArtBlit>,
    /// FNV-1a of the artwork bytes this cache was decoded from, so a metadata
    /// refresh with unchanged artwork does not re-decode.
    art_fingerprint: Option<u64>,
    /// A decode failure is cached: with this set, paint skips the retry until
    /// the artwork bytes change, so a corrupt cover is attempted once instead
    /// of on every repaint.
    art_decode_failed: bool,
    /// Cached GDI source for the source-app icon. Built lazily from
    /// `track.app_icon` (the worker's premultiplied BGRA at 24×24) on first
    /// paint. The icon data is already in memory (Arc-shared); this blit
    /// adds ~2.4 KB (24×24×4 pixel data + GDI handles).
    icon_blit: Option<ArtBlit>,
}

/// Cached memory DC + DIB section holding the decoded premultiplied artwork
/// pixels, used as the AlphaBlend source. Freed with the activity (track
/// change) or at window destruction.
struct ArtBlit {
    mem: HDC,
    hbm: HBITMAP,
    old: HGDIOBJ,
    base: i32,
}

impl Drop for ArtBlit {
    fn drop(&mut self) {
        unsafe {
            let _ = select_object(self.mem, self.old);
            let _ = delete_object(self.hbm);
            let _ = DeleteDC(self.mem);
        }
    }
}

/// An owned GDI brush handle deleted exactly once on drop. Wraps the main
/// window's long-lived brushes so ownership cannot drift between creation and
/// teardown — a brush field added without extending WM_DESTROY previously
/// leaked its handle.
struct OwnedBrush(HBRUSH);

impl OwnedBrush {
    fn null() -> Self {
        Self(HBRUSH::default())
    }

    fn new(brush: HBRUSH) -> Self {
        Self(brush)
    }

    fn get(&self) -> HBRUSH {
        self.0
    }
}

impl Drop for OwnedBrush {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                let _ = delete_object(self.0);
            }
        }
    }
}

/// `OwnedBrush` for the history listbox font (same ownership contract).
struct OwnedFont(HFONT);

impl OwnedFont {
    fn null() -> Self {
        Self(HFONT::default())
    }

    fn new(font: HFONT) -> Self {
        Self(font)
    }

    fn get(&self) -> HFONT {
        self.0
    }
}

impl Drop for OwnedFont {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                let _ = delete_object(self.0);
            }
        }
    }
}

struct MainWindowState {
    hwnd: HWND,
    instance: HINSTANCE,
    config: Arc<RwLock<Config>>,
    queue: EventQueue,
    overlay_hwnd: HWND,
    listbox: HWND,
    current: Option<CurrentActivity>,
    /// The history row id `current` was appended as, so an in-place metadata
    /// refresh updates exactly that row — a title/artist/source lookup would
    /// match an older same-named row (audio track vs its video) first.
    current_entry_id: Option<u64>,
    history: History,
    listbox_font: OwnedFont,
    fonts: FontProvider,
    gray_brush: OwnedBrush,
    accent_brush: OwnedBrush,
    black_brush: OwnedBrush,
    sidebar_bg_brush: OwnedBrush,
    sidebar_highlight_brush: OwnedBrush,
    settings_border_brush: OwnedBrush,
    settings_surface_brush: OwnedBrush,
    settings_hover_brush: OwnedBrush,
    /// The Settings pane's effective colors (see `settings_colors_for`),
    /// snapshotted whenever the brushes are (re)built so the paint reads one
    /// consistent set per frame.
    settings_colors: SettingsColors,
    /// Brush for the dedicated keyboard-focus outline.
    settings_focus_brush: OwnedBrush,
    settings_accent_soft_brush: OwnedBrush,
    settings_adjust_hover_brush: OwnedBrush,
    settings_small_fill_brush: OwnedBrush,
    settings_small_hover_brush: OwnedBrush,
    history_header_brush: OwnedBrush,
    history_selected_brush: OwnedBrush,
    history_row_even_brush: OwnedBrush,
    history_row_odd_brush: OwnedBrush,
    /// Effective accent: the playing song's album palette primary (guarded
    /// against the settings surface so accent text stays readable), falling
    /// back to the configured accent. Rebuilt when the artwork changes.
    accent_color: [u8; 4],
    /// Effective secondary accent: the album palette secondary, falling back
    /// to the configured accent. Drives the dark highlight surfaces (sidebar
    /// active pane, history selection).
    accent_secondary: [u8; 4],
    /// The decoded artwork the current accent was derived from. The palette
    /// is recomputed only when this `Arc` changes.
    accent_art_source: Option<Arc<[u8]>>,
    /// The effective worker palette the current accent was derived from.
    /// Tracked separately from `accent_art_source`: an artless track can
    /// change palette (the worker's last-shown carry, then its idle reset)
    /// while the decoded-art `Arc` stays `None`, and that change must rebuild
    /// the accent.
    accent_palette_source: Option<crate::palette::Palette>,
    active_pane: Pane,
    /// Hovered settings control (row index, sub-control) under the pointer
    /// for highlight. Pointer hover is independent from keyboard focus.
    settings_pointer_hover: Option<(usize, SettingSub)>,
    /// Keyboard focus cursor in the Settings pane (row index, sub-control).
    /// Drives the focus outline, keyboard navigation, and UIA focus reporting;
    /// pointer movement and pointer leave never clear it.
    settings_keyboard_focus: Option<(usize, SettingSub)>,
    /// Vertical scroll offset (client pixels) for the Settings pane. Every
    /// settings layout rect is shifted up by this amount, so all controls stay
    /// reachable on a small viewport. Zero when the content fits.
    settings_scroll_y: i32,
    /// Memoized laid-out Settings pane (see `settings_items`); keyed by
    /// `SettingsLayoutKey` so it can never serve a stale layout.
    settings_layout_cache: RefCell<Option<(SettingsLayoutKey, SettingsLayout)>>,
    /// Native TOOLTIPS_CLASS control showing full history details on hover.
    /// Driven in TRACK MODE: one registered tool, activated by us — the
    /// control never hit-tests or tracks the mouse (its per-window tracking
    /// proved unreliable here), the window's own hover poll decides when a
    /// tooltip is due and where it points.
    tooltip_ctrl: HWND,
    /// UTF-16 buffer backing the native tooltip's `lpszText` pointer. The
    /// tooltip control requests text on demand via `TTN_GETDISPINFO` and reads
    /// the pointer while shown; a single window-owned buffer is enough because
    /// the previous tooltip is already hidden when the next request arrives.
    /// `winutil::wide` appends the trailing NUL.
    tooltip_text: Vec<u16>,
    /// The hover state of the manual track-mode tooltip: which listbox row
    /// (listbox item index, row 0 = header) and column is under the cursor,
    /// None when over nothing tooltip-worthy. Some(_) means a dwell timer may
    /// be running or the tooltip is up.
    tooltip_hover: Option<(usize, usize)>,
    /// When the current hover began; the tooltip shows after
    /// history_tooltip_dwell_ms of stillness on the same cell.
    tooltip_hover_since: Option<Instant>,
    /// Whether the track tooltip is currently visible.
    tooltip_shown: bool,
    /// Whether the single track tool has been registered with the control.
    track_tool_registered: bool,
    /// Set when an event batch changed the list; the live tooltip re-renders
    /// once per batch instead of once per event.
    tooltips_dirty: bool,
    /// Timestamp of the last successful Copy logs completion, for the
    /// "Copied" feedback.
    logs_copied_at: Option<Instant>,
    /// In-flight Copy logs request (generation + cancellation flag), None
    /// while idle. While Some(_), the button paints "Copying…".
    logs_copy_request: Option<PendingLogsCopy>,
    /// Monotonic Copy logs generation; each click supersedes the previous
    /// request so only its own completion can update the button or timer.
    logs_copy_generation: u64,
    /// Completion slot written by the Copy logs worker before it posts
    /// `WM_LOGS_COPY_RESULT_MSG`. Only the newest generation is retained.
    logs_copy_result: LogsCopyResultSlot,
    /// Timestamp of the last "Open logs" press, for the "Opened" feedback.
    logs_opened_at: Option<Instant>,
    /// Timestamp of the last "Open config" press, for the "Opened" feedback.
    config_opened_at: Option<Instant>,
    /// Persistent warning when the config cannot be (or was not) persisted;
    /// painted as a banner in the Settings pane until a save succeeds or the
    /// run ends. None while persistence works normally.
    config_status: Option<ConfigStatus>,
    /// Shared slot for the process picker's confirmed allow-list patterns. The
    /// picker writes the result here and posts a bare `PICKER_RESULT_MSG`; no
    /// pointer ever crosses the message boundary. A same-thread handoff: the
    /// write (the picker's wndproc) and the take (this handler) both run in
    /// UI-thread message handlers serialized by the loop, so the slot is a
    /// memory-sharing vehicle, not a cross-thread guard — a stale or
    /// foreign-posted message takes `None` and is a no-op.
    picker_result: Arc<Mutex<Option<Vec<String>>>>,
    /// Shared slot for the Auto-compact apps picker, which posts
    /// `AUTO_SOURCES_RESULT_MSG` (same contract as `picker_result`).
    auto_sources_result: Arc<Mutex<Option<Vec<String>>>>,
    /// Shared slot for the pinned-source picker's confirmed pattern(s). The
    /// picker runs single-select, so the slot holds at most one entry, posted
    /// via `PINNED_SOURCE_RESULT_MSG` (same contract as `picker_result`).
    pinned_source_result: Arc<Mutex<Option<Vec<String>>>>,
    /// Last playback state each source app reported, so a new track from a
    /// source starts with its own state instead of inheriting the previous
    /// activity's (which may belong to another app).
    source_states: HashMap<SourceIdentity, PlaybackState>,
    /// Insertion order of `source_states` keys, so the map can be capped by
    /// forgetting the oldest sources first.
    source_order: VecDeque<SourceIdentity>,
    /// Wake flag for the event queue: `true` while a `MEDIA_EVENT_MSG` is in
    /// flight. The forwarder and this window only post when the flag was
    /// clear, so an event burst collapses into one wake message per drain.
    wake: Arc<AtomicBool>,
    /// Sender half of the worker's merged signal channel, used to post
    /// best-effort wake-up hints after a control-mailbox push. The worker
    /// never polls the shared config, so every settings/tray change that
    /// affects its behavior (notifications toggle, media-sources allow list)
    /// is pushed into `control_mailbox` here.
    control_tx: SyncSender<Signal>,
    /// Latest-value mailbox carrying worker control commands (see
    /// `smtc::ControlMailbox`). Pushes never drop and survive worker
    /// restarts, unlike the channel-borne `Signal::Control` commands this
    /// replaced.
    control_mailbox: Arc<Mutex<ControlMailbox>>,
    /// Whether the position indicator in the Activity pane is hovered.
    position_hover: bool,
    /// Attempts consumed by the initial tray-add retry timer (see
    /// `TRAY_RETRY_TIMER_ID`). Zero while the icon is up or the budget is
    /// spent.
    tray_add_attempts: u32,
    /// The tip text currently set on the tray icon, so an event batch that
    /// leaves the track unchanged skips the `NIM_MODIFY` round trip.
    last_tray_tip: String,
}

/// Set when this window's WM_NCCREATE claims the state box handed over in
/// `lpCreateParams`, so a failed CreateWindowExW can tell whether the box was
/// taken by the system (and freed in WM_NCDESTROY) or still belongs to the
/// caller. See `winutil::StateClaim` for the shared mechanics.
static MAIN_STATE_CLAIMED: StateClaim = StateClaim::new();

/// Creates the main window: a maximized tracker with current activity,
/// per-session history, and a tray icon. The caller runs the message loop.
pub fn create_window(
    config: Arc<RwLock<Config>>,
    queue: EventQueue,
    overlay_hwnd: HWND,
    wake: Arc<AtomicBool>,
    control_tx: SyncSender<Signal>,
    control_mailbox: Arc<Mutex<ControlMailbox>>,
) -> Result<HWND> {
    let module = unsafe { GetModuleHandleW(None) }.context("getting the process module")?;
    let instance: HINSTANCE = module.into();
    let class_name = wide(MAIN_WINDOW_CLASS);
    register_main_class(instance, &class_name)?;

    let mut state = Box::new(MainWindowState::new(
        config.clone(),
        queue,
        overlay_hwnd,
        instance,
        control_tx,
        control_mailbox,
    ));
    state.wake = wake;
    let state_ptr = Box::into_raw(state);
    MAIN_STATE_CLAIMED.reset();
    let hwnd = unsafe {
        crate::winapi::create_window(
            windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE::default(),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(wide("WinGlance").as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            0,
            0,
            800,
            600,
            None,
            None,
            instance,
            Some(state_ptr.cast()),
        )
    };
    let hwnd = match hwnd {
        Ok(hwnd) => hwnd,
        Err(error) => {
            // The state box is owned by the window from WM_NCCREATE onward and
            // freed in WM_NCDESTROY. WM_NCCREATE flips MAIN_STATE_CLAIMED when
            // it takes the box; if it never ran (a creation failure before the
            // window object existed), the box still belongs to us and must be
            // freed here — otherwise it leaks. When WM_NCCREATE did run, the
            // system tears the window down through WM_NCDESTROY first, so
            // freeing the box here would double-free it.
            if let Some(state) = MAIN_STATE_CLAIMED.take_unclaimed(state_ptr) {
                drop(state);
            }
            return Err(error.into());
        }
    };

    // Hide-on-start unless this is the very first run (the launch that just
    // created config.toml): a first manual launch shows the tracking window
    // once so the app is discoverable, while `start_in_tray` keeps every
    // later launch — autostart at logon included — silent.
    let show_window_once = {
        let cfg = config.read().unwrap_or_else(|poisoned| poisoned.into_inner());
        cfg.first_run || !cfg.behavior.start_in_tray
    };
    unsafe {
        if show_window_once {
            let _ = ShowWindow(hwnd, SW_SHOWMAXIMIZED);
            // The tooltip timer is normally started by show_window(); this
            // visible-at-start path bypasses it, so start it and sync once
            // here (the window is already shown, so sync_tooltips can run).
            let _ = set_timer(hwnd, TIMER_TOOLTIPS_ID, TOOLTIP_POLL_MS, None);
            let state_ref = &mut *state_ptr;
            state_ref.sync_tooltips();
        } else {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
    if let Err(error) = install_tray_icon(hwnd) {
        // A failed initial add (Explorer not up yet at logon, a transient
        // shell state) must not abort startup silently: retry on a window
        // timer on a backoff schedule (2 s doubling to 60 s), then give up
        // with one bounded error. A later Explorer restart still recovers
        // the icon via TaskbarCreated.
        warn!("initial tray add failed ({error}); retrying on the backoff schedule");
        unsafe {
            (*state_ptr).tray_add_attempts = 1;
            let _ = set_timer(hwnd, TRAY_RETRY_TIMER_ID, TRAY_RETRY_INTERVAL_MS, None);
        }
    } else {
        debug!("tray icon installed");
    }
    Ok(hwnd)
}

/// Upper bound on the remembered per-source playback states. A system that
/// churns through many SMTC sources (apps that recreate their session on
/// every launch) must not grow the map without bound; beyond it the oldest
/// sources are forgotten and fall back to the default `Playing` state.
const SOURCE_STATES_CAP: usize = 64;

/// Computes the document scroll offset needed to recenter a Settings
/// focus target whose `client_y` is already in client coordinates. Keeping
/// the current scroll separate is the important invariant: adding it to the
/// visibility comparison double-counts the offset once the pane has scrolled.
fn settings_focus_scroll_y(current_scroll: i32, client_y: i32, client_h: i32, row_h: i32) -> i32 {
    let margin = row_h / 2;
    if client_y < margin || client_y > client_h - margin {
        current_scroll.saturating_add(client_y - client_h / 2)
    } else {
        current_scroll
    }
}

impl MainWindowState {
    fn cfg(&self) -> std::sync::RwLockReadGuard<'_, Config> {
        self.config.read().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Mutates the config under a single write-lock scope, then persists it
    /// through `save_checked` (which refuses to clobber a file edited on disk
    /// since load). Never call `self.cfg()` (a read lock) from inside
    /// `mutate`. The lock is released before `save_checked`: the disk write
    /// would otherwise stall every config read (the SMTC worker's flush
    /// decisions, the overlay's behavior flags) for its duration. The clone is
    /// safe because the main window is the single writer — no other site can
    /// change the config between the lock release and the save.
    fn mutate_config(&mut self, mutate: impl FnOnce(&mut Config)) {
        // A poisoned lock still yields the (possibly stale) config;
        // recovering beats panicking on the UI thread for the rest of
        // the run.
        let mut changed = {
            let mut cfg = self.config.write().unwrap_or_else(|poisoned| poisoned.into_inner());
            mutate(&mut cfg);
            crate::overlay::refresh_monitor_identities(&mut cfg);
            cfg.clone()
        };
        self.persist_change(&mut changed);
        self.schedule_settings_preview();
    }

    /// Queue the temporary live-preview pass instead of running it inline.
    /// Most settings have a dedicated overlay push immediately after
    /// `mutate_config`; deferring by one message-loop turn preserves those
    /// semantics, then refreshes the complete snapshot and timer once.
    fn schedule_settings_preview(&self) {
        if self.hwnd.0.is_null() {
            return;
        }
        if unsafe { post_message(self.hwnd, WM_SETTINGS_PREVIEW_MSG, WPARAM(0), LPARAM(0)) }.is_err() {
            debug!("posting the settings live-preview refresh failed");
        }
    }

    /// Runs `save_checked` on the already-mutated clone and mirrors the
    /// outcome into `config_status` (the persistent Settings banner) and back
    /// into the shared config's revision on success. Logs the outcome so a
    /// conflict or disabled persistence is never silent.
    fn persist_change(&mut self, changed: &mut Config) {
        match changed.save_checked() {
            Ok(SaveOutcome::Saved(revision)) => {
                self.config
                    .write()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .revision = Some(revision);
                if self.config_status.is_some() {
                    self.config_status = None;
                    self.invalidate();
                }
            }
            Ok(SaveOutcome::Conflict) => {
                warn!(
                    "config.toml changed on disk since it was loaded; this settings change applies in memory only, nothing was written"
                );
                if self.config_status != Some(ConfigStatus::Conflict) {
                    self.config_status = Some(ConfigStatus::Conflict);
                    self.invalidate();
                }
            }
            Ok(SaveOutcome::PersistenceDisabled) => {
                if self.config_status != Some(ConfigStatus::PersistenceDisabled) {
                    self.config_status = Some(ConfigStatus::PersistenceDisabled);
                    self.invalidate();
                }
            }
            Err(error) => {
                // The setting already changed in memory; without this banner
                // the UI would look persisted until a restart silently
                // discards the change. The detailed error chain goes to the
                // log; the banner carries only the bounded category.
                error!("saving config after a settings change failed: {error:#}");
                let status = ConfigStatus::SaveFailed(SaveFailKind::from_error(&error));
                if self.config_status != Some(status) {
                    self.config_status = Some(status);
                    self.invalidate();
                }
            }
        }
    }

    fn new(
        config: Arc<RwLock<Config>>,
        queue: EventQueue,
        overlay_hwnd: HWND,
        instance: HINSTANCE,
        control_tx: SyncSender<Signal>,
        control_mailbox: Arc<Mutex<ControlMailbox>>,
    ) -> Self {
        Self {
            hwnd: HWND::default(),
            instance,
            config,
            queue,
            overlay_hwnd,
            listbox: HWND::default(),
            current: None,
            current_entry_id: None,
            history: History::new(HISTORY_CAP),
            listbox_font: OwnedFont::null(),
            fonts: FontProvider::new(96),
            gray_brush: OwnedBrush::null(),
            accent_brush: OwnedBrush::null(),
            black_brush: OwnedBrush::null(),
            sidebar_bg_brush: OwnedBrush::null(),
            sidebar_highlight_brush: OwnedBrush::null(),
            settings_border_brush: OwnedBrush::null(),
            settings_surface_brush: OwnedBrush::null(),
            settings_hover_brush: OwnedBrush::null(),
            settings_colors: settings_colors_for(&crate::winutil::SystemPreferences::DEFAULT),
            settings_focus_brush: OwnedBrush::null(),
            settings_accent_soft_brush: OwnedBrush::null(),
            settings_adjust_hover_brush: OwnedBrush::null(),
            settings_small_fill_brush: OwnedBrush::null(),
            settings_small_hover_brush: OwnedBrush::null(),
            history_header_brush: OwnedBrush::null(),
            history_selected_brush: OwnedBrush::null(),
            history_row_even_brush: OwnedBrush::null(),
            history_row_odd_brush: OwnedBrush::null(),
            accent_color: [0, 0, 0, 255],
            accent_secondary: [0, 0, 0, 255],
            accent_art_source: None,
            accent_palette_source: None,
            active_pane: Pane::Activity,
            settings_pointer_hover: None,
            settings_keyboard_focus: None,
            settings_scroll_y: 0,
            settings_layout_cache: RefCell::new(None),
            tooltip_ctrl: HWND::default(),
            tooltip_text: Vec::new(),
            tooltip_hover: None,
            tooltip_hover_since: None,
            tooltip_shown: false,
            track_tool_registered: false,
            tooltips_dirty: false,
            logs_copied_at: None,
            logs_copy_request: None,
            logs_copy_generation: 0,
            logs_copy_result: Arc::new(Mutex::new(None)),
            logs_opened_at: None,
            config_opened_at: None,
            config_status: None,
            picker_result: Arc::new(Mutex::new(None)),
            auto_sources_result: Arc::new(Mutex::new(None)),
            pinned_source_result: Arc::new(Mutex::new(None)),
            source_states: HashMap::new(),
            source_order: VecDeque::new(),
            wake: Arc::new(AtomicBool::new(false)),
            control_tx,
            control_mailbox,
            position_hover: false,
            tray_add_attempts: 0,
            last_tray_tip: TRAY_TIP_FALLBACK.to_string(),
        }
    }

    /// Creates the history listbox font at the given scale, matching the
    /// height the rows are laid out at. Recreated when the DPI changes.
    fn make_listbox_font(scale: f32) -> HFONT {
        let font_name = wide("Segoe UI");
        unsafe {
            create_font(
                -((13.0 * scale).round() as i32).max(1),
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET.0 as u32,
                OUT_DEFAULT_PRECIS.0 as u32,
                CLIP_DEFAULT_PRECIS.0 as u32,
                CLEARTYPE_QUALITY.0 as u32,
                DEFAULT_PITCH.0 as u32 | FF_DONTCARE.0 as u32,
                PCWSTR(font_name.as_ptr()),
            )
        }
    }

    /// Reacts to the window moving to a monitor with a different DPI: the
    /// listbox font, the row height and the tooltip geometry are frozen at
    /// the creation DPI otherwise, leaving rows overlapping the header after
    /// a cross-DPI move.
    fn on_dpi_changed(&mut self, dpi: u32) {
        debug!("DPI changed to {dpi}");
        let scale = dpi.max(96) as f32 / 96.0;
        // Assigning over the field drops the previous font exactly once.
        self.listbox_font = OwnedFont::new(Self::make_listbox_font(scale));
        self.fonts = FontProvider::new(dpi);
        if !self.listbox.0.is_null() {
            unsafe {
                let item_h = (18.0 * scale).round() as i32;
                let _ = send_message(self.listbox, LB_SETITEMHEIGHT, WPARAM(0), LPARAM(item_h as isize));
                let _ = send_message(
                    self.listbox,
                    WM_SETFONT,
                    WPARAM(self.listbox_font.get().0 as usize),
                    LPARAM(1),
                );
            }
        }
        self.layout();
        self.sync_tooltips();
        self.invalidate();
    }

    fn create_children(&mut self) {
        let scale = unsafe { GetDpiForWindow(self.hwnd).max(96) } as f32 / 96.0;
        self.listbox_font = OwnedFont::new(Self::make_listbox_font(scale));
        self.gray_brush = OwnedBrush::new(unsafe { CreateSolidBrush(colorref(0x1E, 0x1E, 0x1E)) });
        // Fixed-color brushes for the panes, created once instead of per paint
        // (a settings repaint previously created ~40 brushes).
        self.black_brush = OwnedBrush::new(unsafe { CreateSolidBrush(COLORREF(0)) });
        self.sidebar_bg_brush = OwnedBrush::new(unsafe { CreateSolidBrush(COLORREF(0x0A0A0A)) });
        // The settings brushes (surface/border/hover/focus/small-fill) come
        // from the effective color set — see `rebuild_settings_appearance`.
        self.rebuild_settings_appearance();
        // History-row brushes: a fixed four-color set, created once instead of
        // per owner-draw row (every scroll tick repaints every visible row).
        self.history_header_brush = OwnedBrush::new(unsafe { CreateSolidBrush(COLORREF(0x00141414)) });
        self.history_row_even_brush = OwnedBrush::new(unsafe { CreateSolidBrush(COLORREF(0)) });
        self.history_row_odd_brush = OwnedBrush::new(unsafe { CreateSolidBrush(COLORREF(0x000E0E0E)) });
        // The accent-derived brushes start from the configured accent (the
        // default pink theme) and are rebuilt when the playing song's artwork
        // changes (see `update_accent`). The highlight surfaces (sidebar
        // active pane, history selection) are dark tints of the secondary
        // accent — the whole theme is accent-based, with no fixed blue/green
        // tones.
        (self.accent_color, self.accent_secondary) = accent_from_art(None, None, self.cfg().appearance.accent_color);
        self.rebuild_accent_brushes();

        self.listbox = unsafe {
            crate::winapi::create_window(
                windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE::default(),
                PCWSTR(wide("LISTBOX").as_ptr()),
                PCWSTR::null(),
                WS_CHILD
                    | WS_VISIBLE
                    | WS_VSCROLL
                    | WINDOW_STYLE(LBS_OWNERDRAWFIXED as u32 | LBS_HASSTRINGS as u32 | LBS_NOINTEGRALHEIGHT as u32),
                0,
                0,
                0,
                0,
                Some(self.hwnd),
                Some(HMENU(LISTBOX_ID as *mut c_void)),
                self.instance,
                None,
            )
        }
        .unwrap_or_default();
        if !self.listbox.0.is_null() {
            unsafe {
                let scale = GetDpiForWindow(self.hwnd).max(96) as f32 / 96.0;
                let item_h = (18.0 * scale).round() as i32;
                let _ = send_message(self.listbox, LB_SETITEMHEIGHT, WPARAM(0), LPARAM(item_h as isize));
                let _ = send_message(
                    self.listbox,
                    WM_SETFONT,
                    WPARAM(self.listbox_font.get().0 as usize),
                    LPARAM(1),
                );
                // The header row's listbox string is a placeholder — the
                // owner-draw paint renders the real per-column headers from
                // HISTORY_COLUMNS. Kept non-empty so the row exists to be
                // drawn and hit.
                let header = wide("HISTORY");
                log_lb_result(
                    send_message(self.listbox, LB_ADDSTRING, WPARAM(0), LPARAM(header.as_ptr() as isize)),
                    "add header",
                );
            }
            self.layout();
            self.install_tooltip();
        }
    }

    /// Creates the native TOOLTIPS_CLASS control for the history listbox.
    /// Windows subclasses the listbox internally (TTF_SUBCLASS) and fetches
    /// per-item text through TTN_GETDISPINFO, so no custom window procs or
    /// subclassing are needed here.
    fn install_tooltip(&mut self) {
        let created = unsafe {
            crate::winapi::create_window(
                WS_EX_TOPMOST,
                TOOLTIPS_CLASSW,
                PCWSTR::null(),
                WINDOW_STYLE(TTS_NOPREFIX | TTS_ALWAYSTIP) | WS_POPUP,
                0,
                0,
                0,
                0,
                Some(self.hwnd),
                None,
                self.instance,
                None,
            )
        };
        // A failed creation is otherwise silent forever (every later
        // operation null-guards), so log the Win32 error — an unregistered
        // class, for example, reads ERROR_CANNOT_FIND_WND_CLASS (1407).
        if let Err(error) = &created {
            log::debug!("history tooltip control creation failed: {error}");
        }
        self.tooltip_ctrl = created.unwrap_or_default();
        if !self.tooltip_ctrl.0.is_null() {
            self.apply_history_tooltip_theme();
            unsafe {
                let _ = send_message(
                    self.tooltip_ctrl,
                    TTM_SETMAXTIPWIDTH,
                    WPARAM(0),
                    LPARAM(TOOLTIP_MAX_TIP_WIDTH as isize),
                );
            }
            self.sync_tooltips();
        }
    }

    /// Applies the dark Settings palette (or the system info colors under a
    /// high-contrast theme) to the history-row hover tooltip only. Visual
    /// styles are turned off on that control alone so the system tooltip
    /// theme does not override the colors; other tooltips are untouched.
    fn apply_history_tooltip_theme(&self) {
        if self.tooltip_ctrl.0.is_null() {
            return;
        }
        // Empty strings, not null: null means "use the current app/id list".
        let empty = wide("");
        unsafe {
            if let Err(error) = set_window_theme(self.tooltip_ctrl, PCWSTR(empty.as_ptr()), PCWSTR(empty.as_ptr())) {
                debug!("history tooltip visual styles could not be disabled: {error}");
            }
        }
        let colors = self.settings_colors;
        let (bg, fg) = if colors.high_contrast {
            (sys_color_rgba(COLOR_INFOBK), sys_color_rgba(COLOR_INFOTEXT))
        } else {
            (colors.surface, colors.text)
        };
        let bg = colorref(bg[0], bg[1], bg[2]);
        let fg = colorref(fg[0], fg[1], fg[2]);
        unsafe {
            let _ = send_message(self.tooltip_ctrl, TTM_SETTIPBKCOLOR, WPARAM(bg.0 as usize), LPARAM(0));
            let _ = send_message(self.tooltip_ctrl, TTM_SETTIPTEXTCOLOR, WPARAM(fg.0 as usize), LPARAM(0));
        }
    }
    /// Shows or hides the pane-owned child windows (history listbox and its
    /// tooltip) to match the active pane. Called on pane switches and on
    /// window show/hide — not from WM_PAINT, which would call ShowWindow on
    /// every repaint.
    fn apply_pane(&mut self) {
        if self.active_pane != Pane::Activity {
            self.hide_track_tooltip_transition();
        }
        unsafe {
            let _ = ShowWindow(
                self.listbox,
                if self.active_pane == Pane::Activity {
                    SW_SHOW
                } else {
                    SW_HIDE
                },
            );
            if self.active_pane != Pane::Activity {
                let _ = ShowWindow(self.tooltip_ctrl, SW_HIDE);
                // The dynamic settings scrollbar belongs to the Settings pane
                // alone; leaving the pane hides it even when the document
                // still overflows.
                let _ = ShowScrollBar(self.hwnd, SB_VERT, false);
            }
        }
    }

    /// The configured dwell time for the history tooltip (clamped by
    /// `Config::normalize`).
    fn history_tooltip_dwell_ms(&self) -> u64 {
        self.cfg().behavior.history_tooltip_dwell_ms
    }

    /// Drives the track-mode tooltip from the window's own hover poll (the
    /// TOOLTIP_POLL_MS timer). The
    /// control is never asked to hit-test or track: one tool is registered
    /// once, and this method decides each tick whether a tooltip is due —
    /// cursor over a history cell for the configured dwell — then activates,
    /// positions and feeds it text, or hides it. All hit-testing runs on
    /// coordinates we verify ourselves; nothing depends on comctl32's mouse
    /// handling, which proved unreliable across every registration scheme.
    fn sync_tooltips(&mut self) {
        if !unsafe { IsWindowVisible(self.hwnd).as_bool() } || self.active_pane != Pane::Activity {
            self.hide_track_tooltip_transition();
            return;
        }
        if self.tooltip_ctrl.0.is_null() || self.listbox.0.is_null() {
            return;
        }
        unsafe {
            if !self.track_tool_registered {
                let mut tool = ToolInfo {
                    cb_size: TOOLINFO_CB_SIZE_V2,
                    u_flags: TRACK_TOOL_FLAGS,
                    hwnd: self.hwnd,
                    u_id: NOW_PLAYING_TOOL_ID,
                    rect: RECT::default(),
                    hinst: HINSTANCE::default(),
                    lpsz_text: LPSTR_TEXTCALLBACK as *mut u16,
                    l_param: 0,
                    lp_reserved: std::ptr::null_mut(),
                };
                let added = send_message(
                    self.tooltip_ctrl,
                    TTM_ADDTOOLW,
                    WPARAM(0),
                    LPARAM(&mut tool as *mut _ as isize),
                );
                self.track_tool_registered = added.0 != 0;
                log::debug!("track tooltip tool registered: {}", self.track_tool_registered);
            }

            // Where is the cursor, in listbox client coordinates?
            let mut point = POINT::default();
            let _ = GetCursorPos(&mut point);
            // Ownership gate: GetCursorPos is global, so without a check the
            // hit-test fires while the cursor is over another application.
            // The tooltip may fire when either (a) the window under the
            // cursor belongs to our UI thread, or (b) WinGlance is the
            // foreground window and the cursor geometrically falls inside us
            // — a topmost fullscreen game can sit above our foreground
            // window, and the user is interacting with WinGlance, not with
            // what covers it. Any other combination (another app foreground,
            // cursor over it) stays silent.
            let under = WindowFromPoint(point);
            let same_thread = GetWindowThreadProcessId(under, None) == GetCurrentThreadId();
            let mut in_main = point;
            let _ = ScreenToClient(self.hwnd, &mut in_main);
            let mut main_client = RECT::default();
            let _ = GetClientRect(self.hwnd, &mut main_client);
            let geometrically_inside =
                in_main.x >= 0 && in_main.x < main_client.right && in_main.y >= 0 && in_main.y < main_client.bottom;
            let foreground_ours = GetForegroundWindow() == self.hwnd;
            if !same_thread && !(foreground_ours && geometrically_inside) {
                self.hide_track_tooltip_transition();
                return;
            }
            let mut in_listbox = point;
            let _ = ScreenToClient(self.listbox, &mut in_listbox);

            // Hit-test the row under the cursor via the listbox itself, so
            // scroll position is always authoritative. The return packs
            // "outside any item" into the high word and the item index into
            // the low word — the empty stretch below the last row must not
            // answer as the last row.
            let hit = send_message(
                self.listbox,
                LB_ITEMFROMPOINT,
                WPARAM(0),
                LPARAM(((in_listbox.y.max(0) << 16) | in_listbox.x.max(0) & 0xFFFF) as isize),
            )
            .0;
            let outside_any_item = (hit >> 16) != 0;
            let over_listbox_area = {
                let mut client = RECT::default();
                let _ = GetClientRect(self.listbox, &mut client);
                in_listbox.x >= 0 && in_listbox.x < client.right && in_listbox.y >= 0 && in_listbox.y < client.bottom
            };
            let row = if outside_any_item || !over_listbox_area {
                None
            } else {
                Some((hit & 0xFFFF) as usize)
            };

            // Which column? Reuse the shared geometry on the row's rect.
            let column = row.and_then(|row| {
                let mut rect = RECT::default();
                let ok = send_message(
                    self.listbox,
                    LB_GETITEMRECT,
                    WPARAM(row),
                    LPARAM(&mut rect as *mut _ as isize),
                );
                if ok.0 == 0 {
                    return None;
                }
                let scale = GetDpiForWindow(self.hwnd).max(96) as f32 / 96.0;
                let rects = history_column_rects(&rect, scale);
                history_cell_at_x(&rects, in_listbox.x)
            });

            match (row, column) {
                // A real cell (or header/gap): dwell toward a tooltip.
                (Some(row), _) => {
                    if self.tooltip_hover != Some((row, column.unwrap_or(usize::MAX))) {
                        self.tooltip_hover = Some((row, column.unwrap_or(usize::MAX)));
                        self.tooltip_hover_since = Some(Instant::now());
                        // A moved hover hides the current bubble immediately.
                        self.hide_track_tooltip();
                    } else if let Some(since) = self.tooltip_hover_since
                        && since.elapsed().as_millis() >= u128::from(self.history_tooltip_dwell_ms())
                        && !self.tooltip_shown
                    {
                        self.show_track_tooltip(row, column, point);
                    }
                }
                // Over our window but not the table: the Now Playing block.
                // Same dwell, whole-track details.
                _ if {
                    let scale = GetDpiForWindow(self.hwnd).max(96) as f32 / 96.0;
                    let pad = (PAD * scale) as i32;
                    let sidebar_w = (SIDEBAR_W * scale).round() as i32;
                    let art = (ART_SIZE * scale).round() as i32;
                    let art_y = (ART_Y * scale) as i32;
                    let (client_w, _) = client_size(self.hwnd);
                    let np_rect = RECT {
                        left: sidebar_w + pad,
                        top: art_y,
                        right: client_w - pad,
                        bottom: art_y + art,
                    };
                    let mut in_main = point;
                    let _ = ScreenToClient(self.hwnd, &mut in_main);
                    in_main.x >= np_rect.left
                        && in_main.x < np_rect.right
                        && in_main.y >= np_rect.top
                        && in_main.y < np_rect.bottom
                } =>
                {
                    if self.tooltip_hover != Some((usize::MAX, usize::MAX)) {
                        self.tooltip_hover = Some((usize::MAX, usize::MAX));
                        self.tooltip_hover_since = Some(Instant::now());
                        self.hide_track_tooltip();
                    } else if let Some(since) = self.tooltip_hover_since
                        && since.elapsed().as_millis() >= u128::from(self.history_tooltip_dwell_ms())
                        && !self.tooltip_shown
                        && let Some(current) = &self.current
                    {
                        let text = now_playing_detail(&current.track, current.state);
                        self.show_track_tooltip_text(text, point);
                    }
                }
                _ => {
                    self.hide_track_tooltip_transition();
                }
            }
        }
    }

    /// Shows the track tooltip with literal text at the given screen point.
    fn show_track_tooltip_text(&mut self, text: String, cursor_screen: POINT) {
        self.activate_track_tooltip(&text, cursor_screen);
    }

    /// Shows (or re-textures and repositions) the track-mode tooltip for the
    /// given row/column hit. `cursor_screen` is the live cursor position.
    fn show_track_tooltip(&mut self, row: usize, column: Option<usize>, cursor_screen: POINT) {
        let text = if row == 0 {
            history_header_line()
        } else {
            match self.history.entries.get(row - 1) {
                None => return,
                Some(entry) => match column {
                    // A real column always answers with its own label — an
                    // unreported field says so instead of falling back to
                    // the whole row.
                    Some(col) => history_cell_tooltip_line(entry, col),
                    None => entry_detail(entry),
                },
            }
        };
        self.activate_track_tooltip(&text, cursor_screen);
    }

    /// Activates (or re-textures and moves) the track-mode tooltip with the
    /// given literal text near the cursor, clamped into the nearest
    /// monitor's work area.
    fn activate_track_tooltip(&mut self, text: &str, cursor_screen: POINT) {
        unsafe {
            // Feed the text through the window-owned buffer and hand the
            // pointer to the tool directly: with a literal lpszText the
            // control shows exactly this string, no TTN_GETDISPINFO
            // round-trip that could answer for a different tool.
            let text_ptr = MainWindowState::tooltip_text_buffer(&mut self.tooltip_text, text);
            // Activate (first show) or re-texture (already showing) the track
            // for our tool. The TOOLINFO must match the registered one on
            // (hwnd, u_id) AND flags; a mismatch silently fails to display.
            let mut tool = ToolInfo {
                cb_size: TOOLINFO_CB_SIZE_V2,
                u_flags: TRACK_TOOL_FLAGS,
                hwnd: self.hwnd,
                u_id: NOW_PLAYING_TOOL_ID,
                rect: RECT::default(),
                hinst: HINSTANCE::default(),
                lpsz_text: text_ptr.0,
                l_param: 0,
                lp_reserved: std::ptr::null_mut(),
            };
            let _ = send_message(
                self.tooltip_ctrl,
                TTM_TRACKACTIVATE,
                WPARAM(1),
                LPARAM(&mut tool as *mut _ as isize),
            );
            self.tooltip_shown = true;

            // Ask the activated control for its real bubble size so edge
            // clamping accounts for wrapped/multi-line text. Low word is the
            // width, high word the height; zero means the control could not
            // report it and the tested estimator stands in.
            let measured = send_message(
                self.tooltip_ctrl,
                TTM_GETBUBBLESIZE,
                WPARAM(0),
                LPARAM(&mut tool as *mut _ as isize),
            );
            let packed_size = measured.0 as u32;
            let measured_w = (packed_size & 0xFFFF) as i32;
            let measured_h = ((packed_size >> 16) & 0xFFFF) as i32;
            let (width, height) = if measured_w > 0 && measured_h > 0 {
                (measured_w, measured_h)
            } else {
                let scale = GetDpiForWindow(self.hwnd).max(96) as f32 / 96.0;
                estimate_tooltip_size(text, scale)
            };

            // Position below-right of the cursor, clamped to the nearest
            // monitor's work area (TTF_ABSOLUTE coordinates are screen
            // coordinates; the control does no clamping of its own).
            let monitor = MonitorFromPoint(cursor_screen, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let origin = if GetMonitorInfoW(monitor, &mut info).as_bool() {
                clamp_tooltip_origin(cursor_screen, width, height, info.rcWork)
            } else {
                POINT {
                    x: cursor_screen.x + TOOLTIP_CURSOR_OFFSET_X,
                    y: cursor_screen.y + TOOLTIP_CURSOR_OFFSET_Y,
                }
            };
            let packed = pack_signed_point_lparam(origin.x, origin.y);
            let _ = send_message(self.tooltip_ctrl, TTM_TRACKPOSITION, WPARAM(0), LPARAM(packed));
        }
    }
    /// Sends the deactivation message that hides an active track tooltip.
    /// No-op when the control was never created.
    fn deactivate_track_tooltip_control(tooltip_ctrl: HWND, hwnd: HWND) {
        if tooltip_ctrl.0.is_null() {
            return;
        }
        unsafe {
            let mut tool = ToolInfo {
                cb_size: TOOLINFO_CB_SIZE_V2,
                u_flags: TRACK_TOOL_FLAGS,
                hwnd,
                u_id: NOW_PLAYING_TOOL_ID,
                rect: RECT::default(),
                hinst: HINSTANCE::default(),
                lpsz_text: std::ptr::null_mut(),
                l_param: 0,
                lp_reserved: std::ptr::null_mut(),
            };
            let _ = send_message(
                tooltip_ctrl,
                TTM_TRACKACTIVATE,
                WPARAM(0),
                LPARAM(&mut tool as *mut _ as isize),
            );
        }
    }

    /// Marks a shown tooltip hidden and runs `deactivate` exactly once;
    /// already-hidden state is a no-op. Returns whether deactivation ran.
    fn hide_shown_tooltip(&mut self, deactivate: impl FnOnce()) -> bool {
        if !self.tooltip_shown {
            return false;
        }
        self.tooltip_shown = false;
        deactivate();
        true
    }

    /// Hides the track tooltip if it is up.
    fn hide_track_tooltip(&mut self) -> bool {
        let (tooltip_ctrl, hwnd) = (self.tooltip_ctrl, self.hwnd);
        self.hide_shown_tooltip(|| Self::deactivate_track_tooltip_control(tooltip_ctrl, hwnd))
    }

    /// Clears the pointer hover state and hides any active track tooltip.
    /// The single transition for every window-hide and pane-leave path;
    /// calling it again while already hidden deactivates nothing.
    fn hide_track_tooltip_transition(&mut self) -> bool {
        let (tooltip_ctrl, hwnd) = (self.tooltip_ctrl, self.hwnd);
        self.hide_track_tooltip_transition_with(|| Self::deactivate_track_tooltip_control(tooltip_ctrl, hwnd))
    }

    /// Testable core of the hide transition: clears hover tracking and runs
    /// `deactivate` once only when the tooltip was shown.
    fn hide_track_tooltip_transition_with(&mut self, deactivate: impl FnOnce()) -> bool {
        self.tooltip_hover = None;
        self.tooltip_hover_since = None;
        self.hide_shown_tooltip(deactivate)
    }

    /// Where the listbox should rest after a history row has been inserted at
    /// the top (after the header). Follow the newest row when the reader was
    /// already at the top (top indices 0 and 1, where the insert is always
    /// visible), so the activity stream stays in view; otherwise shift the view
    /// down by one row so the row the reader was looking at stays under the
    /// cursor instead of being yanked to the newest row on every track change.
    /// `item_count` is the pre-insert row count; the result clamps to the
    /// post-insert last index so a reader parked at the very bottom does not
    /// scroll past the end.
    fn history_top_after_insert(old_top: usize, item_count: usize) -> usize {
        if old_top <= 1 {
            old_top
        } else {
            (old_top + 1).min(item_count)
        }
    }

    /// Fills `buffer` with the NUL-terminated UTF-16 tooltip text and returns a
    /// pointer to it for `NMTTDISPINFOW.lpszText`. The buffer must stay alive
    /// while the tooltip is shown; the caller keeps it on the window state, so
    /// the previous tooltip is already gone by the time the next request
    /// overwrites it.
    fn tooltip_text_buffer(buffer: &mut Vec<u16>, text: &str) -> PWSTR {
        *buffer = wide(text).into_vec();
        PWSTR(buffer.as_mut_ptr())
    }

    /// Records a source's playback state, capping the remembered set so a
    /// system that churns through many apps cannot grow it without bound.
    /// Forgetting the oldest source only falls back to the default state for
    /// its next track; it never drops user data.
    fn remember_source_state(&mut self, source: SourceIdentity, state: PlaybackState) {
        if !self.source_states.contains_key(&source) {
            self.source_order.push_back(source.clone());
        }
        self.source_states.insert(source, state);
        while self.source_order.len() > SOURCE_STATES_CAP {
            let Some(oldest) = self.source_order.pop_front() else {
                break;
            };
            self.source_states.remove(&oldest);
        }
    }

    /// Recomputes the Settings pane's effective colors from
    /// the live system preferences and rebuilds the settings brushes — the
    /// surface/border/hover cards and the dedicated focus-outline brush — so
    /// a `WM_SETTINGCHANGE` (e.g. toggling a high-contrast theme) repaints
    /// correctly without a restart. Called once at creation as well.
    fn rebuild_settings_appearance(&mut self) {
        let colors = settings_colors_for(&crate::winutil::system_preferences());
        self.settings_colors = colors;
        // Assigning over a field drops the previous brush exactly once (see
        // `OwnedBrush`), so a theme change cannot leak the old handles.
        let solid =
            |c: [u8; 4]| -> OwnedBrush { OwnedBrush::new(unsafe { CreateSolidBrush(colorref(c[0], c[1], c[2])) }) };
        self.settings_border_brush = solid(colors.border);
        self.settings_surface_brush = solid(colors.surface);
        self.settings_hover_brush = solid(colors.hover);
        self.settings_focus_brush = solid(colors.focus);
        // The small outline buttons follow the theme like every other
        // settings surface — a hardcoded dark fill left them as near-black
        // islands under a light high-contrast theme.
        self.settings_small_fill_brush = solid(colors.small_fill);
        // The history tooltip must follow the same theme change (for example
        // toggling high contrast) without a restart.
        self.apply_history_tooltip_theme();
    }

    /// Pushes the effective pill duration to the overlay: the
    /// configured value, or — while `respect_system_message_duration` is on —
    /// the larger of it and the system message-duration preference. Called on
    /// every duration change, at creation, and when the preference changes.
    fn push_effective_duration(&self) {
        let (duration_ms, respect) = {
            let cfg = self.cfg();
            (cfg.overlay.duration_ms, cfg.overlay.respect_system_message_duration)
        };
        let effective = crate::config::effective_display_duration(
            duration_ms,
            crate::winutil::system_preferences().message_duration_ms,
            respect,
        );
        set_duration(self.overlay_hwnd, effective);
    }

    /// Recreates the accent-derived brushes from the current effective
    /// colors: the accent brush + the four soft fills derive from
    /// `accent_color`, and the two highlight surfaces (sidebar active pane,
    /// history selection) derive from `accent_secondary`. Called once at
    /// window creation and whenever the playing song's palette changes;
    /// replacing a brush drops the old one, so every paint site picks up the
    /// new accent without per-paint brush allocation.
    fn rebuild_accent_brushes(&mut self) {
        // Under a high-contrast theme the accent family derives from the
        // system highlight (paired with COLOR_HIGHLIGHTTEXT labels), not the
        // art-derived accent — the configured pink would break the standard
        // HC control pairing and can fall below the palette's contrast floor.
        // Blends target the system surface so the soft fills stay in family.
        let colors = self.settings_colors;
        let hc = colors.high_contrast;
        let accent = if hc { colors.accent_fill } else { self.accent_color };
        let blend_surface = if hc { colors.surface } else { SETTINGS_SURFACE };
        let highlight_base = if hc { colors.accent_fill } else { self.accent_secondary };
        let highlight_surface = if hc { colors.surface } else { [0x0A, 0x0A, 0x0A, 0xFF] };
        // Assigning over a field drops the previous brush exactly once (see
        // `OwnedBrush`), so an accent change cannot leak the old set.
        self.accent_brush = OwnedBrush::new(unsafe { CreateSolidBrush(colorref(accent[0], accent[1], accent[2])) });
        let soft = |weight: f32| -> OwnedBrush {
            let c = mix(accent, blend_surface, weight);
            OwnedBrush::new(unsafe { CreateSolidBrush(colorref(c[0], c[1], c[2])) })
        };
        self.settings_accent_soft_brush = soft(SETTINGS_ACCENT_SOFT_WEIGHT);
        self.settings_adjust_hover_brush = soft(SETTINGS_ADJUST_HOVER_WEIGHT);
        self.settings_small_hover_brush = soft(0.35);
        let highlight = |weight: f32| -> OwnedBrush {
            let c = mix(highlight_base, highlight_surface, weight);
            OwnedBrush::new(unsafe { CreateSolidBrush(colorref(c[0], c[1], c[2])) })
        };
        self.sidebar_highlight_brush = highlight(0.15);
        self.history_selected_brush = highlight(0.20);
    }

    /// Colors the window title bar to match the effective accent — the system
    /// highlight under a high-contrast theme (`accent_fill`, the same color
    /// the settings brushes derive from), the art-derived accent otherwise —
    /// so the frame reads as one theme with the Settings pane. COLORREF is
    /// 0x00BBGGRR, hence the swapped red/blue channels. Called at creation,
    /// on accent changes, and after a `WM_SETTINGCHANGE` re-samples the
    /// high-contrast state.
    fn apply_title_bar_color(&self) {
        let accent = if self.settings_colors.high_contrast {
            self.settings_colors.accent_fill
        } else {
            self.accent_color
        };
        let color = COLORREF(((accent[2] as u32) << 16) | ((accent[1] as u32) << 8) | accent[0] as u32);
        let result = unsafe {
            DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_CAPTION_COLOR,
                &color as *const COLORREF as *const c_void,
                size_of::<u32>() as u32,
            )
        };
        if let Err(error) = result {
            debug!("DwmSetWindowAttribute(CAPTION_COLOR) failed: {error}");
        }
    }

    /// Re-derives the accent from the current song's artwork after an event
    /// batch. The palette is recomputed only when the decoded-art `Arc` or
    /// the effective worker palette changed (a metadata refresh re-reporting
    /// the same cover must not recompute, but an artless track can change
    /// palette while the art stays `None`); the brushes are rebuilt and the
    /// window repainted only when the accent actually changed.
    fn update_accent(&mut self) {
        let art = self.current.as_ref().and_then(|c| c.track.decoded_art.clone());
        let art_palette = self.current.as_ref().and_then(|c| c.track.palette);
        let art_unchanged = match (&self.accent_art_source, &art) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if art_unchanged && self.accent_palette_source == art_palette {
            return;
        }
        self.accent_art_source = art.clone();
        self.accent_palette_source = art_palette;
        let (primary, secondary) = accent_from_art(art.as_deref(), art_palette, self.cfg().appearance.accent_color);
        if primary != self.accent_color || secondary != self.accent_secondary {
            self.accent_color = primary;
            self.accent_secondary = secondary;
            self.rebuild_accent_brushes();
            self.apply_title_bar_color();
            debug!(
                "settings accent: primary=#{:02X}{:02X}{:02X} secondary=#{:02X}{:02X}{:02X}",
                primary[0], primary[1], primary[2], secondary[0], secondary[1], secondary[2]
            );
            self.invalidate();
        }
    }

    fn receive_events(&mut self) {
        // Clear the wake flag before draining; an event pushed while we drain
        // re-arms it (and possibly posts), so nothing stays stuck.
        self.wake.store(false, Ordering::Relaxed);
        let mut batch = Vec::new();
        if let Ok(mut queue) = self.queue.lock() {
            batch.extend(queue.drain(..));
        }
        // The queue carries Arc<MediaEvent> so the fan-out to both windows
        // never copies the event; recover the owned event here (zero-copy
        // when this window is the last holder, a clone otherwise).
        // Invalidation is deferred until after the batch: a burst of events
        // (session churn, a gapless album) redraws the current-activity area
        // once instead of once per event.
        let history_redraw_suspended = batch.len() > 1 && !self.listbox.0.is_null();
        if history_redraw_suspended {
            unsafe {
                let _ = send_message(self.listbox, WM_SETREDRAW, WPARAM(0), LPARAM(0));
            }
        }
        let mut dirty = false;
        for event in batch.into_iter().map(media_event_into_owned) {
            match event {
                MediaEvent::TrackChanged(track) => {
                    self.add_track(track);
                    dirty = true;
                }
                MediaEvent::PlaybackStateChanged(state, source_app) => {
                    // Remember the state per source so a later track from the
                    // same source starts with the right state. The event only
                    // applies to the activity it belongs to: a playback change
                    // from another app must not rewrite the currently
                    // displayed track's state or push a history row under it.
                    self.remember_source_state(source_app.clone(), state);
                    if let Some(current) = &mut self.current
                        && current.track.source_app == source_app
                    {
                        // Redundancy is decided against what the activity
                        // already displays — the same predicate the overlay
                        // applies when it suppresses the pill update — so a
                        // row is highlighted exactly when its state reached
                        // the pill. Every reported transition is recorded;
                        // redundant ones just record grey.
                        let redundant = redundant_state_row(current.state, state);
                        current.state = state;
                        self.add_state_change(state, redundant);
                        dirty = true;
                    }
                }
                MediaEvent::SessionRejected {
                    source_app,
                    title,
                    artist,
                    state,
                    accepted,
                } => self.add_session(source_app, title, artist, state, accepted),
                MediaEvent::WorkerFailed { reason } => self.add_worker_failure(&reason),
                MediaEvent::ArtworkBudgetExceeded => self.add_budget_warning(),
                // A live position refresh is not a notification: it does not add
                // a history row, only updates the in-memory progress state below.
                MediaEvent::ProgressChanged { .. } => {}
                // The settle-time terminal Stopped (if any) already recorded the
                // history row; the active-source list follows the session
                // snapshot, not events. Overlay-standby hygiene only.
                MediaEvent::SourceGone { .. } => {}
            }
        }
        if history_redraw_suspended {
            unsafe {
                let _ = send_message(self.listbox, WM_SETREDRAW, WPARAM(1), LPARAM(0));
                let _ = invalidate_rect(self.listbox, None, false);
            }
        }
        if dirty {
            self.invalidate();
            self.update_tray_tip();
        }
        // The accent follows the playing song's artwork; this runs even when
        // the batch only refreshed metadata (late cover arrival changes the
        // palette).
        self.update_accent();
        // One tooltip rebuild per batch: a session-churn burst otherwise
        // rebuilds the full tool set once per event.
        if self.tooltips_dirty {
            self.tooltips_dirty = false;
            self.sync_tooltips();
        }
        // Events that arrived while we were draining need a wake-up: re-arm
        // and post only if no wake message is already in flight. A failed
        // post drops the pending batch (and accounts for it) instead of
        // stranding events without a wake.
        crate::repost_if_pending(&self.queue, &self.wake, self.hwnd, "main window");
    }

    /// Pushes the current track into the tray tooltip. Called once per event
    /// batch after `current` has been updated; an unchanged tip (a metadata
    /// refresh that left title/artist/state alone) skips the shell call.
    fn update_tray_tip(&mut self) {
        let tip = tray_tip_for(self.current.as_ref());
        if tip == self.last_tray_tip {
            return;
        }
        let Ok(mut data) = tray_data(self.hwnd, &tip) else {
            return;
        };
        // NIM_MODIFY applies only the fields named by `uFlags`; the icon,
        // callback message, and id stay as registered.
        data.uFlags = NIF_TIP;
        if unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) }.as_bool() {
            self.last_tray_tip = tip;
        } else {
            // The icon can be temporarily gone (Explorer restarting). Keep
            // the old text so a later event retries the update.
            debug!("tray tip update failed (NIM_MODIFY)");
        }
    }

    /// Authoritative playback state for a new activity: the snapshot's own
    /// state (the worker suppresses the paired event when it emits a
    /// TrackChanged, so the state must arrive on the track), then the source's
    /// last remembered state, then Playing.
    fn resolve_track_state(track: &TrackInfo, source_states: &HashMap<SourceIdentity, PlaybackState>) -> PlaybackState {
        track
            .playback_state
            .or_else(|| source_states.get(&track.source_app).copied())
            .unwrap_or(PlaybackState::Playing)
    }

    /// Appends a history row and syncs the listbox + tooltips. The track is
    /// converted to its text-only form first (artwork, its decode, the app
    /// icon and the palette stripped) — the history renders text only, and
    /// `Arc`-pinned image buffers would be pure waste across hundreds of rows.
    /// The listbox top stays where the reader left it: rows above the new one
    /// only shift by one, so a scroll position mid-history is not yanked back
    /// to the newest row on every track change.
    fn push_history(&mut self, track: TrackInfo, state: PlaybackState, disposition: HistoryDisposition) -> u64 {
        let track = track.into_history_text();
        let at = local_now();
        let at_label = format_hms(at);
        let cells = history_cell_texts(&track, &at_label, state);
        let row = history_row(&track, at, state);
        let row = wide(&row);
        let before = self.history.len();
        let entry_id = self.history.push(HistoryEntry {
            id: 0,
            at,
            at_label,
            cells,
            track,
            state,
            disposition,
        });
        if !self.listbox.0.is_null() && self.history.len() <= before && before > 0 {
            // The cap dropped the oldest entry, which sits at the bottom of
            // the listbox (newest-first rendering, header at index 0).
            let count = unsafe { send_message(self.listbox, LB_GETCOUNT, WPARAM(0), LPARAM(0)) }.0 as usize;
            if count > 0 {
                log_lb_result(
                    unsafe { send_message(self.listbox, LB_DELETESTRING, WPARAM(count - 1), LPARAM(0)) },
                    "delete overflowed row",
                );
            }
        }
        if !self.listbox.0.is_null() {
            unsafe {
                let count = send_message(self.listbox, LB_GETCOUNT, WPARAM(0), LPARAM(0)).0 as usize;
                // Where the reader was before the insert: follow only when the
                // new row would be visible anyway (top rows), otherwise shift
                // the view down by one so the row under the cursor stays put.
                let old_top = send_message(self.listbox, LB_GETTOPINDEX, WPARAM(0), LPARAM(0)).0 as usize;
                let inserted = send_message(self.listbox, LB_INSERTSTRING, WPARAM(1), LPARAM(row.as_ptr() as isize));
                log_lb_result(inserted, "insert row");
                let new_top = Self::history_top_after_insert(old_top, count);
                let _ = send_message(self.listbox, LB_SETTOPINDEX, WPARAM(new_top), LPARAM(0));
            }
        }
        // Tooltip rebuilds are coalesced per event batch (receive_events) or
        // picked up by the TOOLTIP_POLL_MS hover timer.
        self.tooltips_dirty = true;
        entry_id
    }

    /// Records one playback transition of the current activity. Every
    /// reported transition lands in the history — spam included — but only
    /// the ones that changed what the pill displays are highlighted: a
    /// `redundant` row records grey, mirroring the overlay's suppression.
    fn add_state_change(&mut self, state: PlaybackState, redundant: bool) {
        let Some(current) = &self.current else {
            return;
        };
        // Bright means the state reached the pill: a redundant re-report is
        // exactly what the overlay suppresses, and with notifications off
        // nothing reaches the pill at all.
        let disposition = if redundant {
            HistoryDisposition::Redundant
        } else if self.cfg().behavior.notifications_enabled {
            HistoryDisposition::Shown
        } else {
            HistoryDisposition::NotificationsPaused
        };
        // Convert to the history's text-only form before the clone so the
        // image buffers (Arc-pinned covers, app icon, palette) are never copied
        // just to be discarded.
        let track = current.track.clone().into_history_text();
        self.push_history(track, state, disposition);
    }

    /// Records a session that was seen but not tracked (filtered by
    /// `media_sources` or on the churn cool-down). The row renders muted;
    /// it never becomes the "Now Playing" activity.
    fn add_session(
        &mut self,
        source_app: SourceIdentity,
        title: String,
        artist: String,
        state: PlaybackState,
        _accepted: bool,
    ) {
        let track = TrackInfo {
            title,
            artist,
            source_app,
            ..TrackInfo::default()
        };
        self.push_history(track, state, HistoryDisposition::Rejected);
    }

    /// Adds a prominent history row when the SMTC worker gave up permanently:
    /// the user must see that notifications stopped and need a restart to
    /// resume, instead of the app silently going quiet. The tray note makes
    /// the failure visible even while this window is hidden (start in tray).
    fn add_worker_failure(&mut self, reason: &str) {
        let track = TrackInfo {
            title: "Track pills stopped".into(),
            artist: reason.to_string(),
            source_app: "WinGlance".into(),
            ..TrackInfo::default()
        };
        self.push_history(track, PlaybackState::Stopped, HistoryDisposition::InternalFailure);
        show_tray_note(self.hwnd, "Track pills stopped", reason, NIIF_ERROR);
    }

    /// Surfaces the one-shot in-flight artwork budget warning as a tray note
    /// (emitted at most once per app run by the worker). The budget tripping
    /// means the UI was not keeping up and some cover payloads were skipped;
    /// it is transient — covers return as soon as the UI drains — so there is
    /// no history row, only the note. Informational, not an error.
    fn add_budget_warning(&mut self) {
        show_tray_note(
            self.hwnd,
            "Album covers skipped",
            "The app could not keep up with media updates, so some album covers \
             were skipped. Covers return once it catches up.",
            NIIF_INFO,
        );
    }

    /// Updates the current activity (and its history row) for a track
    /// change. Called only from `receive_events`, which invalidates the
    /// window once after the whole batch — this method does not repaint.
    fn add_track(&mut self, track: TrackInfo) {
        let art_fingerprint = track.artwork.as_deref().map(fingerprint);
        let meta_line = track.meta_line(false);
        // Metadata refresh for the same song (album/artwork arriving late):
        // update the current activity and the last history row in place
        // instead of appending a duplicate entry. Identity is the shared
        // `same_media` rule the overlay uses: a genuinely different cover for
        // the same title+artist (video vs audio version) is *new* media, so
        // it gets a fresh history row instead of silently overwriting the
        // previous song's row.
        let is_update = self.current.as_ref().is_some_and(|c| c.track.same_media(&track));

        if is_update {
            if let Some(current) = &mut self.current {
                // Free the icon blit if the source app changed (icon is per-source).
                if current.track.source_app != track.source_app {
                    free_art_blit(&mut current.icon_blit);
                }
                current.track = track.clone();
                current.meta_line = meta_line.clone();
                // The refresh's snapshot state is authoritative for what the
                // pill displays (the worker suppresses the paired state event
                // when a TrackChanged emits): without this, the Activity pane
                // and the rewritten history row could disagree about the
                // playback state.
                if let Some(s) = track.playback_state {
                    current.state = s;
                }
                // Artwork is decoded lazily on first paint; a metadata refresh
                // re-reporting the same cover must not re-decode, so only bump
                // the fingerprint and drop the cached bitmap when bytes changed.
                if current.art_fingerprint != art_fingerprint {
                    free_art_blit(&mut current.art_blit);
                    current.art_fingerprint = art_fingerprint;
                    current.art_decode_failed = false;
                }
            }
            // Rejected-session rows can be pushed on top of the current
            // track's row, so find the entry by its recorded id instead of
            // assuming it is the newest — and instead of a title/artist/
            // source match, which cannot tell two same-named rows (an audio
            // track and its video) apart and would refresh the older one.
            let entry_index = self
                .history
                .entries
                .iter()
                .position(|e| Some(e.id) == self.current_entry_id);
            if let Some(index) = entry_index {
                let entry = &mut self.history.entries[index];
                entry.track = track.clone().into_history_text();
                let row_state = track
                    .playback_state
                    .unwrap_or_else(|| self.current.as_ref().map(|c| c.state).unwrap_or(PlaybackState::Playing));
                // Keep the stored entry truthful for tooltips/detail; the
                // listbox repaint alone would show the new state while
                // `entry_detail`/`history_cell_tooltip_line` read the old one.
                entry.state = row_state;
                // The cell strings are precomputed at push time; a refresh
                // replaces the track, so they must be rebuilt with it or the
                // row would paint the old text.
                entry.cells = history_cell_texts(&entry.track, &entry.at_label, row_state);
                // Keep the row's original timestamp: only the metadata
                // refreshed, and the tooltip formats from the same `at`.
                let row = history_row(&track, entry.at, row_state);
                let row = wide(&row);
                if !self.listbox.0.is_null() {
                    unsafe {
                        // The header occupies row 0; data rows mirror the
                        // entries order (newest first).
                        let lb_row = index + 1;
                        log_lb_result(
                            send_message(self.listbox, LB_DELETESTRING, WPARAM(lb_row), LPARAM(0)),
                            "delete replaced row",
                        );
                        log_lb_result(
                            send_message(
                                self.listbox,
                                LB_INSERTSTRING,
                                WPARAM(lb_row),
                                LPARAM(row.as_ptr() as isize),
                            ),
                            "reinsert replaced row",
                        );
                    }
                }
            }
            self.tooltips_dirty = true;
            return;
        }

        // The new activity starts with the snapshot's own playback state (the
        // worker suppresses the paired playback event when it emits a
        // TrackChanged, so the state must arrive on the track itself to avoid
        // inheriting another app's Playing/Paused/Stopped), then the source's
        // last remembered state, then Playing.
        let state = Self::resolve_track_state(&track, &self.source_states);
        // History row is text-only: drop the image buffers (consume a clone).
        // Bright means the state reached the pill; with notifications off
        // nothing does.
        let disposition = if self.cfg().behavior.notifications_enabled {
            HistoryDisposition::Shown
        } else {
            HistoryDisposition::NotificationsPaused
        };
        let history_track = track.clone().into_history_text();
        self.current_entry_id = Some(self.push_history(history_track, state, disposition));
        self.current = Some(CurrentActivity {
            track,
            state,
            meta_line,
            // The blit is built lazily on first paint; the window starts
            // hidden (start_in_tray), so a track that never gets looked at
            // pays no GDI cost.
            art_blit: None,
            art_fingerprint,
            art_decode_failed: false,
            icon_blit: None,
        });
    }

    fn paint(&mut self) {
        let mut paint = PAINTSTRUCT::default();
        let hdc = unsafe { BeginPaint(self.hwnd, &mut paint) };
        if hdc.0.is_null() {
            return;
        }
        let scale = unsafe { GetDpiForWindow(self.hwnd).max(96) } as f32 / 96.0;
        let (client_w, client_h) = client_size(self.hwnd);
        let sidebar_w = (SIDEBAR_W * scale).round() as i32;
        let content_left = sidebar_w;
        let whole = RECT {
            left: 0,
            top: 0,
            right: client_w,
            bottom: client_h,
        };
        let pad = (PAD * scale) as i32;

        // Fill background
        unsafe {
            let _ = FillRect(hdc, &whole, self.black_brush.get());
        }

        // Draw sidebar
        let sidebar_rect = RECT {
            left: 0,
            top: 0,
            right: sidebar_w,
            bottom: client_h,
        };
        unsafe {
            let _ = FillRect(hdc, &sidebar_rect, self.sidebar_bg_brush.get());
        }

        // Sidebar items
        let item_h = (32.0 * scale) as i32;
        let items = [("Now Playing", Pane::Activity), ("Settings", Pane::Settings)];
        let accent = self.accent_color;
        for (i, (label, pane)) in items.iter().enumerate() {
            let y = (40.0 * scale) as i32 + (i as i32) * (item_h + (4.0 * scale) as i32);
            let item_rect = RECT {
                left: 4,
                top: y,
                right: sidebar_w - 4,
                bottom: y + item_h,
            };
            if *pane == self.active_pane {
                unsafe {
                    let _ = FillRect(hdc, &item_rect, self.sidebar_highlight_brush.get());
                }
            }
            let mut text_rect = item_rect;
            draw_string(
                &self.fonts,
                hdc,
                label,
                &mut text_rect,
                (10.0 * scale) as i32,
                if *pane == self.active_pane {
                    accent
                } else {
                    [0x88, 0x88, 0x88, 0xFF]
                },
                *pane == self.active_pane,
                true,
            );
        }

        // Draw content based on active pane. The settings pane skips rows that
        // do not intersect the invalid region, so hover repaints only touch the
        // rows that changed instead of the whole maximized window.
        match self.active_pane {
            Pane::Activity => self.paint_activity(hdc, content_left, client_w, client_h, scale, pad),
            Pane::Settings => self.paint_settings(hdc, content_left, client_w, client_h, scale, pad, &paint.rcPaint),
        }

        unsafe {
            let _ = EndPaint(self.hwnd, &paint);
        }
    }

    fn paint_activity(&mut self, hdc: HDC, content_left: i32, client_w: i32, _client_h: i32, scale: f32, pad: i32) {
        let mut header_rect = RECT {
            left: content_left + pad,
            top: pad,
            right: client_w - pad,
            bottom: pad + (HEADER_H * scale) as i32,
        };
        draw_string(
            &self.fonts,
            hdc,
            "NOW PLAYING",
            &mut header_rect,
            (11.0 * scale) as i32,
            self.accent_color,
            true,
            false,
        );

        let art = (ART_SIZE * scale).round() as i32;
        let art_x = content_left + pad;
        let art_y = (ART_Y * scale) as i32;
        let text_left = art_x + art + (12.0 * scale) as i32;
        let text_right = client_w - pad;

        let accent_color = self.accent_color;
        // Keep the user's serialized color untouched, but never render the
        // large Now Playing title below WCAG AA contrast against this pane's
        // actual black surface. `ensure_contrast` is shared with the overlay,
        // so both UI surfaces use the same 4.5:1 floor.
        let text_color = crate::overlay::ensure_contrast(
            self.cfg().appearance.text_color,
            [0, 0, 0, 0xFF],
            crate::overlay::TEXT_CONTRAST_AA,
        );

        // The SMTC worker already decoded the artwork once at event time (see
        // smtc.rs `with_decoded_art`); the UI thread only ever copies the
        // cached pixels, never decodes an image. The decode side is fixed
        // (`ARTWORK_DECODE`), so derive it from the buffer length.
        if let Some(current) = &mut self.current
            && current.art_blit.is_none()
            && !current.art_decode_failed
            && current.art_fingerprint.is_some()
        {
            match current.track.decoded_art.as_deref() {
                Some(pm) => {
                    let base = ((pm.len() / 4) as f64).sqrt() as i32;
                    current.art_blit = build_art_blit(pm, base);
                    if current.art_blit.is_none() {
                        log_art_blit_failure();
                    }
                }
                // No decoded pixels (the worker's decode failed): cache the
                // miss so paint does not retry until the artwork bytes change.
                None => {
                    current.art_decode_failed = true;
                }
            }
        }
        // Build the app-icon blit lazily from the worker's decoded pixels.
        // The icon is 24×24 premultiplied BGRA (Arc-shared); the blit adds
        // ~2.4 KB (pixel data + GDI handles).
        if let Some(current) = &mut self.current
            && current.icon_blit.is_none()
            && let Some(icon) = current.track.app_icon.as_deref()
        {
            let base = ((icon.len() / 4) as f64).sqrt() as i32;
            current.icon_blit = build_art_blit(icon, base);
        }

        if let Some(current) = &self.current {
            // Artwork is cached after first paint; paint just blends it.
            if let Some(blit) = &current.art_blit {
                let src = art_square_source(blit.base, current.track.decoded_art_size);
                draw_art_blit(hdc, blit, art, art_x, art_y, src);
            } else {
                let art_rect = RECT {
                    left: art_x,
                    top: art_y,
                    right: art_x + art,
                    bottom: art_y + art,
                };
                unsafe {
                    let _ = FillRect(hdc, &art_rect, self.accent_brush.get());
                }
            }
            let state_label = match current.state {
                PlaybackState::Playing => "Playing",
                PlaybackState::Paused => "Paused",
                PlaybackState::Stopped => "Stopped",
                PlaybackState::NowPlaying => "Playing",
            };
            let state_color = if current.state == PlaybackState::Playing {
                accent_color
            } else {
                [0xBB, 0xBB, 0xBB, 0xFF]
            };
            let mut state_rect = RECT {
                left: text_left,
                top: art_y,
                right: text_right,
                bottom: art_y + (18.0 * scale) as i32,
            };
            draw_string(
                &self.fonts,
                hdc,
                state_label,
                &mut state_rect,
                (11.0 * scale) as i32,
                state_color,
                true,
                false,
            );

            let mut title_rect = RECT {
                left: text_left,
                top: art_y + (22.0 * scale) as i32,
                right: text_right,
                bottom: art_y + (48.0 * scale) as i32,
            };
            draw_string(
                &self.fonts,
                hdc,
                &current.track.title,
                &mut title_rect,
                (19.0 * scale) as i32,
                text_color,
                true,
                false,
            );

            let subtitle = if current.track.artist.trim().is_empty() {
                "Unknown Artist"
            } else {
                &current.track.artist
            };
            let mut artist_rect = RECT {
                left: text_left,
                top: art_y + (48.0 * scale) as i32,
                right: text_right,
                bottom: art_y + (72.0 * scale) as i32,
            };
            draw_string(
                &self.fonts,
                hdc,
                subtitle,
                &mut artist_rect,
                (14.0 * scale) as i32,
                [0xCC, 0xCC, 0xCC, 0xFF],
                false,
                false,
            );

            if !current.track.album.trim().is_empty() {
                let mut album_rect = RECT {
                    left: text_left,
                    top: art_y + (70.0 * scale) as i32,
                    right: text_right,
                    bottom: art_y + (86.0 * scale) as i32,
                };
                draw_string(
                    &self.fonts,
                    hdc,
                    &current.track.album,
                    &mut album_rect,
                    (12.0 * scale) as i32,
                    [0x99, 0x99, 0x99, 0xFF],
                    false,
                    false,
                );
            }
            let extra = &current.meta_line;
            if !extra.is_empty() {
                let mut extra_rect = RECT {
                    left: text_left,
                    top: art_y + (86.0 * scale) as i32,
                    right: text_right,
                    bottom: art_y + (100.0 * scale) as i32,
                };
                draw_string(
                    &self.fonts,
                    hdc,
                    extra,
                    &mut extra_rect,
                    (11.0 * scale) as i32,
                    [0x88, 0x88, 0x88, 0xFF],
                    false,
                    false,
                );
            }
            if !current.track.source_app.trim().is_empty() {
                let app_y = art_y + (100.0 * scale) as i32;
                let icon_size = (16.0 * scale).round() as i32;
                let icon_gap = (4.0 * scale).round() as i32;
                // Render the app icon before the source name, matching the
                // pill's app-row convention (icon left, name right).
                let app_text_left = if let Some(icon_blit) = &current.icon_blit {
                    let whole = (0, 0, icon_blit.base, icon_blit.base);
                    draw_art_blit(hdc, icon_blit, icon_size, text_left, app_y, whole);
                    text_left + icon_size + icon_gap
                } else {
                    text_left
                };
                let mut app_rect = RECT {
                    left: app_text_left,
                    top: app_y,
                    right: text_right,
                    bottom: art_y + (114.0 * scale) as i32,
                };
                draw_string(
                    &self.fonts,
                    hdc,
                    &current.track.source_app,
                    &mut app_rect,
                    (10.0 * scale) as i32,
                    [0x77, 0x77, 0x77, 0xFF],
                    false,
                    false,
                );
            }
        } else {
            let mut empty_rect = RECT {
                left: text_left,
                top: art_y + (16.0 * scale) as i32,
                right: text_right,
                bottom: art_y + art,
            };
            draw_string(
                &self.fonts,
                hdc,
                "No media playing",
                &mut empty_rect,
                (15.0 * scale) as i32,
                [0x99, 0x99, 0x99, 0xFF],
                false,
                false,
            );
        }

        let sep_y = art_y + art + (SEP_GAP * scale) as i32;
        let separator = RECT {
            left: content_left,
            top: sep_y,
            right: client_w,
            bottom: sep_y + 1,
        };
        unsafe {
            let _ = FillRect(hdc, &separator, self.gray_brush.get());
        }

        let mut history_rect = RECT {
            left: content_left + pad,
            top: sep_y + (HIST_GAP * scale) as i32,
            right: client_w - pad,
            bottom: sep_y + ((HIST_GAP + HIST_H) * scale) as i32,
        };
        draw_string(
            &self.fonts,
            hdc,
            "SESSION HISTORY",
            &mut history_rect,
            (11.0 * scale) as i32,
            [0x99, 0x99, 0x99, 0xFF],
            true,
            false,
        );

        let mut pos_rect = activity_position_rect(content_left, client_w, scale, pad);
        let pos_label = format!("Position: {}", position_label(&self.cfg()));
        let pos_color = if self.position_hover {
            [0x99, 0x99, 0x99, 0xFF]
        } else {
            [0x66, 0x66, 0x66, 0xFF]
        };
        draw_string(
            &self.fonts,
            hdc,
            &pos_label,
            &mut pos_rect,
            (10.0 * scale) as i32,
            pos_color,
            false,
            false,
        );
    }

    /// Builds the settings pane items (section headers + interactive rows).
    /// Both painting and hit-testing use this single source of layout truth.
    /// Lays out the Settings pane items. `scroll_y` shifts every rect up by that
    /// many client pixels; `content_extent` reports the natural document bottom
    /// (ignoring `scroll_y`) so the scroll range can be derived without a second
    /// layout. Paint, hit-test, hover, focus and the UIA provider all read the
    /// same offset rects, so scrolling stays consistent across every path.
    fn settings_items(&self, content_left: i32, client_w: i32, pad: i32, scale: f32, scroll_y: i32) -> SettingsLayout {
        // Memoized: the layout is a pure function of (client geometry, scroll
        // offset, banner status), so the ~20-item Vec (and its per-call
        // allocation) is rebuilt only when one of those changes — paint,
        // hover hit-test, focus walk, scroll sync and UIA queries all share
        // one layout. The key covers every input, so the cache cannot go
        // stale.
        let key = SettingsLayoutKey {
            content_left,
            client_w,
            pad,
            scale: scale.to_bits(),
            scroll_y,
            status: self.config_status,
        };
        if let Some((cached_key, cached)) = &*self.settings_layout_cache.borrow()
            && *cached_key == key
        {
            return cached.clone();
        }
        let layout = Self::build_settings_layout(content_left, client_w, pad, scale, scroll_y, key.status);
        *self.settings_layout_cache.borrow_mut() = Some((key, layout.clone()));
        layout
    }

    /// Pure layout builder for the Settings pane (see `settings_items` for the
    /// memoized wrapper). `status` controls whether the persistence banner is
    /// inserted — the only non-geometric input the layout depends on.
    fn build_settings_layout(
        content_left: i32,
        client_w: i32,
        pad: i32,
        scale: f32,
        scroll_y: i32,
        status: Option<ConfigStatus>,
    ) -> SettingsLayout {
        let row_h = (34.0 * scale) as i32;
        let gap = (8.0 * scale) as i32;
        let header_h = (18.0 * scale) as i32;
        let left = content_left + pad;
        let right = client_w - pad;
        let mut y = pad + (36.0 * scale) as i32;
        let mut natural = Vec::new();

        natural.push(SettingsItem::Header {
            text: "Behavior",
            rect: RECT {
                left,
                top: y,
                right,
                bottom: y + header_h,
            },
        });
        y += (22.0 * scale) as i32;
        for id in [
            SettingId::Notifications,
            SettingId::Duration,
            SettingId::RespectSystemDuration,
            SettingId::StartOnLogin,
            SettingId::CloseToTray,
            SettingId::AllowedApps,
            SettingId::MetrolistCoverFallback,
        ] {
            natural.push(SettingsItem::Row {
                id,
                rect: RECT {
                    left,
                    top: y,
                    right,
                    bottom: y + row_h,
                },
            });
            y += row_h + gap;
        }
        y += (14.0 * scale) as i32;
        natural.push(SettingsItem::Header {
            text: "Overlay",
            rect: RECT {
                left,
                top: y,
                right,
                bottom: y + header_h,
            },
        });
        y += (22.0 * scale) as i32;
        natural.push(SettingsItem::Row {
            id: SettingId::Layout,
            rect: RECT {
                left,
                top: y,
                right,
                bottom: y + row_h,
            },
        });
        y += row_h + gap;
        natural.push(SettingsItem::Row {
            id: SettingId::Position,
            rect: RECT {
                left,
                top: y,
                right,
                // Taller row: value/Reset line + anchor segments line.
                bottom: y + (70.0 * scale) as i32,
            },
        });
        y += (70.0 * scale) as i32 + gap;
        natural.push(SettingsItem::Row {
            id: SettingId::SeparateCompact,
            rect: RECT {
                left,
                top: y,
                right,
                bottom: y + row_h,
            },
        });
        y += row_h + gap;
        natural.push(SettingsItem::Row {
            id: SettingId::CompactPosition,
            rect: RECT {
                left,
                top: y,
                right,
                // Same two-line layout as Position (value/Reset + anchors).
                bottom: y + (70.0 * scale) as i32,
            },
        });
        y += (70.0 * scale) as i32 + gap;
        natural.push(SettingsItem::Row {
            id: SettingId::DismissOnHover,
            rect: RECT {
                left,
                top: y,
                right,
                bottom: y + row_h,
            },
        });
        y += row_h + gap;
        natural.push(SettingsItem::Row {
            id: SettingId::ExpandCompactOnHover,
            rect: RECT {
                left,
                top: y,
                right,
                bottom: y + row_h,
            },
        });
        y += row_h + gap;
        natural.push(SettingsItem::Row {
            id: SettingId::AutoCompactApps,
            rect: RECT {
                left,
                top: y,
                right,
                bottom: y + row_h,
            },
        });
        y += row_h + gap;
        natural.push(SettingsItem::Row {
            id: SettingId::HideForAutoCompactSources,
            rect: RECT {
                left,
                top: y,
                right,
                bottom: y + row_h,
            },
        });
        y += row_h + gap;
        natural.push(SettingsItem::Row {
            id: SettingId::GlassEffect,
            rect: RECT {
                left,
                top: y,
                right,
                bottom: y + row_h,
            },
        });
        y += row_h + gap;
        natural.push(SettingsItem::Row {
            id: SettingId::GlassBlur,
            rect: RECT {
                left,
                top: y,
                right,
                bottom: y + row_h,
            },
        });
        y += row_h + gap;
        natural.push(SettingsItem::Row {
            id: SettingId::GlassOpacity,
            rect: RECT {
                left,
                top: y,
                right,
                bottom: y + row_h,
            },
        });
        y += row_h + gap;
        natural.push(SettingsItem::Row {
            id: SettingId::GlassGuide,
            rect: RECT {
                left,
                top: y,
                right,
                bottom: y + row_h,
            },
        });
        y += row_h + gap;
        natural.push(SettingsItem::Row {
            id: SettingId::FadePersistentPill,
            rect: RECT {
                left,
                top: y,
                right,
                bottom: y + row_h,
            },
        });
        y += row_h + gap;
        natural.push(SettingsItem::Row {
            id: SettingId::ExcludeFromCapture,
            rect: RECT {
                left,
                top: y,
                right,
                bottom: y + row_h,
            },
        });
        y += row_h + gap;
        natural.push(SettingsItem::Row {
            id: SettingId::ClickThrough,
            rect: RECT {
                left,
                top: y,
                right,
                bottom: y + row_h,
            },
        });
        y += row_h + gap;
        natural.push(SettingsItem::Row {
            id: SettingId::PinnedSource,
            rect: RECT {
                left,
                top: y,
                right,
                bottom: y + row_h,
            },
        });
        y += row_h + gap;
        natural.push(SettingsItem::Row {
            id: SettingId::Monitor,
            rect: RECT {
                left,
                top: y,
                right,
                bottom: y + row_h,
            },
        });
        y += row_h + gap;
        natural.push(SettingsItem::Row {
            id: SettingId::ShowSample,
            rect: RECT {
                left,
                top: y,
                right,
                bottom: y + row_h,
            },
        });
        y += row_h + gap;
        y += (14.0 * scale) as i32;
        natural.push(SettingsItem::Header {
            text: "Diagnostics",
            rect: RECT {
                left,
                top: y,
                right,
                bottom: y + header_h,
            },
        });
        y += (22.0 * scale) as i32;
        natural.push(SettingsItem::Row {
            id: SettingId::CopyLogs,
            rect: RECT {
                left,
                top: y,
                right,
                bottom: y + row_h,
            },
        });
        y += row_h + gap;
        if let Some(status) = status {
            natural.push(SettingsItem::Banner {
                text: banner_text(status),
                rect: RECT {
                    left,
                    top: y,
                    right,
                    bottom: y + row_h,
                },
            });
            y += row_h + gap;
            y += (8.0 * scale) as i32;
        }
        natural.push(SettingsItem::Row {
            id: SettingId::OpenConfig,
            rect: RECT {
                left,
                top: y,
                right,
                bottom: y + row_h,
            },
        });
        // The document bottom is the lowest item bottom (not the running `y`,
        // which is not advanced past a final row) plus a pad of breathing room
        // so the final control is not flush against the edge.
        let content_extent = natural
            .iter()
            .map(|item| match item {
                SettingsItem::Header { rect, .. }
                | SettingsItem::Row { rect, .. }
                | SettingsItem::Banner { rect, .. } => rect.bottom,
            })
            .max()
            .unwrap_or(0)
            + pad;
        let dy = -scroll_y;
        let items = natural
            .into_iter()
            .map(|item| match item {
                SettingsItem::Header { text, rect } => SettingsItem::Header {
                    text,
                    rect: offset_rect(rect, dy),
                },
                SettingsItem::Row { id, rect } => SettingsItem::Row {
                    id,
                    rect: offset_rect(rect, dy),
                },
                SettingsItem::Banner { text, rect } => SettingsItem::Banner {
                    text,
                    rect: offset_rect(rect, dy),
                },
            })
            .collect();
        SettingsLayout { items, content_extent }
    }

    /// Natural document height of the Settings pane, independent of the live
    /// scroll offset. Used to size the scroll range and clamp the thumb.
    fn settings_content_extent(&self, content_left: i32, client_w: i32, pad: i32, scale: f32) -> i32 {
        self.settings_items(content_left, client_w, pad, scale, 0)
            .content_extent
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_settings(
        &self,
        hdc: HDC,
        content_left: i32,
        client_w: i32,
        _client_h: i32,
        scale: f32,
        pad: i32,
        invalid: &RECT,
    ) {
        // Read the config once per paint instead of ~10 lock acquisitions,
        // and snapshot the pointer-hover/keyboard-focus/flag state so the row
        // loop stays pure.
        let cfg = self.cfg();
        // The effective Settings color set: AA-lifted state text normally,
        // system colors under a high-contrast theme.
        let colors = self.settings_colors;
        // Emphasized text uses the art-derived accent for the normal theme,
        // and the system-derived accent (COLOR_HIGHLIGHT lifted to the AA
        // floor) under a high-contrast theme — the configured pink would
        // otherwise fall below the contrast floor the palette enforces.
        let accent = if colors.high_contrast {
            colors.accent
        } else {
            self.accent_color
        };
        let notifications_enabled = cfg.behavior.notifications_enabled;
        let metrolist_cover_fallback = cfg.behavior.metrolist_cover_fallback;
        let pointer_hover = self.settings_pointer_hover;
        let keyboard_focus = self.settings_keyboard_focus;
        let duration_ms = cfg.overlay.duration_ms;
        // The value the pill actually applies: while
        // `respect_system_message_duration` is on, the effective duration is
        // the larger of the configured value and the system message-duration
        // preference. Surfaced in the row below when it differs, so the UI
        // never shows a value the pill does not honor.
        let duration_effective_ms = crate::config::effective_display_duration(
            duration_ms,
            crate::winutil::system_preferences().message_duration_ms,
            cfg.overlay.respect_system_message_duration,
        );
        let start_on_login = cfg.behavior.start_on_login;
        let close_to_tray = cfg.behavior.close_to_tray;
        let media_sources = cfg.behavior.media_sources.join(", ");
        let custom_position = cfg.overlay.position_x.is_some();
        let position_label = position_label(&cfg);
        let layout_mode = cfg.overlay.layout;
        let compact_separate = cfg.overlay.compact_position_separate;
        let dismiss_on_hover = cfg.overlay.dismiss_on_hover;
        let expand_compact_on_hover = cfg.overlay.expand_compact_on_hover;
        let compact_position_label = compact_position_label(&cfg);
        let compact_custom = cfg.overlay.compact_effective().x.is_some();
        let auto_compact_sources = cfg.behavior.auto_compact_sources.join(", ");
        let hide_for_auto_compact = cfg.behavior.hide_for_auto_compact_sources;
        let fade_persistent_pill = cfg.overlay.fade_persistent_pill;
        let click_through = cfg.overlay.click_through;
        let glass_effect = cfg.overlay.glass_effect;
        let glass_blur_amount = cfg.overlay.glass_blur_amount;
        let glass_opacity_percent = cfg.overlay.glass_opacity_percent;
        let display_count = enumerate_displays_cached().len();

        let mut hdr = RECT {
            left: content_left + pad,
            top: pad,
            right: client_w - pad,
            bottom: pad + (24.0 * scale) as i32,
        };
        if rects_intersect(invalid, &hdr) {
            draw_string(
                &self.fonts,
                hdc,
                "SETTINGS",
                &mut hdr,
                (13.0 * scale) as i32,
                accent,
                true,
                false,
            );
        }

        let items = self
            .settings_items(content_left, client_w, pad, scale, self.settings_scroll_y)
            .items;
        let brushes = SettingsBrushes {
            border: self.settings_border_brush.get(),
            surface: self.settings_surface_brush.get(),
            hover: self.settings_hover_brush.get(),
            accent: self.accent_brush.get(),
            accent_soft: self.settings_accent_soft_brush.get(),
            adjust_hover: self.settings_adjust_hover_brush.get(),
            small_fill: self.settings_small_fill_brush.get(),
            small_hover: self.settings_small_hover_brush.get(),
        };
        let mut row_index = 0usize;
        for item in &items {
            match item {
                SettingsItem::Header { text, rect } => {
                    if rects_intersect(invalid, rect) {
                        let mut hr = *rect;
                        draw_string(
                            &self.fonts,
                            hdc,
                            text,
                            &mut hr,
                            (9.0 * scale) as i32,
                            colors.faint,
                            true,
                            false,
                        );
                    }
                }
                SettingsItem::Row { id, rect } => {
                    // Row ordinals count rows only (headers are skipped), and
                    // must stay in sync with settings_hover_at even when the
                    // row is skipped for repainting.
                    let current_row = row_index;
                    row_index += 1;
                    if !rects_intersect(invalid, rect) {
                        continue;
                    }
                    let hovered_row = pointer_hover.is_some_and(|(r, _)| r == current_row);
                    let split = row_split(rect, scale);
                    let label_rect = split.label;
                    let control_rect = split.control;

                    // Card: border + surface fill (+ hover tint)
                    unsafe {
                        let _ = FillRect(hdc, rect, self.settings_border_brush.get());
                    }
                    let inner = RECT {
                        left: rect.left + 1,
                        top: rect.top + 1,
                        right: rect.right - 1,
                        bottom: rect.bottom - 1,
                    };
                    unsafe {
                        let bg = if hovered_row {
                            self.settings_hover_brush.get()
                        } else {
                            self.settings_surface_brush.get()
                        };
                        let _ = FillRect(hdc, &inner, bg);
                    }

                    let (label, value_text, value_color) = match id {
                        SettingId::Notifications => (
                            "Track pills",
                            if notifications_enabled {
                                "ON".to_string()
                            } else {
                                "OFF".to_string()
                            },
                            if notifications_enabled { accent } else { colors.faint },
                        ),
                        SettingId::StartOnLogin => (
                            "Start on login",
                            if start_on_login {
                                "ON".to_string()
                            } else {
                                "OFF".to_string()
                            },
                            if start_on_login { accent } else { colors.faint },
                        ),
                        SettingId::CloseToTray => (
                            "Close to tray",
                            if close_to_tray {
                                "ON".to_string()
                            } else {
                                "OFF".to_string()
                            },
                            if close_to_tray { accent } else { colors.faint },
                        ),
                        SettingId::MetrolistCoverFallback => (
                            "Metrolist cover fallback",
                            if metrolist_cover_fallback {
                                "ON".to_string()
                            } else {
                                "OFF".to_string()
                            },
                            if metrolist_cover_fallback { accent } else { colors.faint },
                        ),
                        SettingId::Duration => {
                            let value = if duration_effective_ms > duration_ms {
                                format!(
                                    "{} (system {})",
                                    format_duration_label(duration_ms),
                                    format_duration_label(duration_effective_ms)
                                )
                            } else {
                                format_duration_label(duration_ms)
                            };
                            ("Duration", value, colors.muted)
                        }
                        SettingId::RespectSystemDuration => (
                            "Respect system message duration",
                            if cfg.overlay.respect_system_message_duration {
                                "ON".to_string()
                            } else {
                                "OFF".to_string()
                            },
                            if cfg.overlay.respect_system_message_duration {
                                accent
                            } else {
                                colors.faint
                            },
                        ),
                        SettingId::Layout => ("Layout", String::new(), colors.muted),
                        SettingId::Position => ("Expanded Position", position_label.clone(), colors.muted),
                        SettingId::SeparateCompact => (
                            // Displayed polarity is inverted from the persisted
                            // `compact_position_separate` field so the label
                            // reads naturally: ON means the Compact pill
                            // follows the Expanded position (field `false`),
                            // OFF means independent (field `true`). Do NOT
                            // rename the TOML key to match the label — it is a
                            // documented persisted setting.
                            "Compact Position follows Expanded Position",
                            if compact_separate {
                                "OFF".to_string()
                            } else {
                                "ON".to_string()
                            },
                            if compact_separate { colors.faint } else { accent },
                        ),
                        SettingId::CompactPosition => {
                            ("Compact position", compact_position_label.clone(), colors.muted)
                        }
                        SettingId::DismissOnHover => (
                            "Dismiss on hover",
                            if dismiss_on_hover {
                                "ON".to_string()
                            } else {
                                "OFF".to_string()
                            },
                            if dismiss_on_hover { accent } else { colors.faint },
                        ),
                        SettingId::ExpandCompactOnHover => (
                            "Expand compact on hover",
                            if expand_compact_on_hover {
                                "ON".to_string()
                            } else {
                                "OFF".to_string()
                            },
                            if expand_compact_on_hover { accent } else { colors.faint },
                        ),
                        SettingId::AutoCompactApps => (
                            "Auto-compact apps",
                            // Fullscreen apps always compact under Auto (see
                            // `decide_layout`), so the coverage leads the
                            // value regardless of the selected apps.
                            if auto_compact_sources.is_empty() {
                                "Full screen apps".to_string()
                            } else {
                                format!("Full screen apps, {auto_compact_sources}")
                            },
                            colors.muted,
                        ),
                        SettingId::HideForAutoCompactSources => (
                            "Hide Persistent Compact Pill for Auto-compact Apps",
                            if hide_for_auto_compact {
                                "ON".to_string()
                            } else {
                                "OFF".to_string()
                            },
                            if hide_for_auto_compact { accent } else { colors.faint },
                        ),
                        SettingId::ExcludeFromCapture => (
                            "Exclude from screen capture",
                            if cfg.overlay.exclude_from_capture {
                                "ON".to_string()
                            } else {
                                "OFF".to_string()
                            },
                            if cfg.overlay.exclude_from_capture {
                                accent
                            } else {
                                colors.faint
                            },
                        ),
                        SettingId::ClickThrough => (
                            "Click-through",
                            if click_through {
                                "ON".to_string()
                            } else {
                                "OFF".to_string()
                            },
                            if click_through { accent } else { colors.faint },
                        ),
                        SettingId::GlassEffect
                        | SettingId::GlassBlur
                        | SettingId::GlassOpacity
                        | SettingId::GlassGuide
                        | SettingId::FadePersistentPill => visual_setting_row(
                            *id,
                            VisualSettingRowValues {
                                fade_persistent_pill,
                                glass_effect,
                                glass_blur_amount,
                                glass_opacity_percent,
                                accent,
                                faint: colors.faint,
                                muted: colors.muted,
                            },
                        ),
                        SettingId::PinnedSource => (
                            "Pinned source",
                            match &cfg.behavior.pinned_source {
                                Some(pin) => pin.clone(),
                                None => "None".to_string(),
                            },
                            colors.muted,
                        ),
                        SettingId::Monitor => ("Monitor", monitor_label(&cfg, display_count), colors.muted),
                        SettingId::AllowedApps => (
                            "Allowed apps",
                            if media_sources.is_empty() {
                                "All".to_string()
                            } else {
                                media_sources.clone()
                            },
                            colors.muted,
                        ),
                        SettingId::ShowSample => ("Preview track pill", String::new(), colors.muted),
                        SettingId::CopyLogs => ("Logs", String::new(), colors.muted),
                        SettingId::OpenConfig => ("Config", String::new(), colors.muted),
                    };
                    let mut lbl_rect = label_rect;
                    draw_string(
                        &self.fonts,
                        hdc,
                        label,
                        &mut lbl_rect,
                        (11.0 * scale) as i32,
                        colors.muted,
                        false,
                        false,
                    );

                    match id {
                        SettingId::Notifications
                        | SettingId::RespectSystemDuration
                        | SettingId::StartOnLogin
                        | SettingId::CloseToTray
                        | SettingId::AllowedApps
                        | SettingId::MetrolistCoverFallback
                        | SettingId::SeparateCompact
                        | SettingId::DismissOnHover
                        | SettingId::ExpandCompactOnHover
                        | SettingId::HideForAutoCompactSources
                        | SettingId::FadePersistentPill
                        | SettingId::ExcludeFromCapture
                        | SettingId::ClickThrough
                        | SettingId::GlassEffect
                        | SettingId::GlassBlur
                        | SettingId::GlassOpacity
                        | SettingId::GlassGuide
                        | SettingId::PinnedSource
                        | SettingId::AutoCompactApps
                        | SettingId::Monitor => {
                            let mut val_rect = control_rect;
                            draw_string(
                                &self.fonts,
                                hdc,
                                &value_text,
                                &mut val_rect,
                                (11.0 * scale) as i32,
                                value_color,
                                true,
                                false,
                            );
                        }
                        SettingId::Duration => {
                            // Four preset tiles plus a Custom tile that opens
                            // the input dialog; a value outside the presets
                            // (dialog or hand-edited) activates Custom.
                            let segments = segment_rects(&control_rect, 5, (4.0 * scale) as i32);
                            let values = [2000u64, 3000, 5000, 10000];
                            let exact = values.contains(&duration_ms);
                            for (i, seg) in segments.iter().enumerate() {
                                let is_custom = i == 4;
                                let active = if is_custom { !exact } else { duration_ms == values[i] };
                                let seg_hovered = pointer_hover == Some((current_row, SettingSub::Seg(i)));
                                unsafe {
                                    let _ = FillRect(hdc, seg, if active { brushes.accent } else { brushes.border });
                                }
                                let s_inner = RECT {
                                    left: seg.left + 1,
                                    top: seg.top + 1,
                                    right: seg.right - 1,
                                    bottom: seg.bottom - 1,
                                };
                                let fill = if active {
                                    brushes.accent_soft
                                } else if seg_hovered {
                                    brushes.hover
                                } else {
                                    brushes.surface
                                };
                                unsafe {
                                    let _ = FillRect(hdc, &s_inner, fill);
                                }
                                let mut t = s_inner;
                                // On an active segment the label sits on the
                                // accent fill: under high contrast it must be
                                // the system highlight-text pairing.
                                let tc = if active && colors.high_contrast {
                                    colors.accent_fill_text
                                } else if active {
                                    colors.text
                                } else {
                                    colors.muted
                                };
                                // The Custom tile shows the actual value while
                                // active, like the tray menu's "Custom (Xs)".
                                let label = if is_custom {
                                    if exact {
                                        "Custom".to_string()
                                    } else {
                                        format_duration_label(duration_ms)
                                    }
                                } else {
                                    format!("{}s", values[i] / 1000)
                                };
                                draw_string(
                                    &self.fonts,
                                    hdc,
                                    &label,
                                    &mut t,
                                    (10.0 * scale) as i32,
                                    tc,
                                    active,
                                    true,
                                );
                            }
                        }
                        SettingId::Layout => {
                            // Four segments mirroring the LayoutMode variants;
                            // the same accent/hover treatment as Duration.
                            let segments = segment_rects(&control_rect, 4, (4.0 * scale) as i32);
                            let values = [
                                LayoutMode::Expanded,
                                LayoutMode::Compact,
                                LayoutMode::Auto,
                                LayoutMode::PersistentCompact,
                            ];
                            let labels = ["Expanded", "Compact", "Auto", "Persistent Compact"];
                            for (i, seg) in segments.iter().enumerate() {
                                let active = layout_mode == values[i];
                                let seg_hovered = pointer_hover == Some((current_row, SettingSub::Seg(i)));
                                unsafe {
                                    let _ = FillRect(hdc, seg, if active { brushes.accent } else { brushes.border });
                                }
                                let s_inner = RECT {
                                    left: seg.left + 1,
                                    top: seg.top + 1,
                                    right: seg.right - 1,
                                    bottom: seg.bottom - 1,
                                };
                                let fill = if active {
                                    brushes.accent_soft
                                } else if seg_hovered {
                                    brushes.hover
                                } else {
                                    brushes.surface
                                };
                                unsafe {
                                    let _ = FillRect(hdc, &s_inner, fill);
                                }
                                let mut t = s_inner;
                                // On an active segment the label sits on the
                                // accent fill: under high contrast it must be
                                // the system highlight-text pairing.
                                let tc = if active && colors.high_contrast {
                                    colors.accent_fill_text
                                } else if active {
                                    colors.text
                                } else {
                                    colors.muted
                                };
                                draw_string(
                                    &self.fonts,
                                    hdc,
                                    labels[i],
                                    &mut t,
                                    (10.0 * scale) as i32,
                                    tc,
                                    active,
                                    true,
                                );
                            }
                        }
                        SettingId::Position => {
                            let parts = position_parts(rect, scale);
                            let active_anchor = if custom_position {
                                None
                            } else {
                                Some(match (cfg.overlay.vertical, cfg.overlay.horizontal) {
                                    (VerticalPosition::Top, HorizontalPosition::Left) => 0,
                                    (VerticalPosition::Top, HorizontalPosition::Center) => 1,
                                    (VerticalPosition::Top, HorizontalPosition::Right) => 2,
                                    (VerticalPosition::Bottom, HorizontalPosition::Left) => 3,
                                    (VerticalPosition::Bottom, HorizontalPosition::Center) => 4,
                                    (VerticalPosition::Bottom, HorizontalPosition::Right) => 5,
                                })
                            };

                            // Value + Reset button row
                            let mut v = parts.value_row;
                            draw_string(
                                &self.fonts,
                                hdc,
                                &value_text,
                                &mut v,
                                (10.0 * scale) as i32,
                                colors.faint,
                                false,
                                false,
                            );
                            let reset_hovered = pointer_hover == Some((current_row, SettingSub::Reset));
                            draw_small_button(
                                &self.fonts,
                                hdc,
                                &parts.reset,
                                "Reset",
                                accent,
                                reset_hovered,
                                scale,
                                brushes,
                            );

                            // Anchor segments + Adjust button row
                            for (i, seg) in parts.anchors.iter().enumerate() {
                                let active = active_anchor == Some(i);
                                let seg_hovered = pointer_hover == Some((current_row, SettingSub::Anchor(i)));
                                draw_segment_button(
                                    &self.fonts,
                                    hdc,
                                    seg,
                                    ANCHOR_LABELS[i],
                                    active,
                                    seg_hovered,
                                    scale,
                                    brushes,
                                    colors,
                                );
                            }
                            let adjust_hovered = pointer_hover == Some((current_row, SettingSub::Adjust));
                            unsafe {
                                let _ = FillRect(
                                    hdc,
                                    &parts.adjust,
                                    if adjust_hovered {
                                        brushes.adjust_hover
                                    } else {
                                        brushes.accent_soft
                                    },
                                );
                            }
                            // Clamp the accent label against the Adjust button's
                            // soft fill so a light accent stays readable on hover
                            // (no-op for accents that already pass AA). The fill
                            // color mirrors `brushes.adjust_hover` / `accent_soft`
                            // so the guard targets the exact backdrop being drawn.
                            let fill_weight = if adjust_hovered {
                                SETTINGS_ADJUST_HOVER_WEIGHT
                            } else {
                                SETTINGS_ACCENT_SOFT_WEIGHT
                            };
                            // Under high contrast the Adjust label uses the
                            // guaranteed highlight-text pairing (the fill is
                            // the system highlight); otherwise clamp the
                            // accent against the soft fill as before.
                            let label_color = if colors.high_contrast {
                                colors.accent_fill_text
                            } else {
                                crate::overlay::ensure_contrast(
                                    accent,
                                    mix(accent, SETTINGS_SURFACE, fill_weight),
                                    crate::overlay::TEXT_CONTRAST_AA,
                                )
                            };
                            let mut bt = parts.adjust;
                            draw_string(
                                &self.fonts,
                                hdc,
                                "Adjust…",
                                &mut bt,
                                (10.0 * scale) as i32,
                                label_color,
                                true,
                                true,
                            );
                        }
                        SettingId::CompactPosition => {
                            // The compact row mirrors the Position row, but on
                            // the Compact position fields and through
                            // `compact_effective`: the row always shows where
                            // the compact pill currently sits — the Expanded
                            // position while "follows Expanded" is ON — and it
                            // is always editable. Edits land in the raw
                            // `compact_*` fields and take visible effect once
                            // the follow toggle is OFF (independent) and the
                            // pill is actually compact; while following, the
                            // stored values are simply waiting (the
                            // copy-on-first-enable in `set_compact_separate`
                            // skips them, since they are no longer default).
                            let parts = position_parts(rect, scale);
                            let effective = cfg.overlay.compact_effective();
                            let active_anchor = if compact_custom {
                                None
                            } else {
                                Some(match (effective.vertical, effective.horizontal) {
                                    (VerticalPosition::Top, HorizontalPosition::Left) => 0,
                                    (VerticalPosition::Top, HorizontalPosition::Center) => 1,
                                    (VerticalPosition::Top, HorizontalPosition::Right) => 2,
                                    (VerticalPosition::Bottom, HorizontalPosition::Left) => 3,
                                    (VerticalPosition::Bottom, HorizontalPosition::Center) => 4,
                                    (VerticalPosition::Bottom, HorizontalPosition::Right) => 5,
                                })
                            };

                            let mut v = parts.value_row;
                            draw_string(
                                &self.fonts,
                                hdc,
                                &value_text,
                                &mut v,
                                (10.0 * scale) as i32,
                                colors.faint,
                                false,
                                false,
                            );
                            let reset_hovered = pointer_hover == Some((current_row, SettingSub::Reset));
                            draw_small_button(
                                &self.fonts,
                                hdc,
                                &parts.reset,
                                "Reset",
                                accent,
                                reset_hovered,
                                scale,
                                brushes,
                            );
                            for (i, seg) in parts.anchors.iter().enumerate() {
                                let active = active_anchor == Some(i);
                                let seg_hovered = pointer_hover == Some((current_row, SettingSub::Anchor(i)));
                                draw_segment_button(
                                    &self.fonts,
                                    hdc,
                                    seg,
                                    ANCHOR_LABELS[i],
                                    active,
                                    seg_hovered,
                                    scale,
                                    brushes,
                                    colors,
                                );
                            }
                            let adjust_hovered = pointer_hover == Some((current_row, SettingSub::Adjust));
                            unsafe {
                                let _ = FillRect(
                                    hdc,
                                    &parts.adjust,
                                    if adjust_hovered {
                                        brushes.adjust_hover
                                    } else {
                                        brushes.accent_soft
                                    },
                                );
                            }
                            // Clamp the accent label against the Adjust button's
                            // soft fill so a light accent stays readable on hover
                            // (no-op for accents that already pass AA). The fill
                            // color mirrors `brushes.adjust_hover` / `accent_soft`
                            // so the guard targets the exact backdrop being drawn.
                            let fill_weight = if adjust_hovered {
                                SETTINGS_ADJUST_HOVER_WEIGHT
                            } else {
                                SETTINGS_ACCENT_SOFT_WEIGHT
                            };
                            // Under high contrast the Adjust label uses the
                            // guaranteed highlight-text pairing (the fill is
                            // the system highlight); otherwise clamp the
                            // accent against the soft fill as before.
                            let label_color = if colors.high_contrast {
                                colors.accent_fill_text
                            } else {
                                crate::overlay::ensure_contrast(
                                    accent,
                                    mix(accent, SETTINGS_SURFACE, fill_weight),
                                    crate::overlay::TEXT_CONTRAST_AA,
                                )
                            };
                            let mut bt = parts.adjust;
                            draw_string(
                                &self.fonts,
                                hdc,
                                "Adjust…",
                                &mut bt,
                                (10.0 * scale) as i32,
                                label_color,
                                true,
                                true,
                            );
                        }
                        SettingId::ShowSample => {
                            let btn_rect = RECT {
                                left: control_rect.left,
                                top: control_rect.top,
                                right: control_rect.right,
                                bottom: control_rect.bottom,
                            };
                            let hovered = pointer_hover == Some((current_row, SettingSub::None));
                            draw_small_button(
                                &self.fonts,
                                hdc,
                                &btn_rect,
                                "Preview track pill",
                                accent,
                                hovered,
                                scale,
                                brushes,
                            );
                        }
                        SettingId::CopyLogs => {
                            // Diagnostics row hosts two side-by-side buttons:
                            // the left half opens the log in the default editor,
                            // the right half copies it to the clipboard. Each
                            // button highlights only when the cursor is over
                            // its own half.
                            let gap = (4.0 * scale) as i32;
                            let (open_rect, copy_rect) = halve(&control_rect, gap);
                            let hovered_open = pointer_hover == Some((current_row, SettingSub::Open));
                            let hovered_copy = pointer_hover == Some((current_row, SettingSub::Copy));
                            let copied = self.logs_copied_at.is_some_and(|t| t.elapsed() < LOGS_COPIED_FEEDBACK);
                            let opened = self
                                .logs_opened_at
                                .is_some_and(|t| t.elapsed() < Duration::from_secs(2));
                            draw_small_button(
                                &self.fonts,
                                hdc,
                                &open_rect,
                                if opened { "Opened" } else { "Open logs" },
                                accent,
                                hovered_open,
                                scale,
                                brushes,
                            );
                            let label = logs_copy_button_label(self.logs_copy_request.is_some(), copied);
                            draw_small_button(
                                &self.fonts,
                                hdc,
                                &copy_rect,
                                label,
                                accent,
                                hovered_copy,
                                scale,
                                brushes,
                            );
                        }
                        SettingId::OpenConfig => {
                            // Config row hosts two side-by-side buttons: the
                            // left half opens config.toml in the default editor
                            // (see open_config); the right half relaunches the
                            // app so the edited config.toml is reloaded (see
                            // reload_config). Each button highlights only when
                            // the cursor is over its own half.
                            let gap = (4.0 * scale) as i32;
                            let (open_rect, reload_rect) = halve(&control_rect, gap);
                            let hovered_open = pointer_hover == Some((current_row, SettingSub::OpenConfig));
                            let hovered_reload = pointer_hover == Some((current_row, SettingSub::ReloadConfig));
                            let opened = self
                                .config_opened_at
                                .is_some_and(|t| t.elapsed() < Duration::from_secs(2));
                            draw_small_button(
                                &self.fonts,
                                hdc,
                                &open_rect,
                                if opened { "Opened" } else { "Open config" },
                                accent,
                                hovered_open,
                                scale,
                                brushes,
                            );
                            draw_small_button(
                                &self.fonts,
                                hdc,
                                &reload_rect,
                                "Restart app",
                                accent,
                                hovered_reload,
                                scale,
                                brushes,
                            );
                        }
                    }
                    // The dedicated keyboard-focus outline: the exact
                    // interaction rectangle of the focused sub-control (the
                    // same rect the UIA bounds and the click point derive
                    // from) gets a border whose color is checked against the
                    // painted surface at 3:1, instead of relying on the
                    // low-delta hover fill. The width follows the user's
                    // focus-border metric, clamped to a sane 1-3 px so a huge
                    // metric cannot swallow a 34 px row.
                    if let Some((_, sub)) = keyboard_focus.filter(|(r, _)| *r == current_row) {
                        let focus_rect = setting_sub_rect(*id, sub, rect, scale).unwrap_or(*rect);
                        let width = crate::winutil::system_preferences().focus_border_px.clamp(1, 3) as i32;
                        for inset in 0..width {
                            let outline = RECT {
                                left: focus_rect.left + inset,
                                top: focus_rect.top + inset,
                                right: focus_rect.right - inset,
                                bottom: focus_rect.bottom - inset,
                            };
                            unsafe {
                                let _ = FrameRect(hdc, &outline, self.settings_focus_brush.get());
                            }
                        }
                    }
                }
                SettingsItem::Banner { text, rect } => {
                    if rects_intersect(invalid, rect) {
                        // Card like the rows (surface inner on a border fill),
                        // with the warning text in amber. Never interactive:
                        // `settings_hover_at` and `focus_targets` ignore
                        // Banner items entirely.
                        unsafe {
                            let _ = FillRect(hdc, rect, brushes.border);
                        }
                        let inner = RECT {
                            left: rect.left + 1,
                            top: rect.top + 1,
                            right: rect.right - 1,
                            bottom: rect.bottom - 1,
                        };
                        unsafe {
                            let _ = FillRect(hdc, &inner, brushes.surface);
                        }
                        let mut tr = RECT {
                            left: rect.left + (12.0 * scale) as i32,
                            top: rect.top,
                            right: rect.right - (12.0 * scale) as i32,
                            bottom: rect.bottom,
                        };
                        draw_string(
                            &self.fonts,
                            hdc,
                            text,
                            &mut tr,
                            (12.0 * scale) as i32,
                            colors.warn,
                            true,
                            false,
                        );
                    }
                }
            }
        }
    }

    /// Computes which settings control is under a client-space point, for hover
    /// highlighting. Returns (row index, segment index) where segment is None for
    /// whole-row controls and Some(i) for the i-th duration segment.
    fn settings_hover_at(
        &self,
        x: i32,
        y: i32,
        content_left: i32,
        client_w: i32,
        pad: i32,
        scale: f32,
    ) -> Option<(usize, SettingSub)> {
        let items = self
            .settings_items(content_left, client_w, pad, scale, self.settings_scroll_y)
            .items;
        let mut row_index = 0usize;
        for item in &items {
            if let SettingsItem::Row { id, rect } = item
                && y >= rect.top
                && y < rect.bottom
            {
                let control_rect = row_split(rect, scale).control;
                if *id == SettingId::Duration {
                    let segments = segment_rects(&control_rect, 5, (4.0 * scale) as i32);
                    let seg = segments.iter().position(|s| x >= s.left && x < s.right);
                    // A click or hover in the gap right of the last segment is
                    // not the first segment; the row stays highlighted.
                    return Some((row_index, seg.map_or(SettingSub::None, SettingSub::Seg)));
                }
                if *id == SettingId::Layout {
                    let segments = segment_rects(&control_rect, 4, (4.0 * scale) as i32);
                    let seg = segments.iter().position(|s| x >= s.left && x < s.right);
                    return Some((row_index, seg.map_or(SettingSub::None, SettingSub::Seg)));
                }
                if *id == SettingId::CopyLogs {
                    // Per-button hover for the two side-by-side buttons: the
                    // left half is "Open logs", the right half "Copy logs".
                    let gap = (4.0 * scale) as i32;
                    let (open_rect, copy_rect) = halve(&control_rect, gap);
                    if x >= open_rect.left && x < open_rect.right {
                        return Some((row_index, SettingSub::Open));
                    }
                    if x >= copy_rect.left && x < copy_rect.right {
                        return Some((row_index, SettingSub::Copy));
                    }
                    return Some((row_index, SettingSub::None));
                }
                if *id == SettingId::OpenConfig {
                    // Per-button hover for the two side-by-side buttons: the
                    // left half is "Open config", the right half "Restart app".
                    let gap = (4.0 * scale) as i32;
                    let (open_rect, reload_rect) = halve(&control_rect, gap);
                    if x >= open_rect.left && x < open_rect.right {
                        return Some((row_index, SettingSub::OpenConfig));
                    }
                    if x >= reload_rect.left && x < reload_rect.right {
                        return Some((row_index, SettingSub::ReloadConfig));
                    }
                    return Some((row_index, SettingSub::None));
                }
                if *id == SettingId::Position || *id == SettingId::CompactPosition {
                    let parts = position_parts(rect, scale);
                    if let Some(i) = parts
                        .anchors
                        .iter()
                        .position(|a| x >= a.left && x < a.right && y >= a.top && y < a.bottom)
                    {
                        return Some((row_index, SettingSub::Anchor(i)));
                    }
                    // The compact row's action buttons are always painted and
                    // clickable (its edits are stored even while "follows
                    // Expanded" is ON), so the hits below always register.
                    if x >= parts.reset.left && x < parts.reset.right && y >= parts.reset.top && y < parts.reset.bottom
                    {
                        return Some((row_index, SettingSub::Reset));
                    }
                    if x >= parts.adjust.left
                        && x < parts.adjust.right
                        && y >= parts.adjust.top
                        && y < parts.adjust.bottom
                    {
                        return Some((row_index, SettingSub::Adjust));
                    }
                    return Some((row_index, SettingSub::None));
                }
                return Some((row_index, SettingSub::None));
            }
            // Row index must count rows only, matching paint_settings; headers
            // are skipped here.
            if matches!(item, SettingsItem::Row { .. }) {
                row_index += 1;
            }
        }
        None
    }

    /// Enumerates every keyboard-focusable control in the Settings pane, in the
    /// same top-to-bottom, left-to-right order `settings_hover_at` would visit
    /// them, each carrying the EXACT interaction rectangle (and its center, the
    /// client coordinate a click on the control carries). The keyboard handler
    /// reuses the mouse click path by posting `WM_LBUTTONDOWN` at `(cx, cy)`, so
    /// this enumeration must stay in lockstep with the hover geometry in
    /// `settings_hover_at` — both now derive from the single `setting_sub_rect`.
    fn settings_focus_targets(&self, content_left: i32, client_w: i32, pad: i32, scale: f32) -> Vec<SettingsFocus> {
        let items = self
            .settings_items(content_left, client_w, pad, scale, self.settings_scroll_y)
            .items;
        let mut out = Vec::new();
        let mut row_index = 0usize;
        for item in &items {
            if let SettingsItem::Row { id, rect } = item {
                let subs: Vec<SettingSub> = match *id {
                    SettingId::Duration | SettingId::Layout => {
                        (0..setting_segment_count(*id)).map(SettingSub::Seg).collect()
                    }
                    SettingId::CopyLogs => vec![SettingSub::Open, SettingSub::Copy],
                    SettingId::OpenConfig => vec![SettingSub::OpenConfig, SettingSub::ReloadConfig],
                    SettingId::Position | SettingId::CompactPosition => {
                        let mut subs: Vec<SettingSub> = (0..6).map(SettingSub::Anchor).collect();
                        subs.push(SettingSub::Reset);
                        subs.push(SettingSub::Adjust);
                        subs
                    }
                    _ => vec![SettingSub::None],
                };
                for sub in subs {
                    if let Some(control) = setting_sub_rect(*id, sub, rect, scale) {
                        out.push(SettingsFocus {
                            row_index,
                            sub,
                            rect: control,
                            cx: (control.left + control.right) / 2,
                            cy: (control.top + control.bottom) / 2,
                        });
                    }
                }
            }
            // Row index counts rows only, matching `settings_hover_at` and
            // `paint_settings`; headers are skipped here.
            if matches!(item, SettingsItem::Row { .. }) {
                row_index += 1;
            }
        }
        out
    }

    /// Moves keyboard focus to one Settings control and keeps it on screen.
    /// `target_cy` must be in client coordinates (already offset by the
    /// current scroll), matching `settings_focus_targets`; recentering uses
    /// the same delta math as manual keyboard navigation so focus never jumps
    /// to a stale document position. Pointer hover is a separate state and is
    /// left untouched.
    #[allow(clippy::too_many_arguments)]
    fn apply_settings_focus(
        &mut self,
        hwnd: HWND,
        client_w: i32,
        client_h: i32,
        scale: f32,
        row_index: usize,
        sub: SettingSub,
        target_cy: i32,
    ) {
        let new_focus = Some((row_index, sub));
        if new_focus != self.settings_keyboard_focus {
            let old = self.settings_keyboard_focus;
            self.settings_keyboard_focus = new_focus;
            self.invalidate_hover_rows(client_w, old, new_focus);
        }
        let row_h = (34.0 * scale) as i32;
        let new_scroll = settings_focus_scroll_y(self.settings_scroll_y, target_cy, client_h, row_h);
        if new_scroll != self.settings_scroll_y {
            self.set_settings_scroll(new_scroll, client_w, client_h);
        }
        raise_settings_focus_event(hwnd, new_focus);
    }

    /// Moves the keyboard focus cursor onto `targets[idx]` and repaints the rows
    /// that changed. The focus cursor is independent of pointer hover and is
    /// painted as the dedicated focus outline.
    fn focus_settings_target(&mut self, targets: &[SettingsFocus], idx: usize, client_w: i32) {
        let Some(t) = targets.get(idx).copied() else {
            return;
        };
        let (_, client_h) = client_size(self.hwnd);
        let scale = unsafe { GetDpiForWindow(self.hwnd).max(96) } as f32 / 96.0;
        self.apply_settings_focus(self.hwnd, client_w, client_h, scale, t.row_index, t.sub, t.cy);
    }

    /// Clamps the live Settings scroll offset to the reachable range, repaints
    /// when it moves, and keeps the native vertical scrollbar synced. The main
    /// window is created without WS_VSCROLL: the scrollbar is shown dynamically
    /// (only while Settings is active and the content overflows), so the
    /// Activity pane never shows it. Call after any scroll change (wheel,
    /// keyboard, thumb, focus auto-scroll, pane switch, resize).
    fn sync_settings_scroll(&mut self, client_w: i32, client_h: i32) {
        let scale = unsafe { GetDpiForWindow(self.hwnd).max(96) } as f32 / 96.0;
        let pad = (PAD * scale) as i32;
        let sidebar_w = (SIDEBAR_W * scale).round() as i32;
        let extent = self.settings_content_extent(sidebar_w, client_w, pad, scale);
        let new_y = clamp_settings_scroll(self.settings_scroll_y, extent, client_h);
        if new_y != self.settings_scroll_y {
            self.settings_scroll_y = new_y;
            self.invalidate();
        }
        if self.active_pane == Pane::Settings && !self.hwnd.0.is_null() {
            let scrollable = extent > client_h;
            unsafe {
                let si = SCROLLINFO {
                    cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
                    fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
                    nMin: 0,
                    nMax: extent,
                    nPage: client_h as u32,
                    nPos: self.settings_scroll_y,
                    ..Default::default()
                };
                let _ = SetScrollInfo(self.hwnd, SB_VERT, &si, true);
                let _ = ShowScrollBar(self.hwnd, SB_VERT, scrollable);
            }
        }
    }

    /// Sets the live Settings scroll offset, re-clamps it, and repaints the
    /// pane whenever the offset actually moves. Wheel, thumb-drag and keyboard
    /// scrolls arrive while the client is valid, and the row layout is rebuilt
    /// at the new offset, so a moved document must repaint as a whole; a
    /// partial hover repaint alone would land new rows on top of the old frame.
    fn set_settings_scroll(&mut self, target: i32, client_w: i32, client_h: i32) {
        let before = self.settings_scroll_y;
        self.settings_scroll_y = target;
        self.sync_settings_scroll(client_w, client_h);
        if self.settings_scroll_y != before {
            self.invalidate();
        }
    }

    /// Applies a scroll delta (client pixels) then syncs the range.
    fn scroll_settings_by(&mut self, delta: i32, client_w: i32, client_h: i32) {
        self.set_settings_scroll(self.settings_scroll_y.saturating_add(delta), client_w, client_h);
    }

    fn layout(&self) {
        if self.listbox.0.is_null() {
            return;
        }
        let scale = unsafe { GetDpiForWindow(self.hwnd).max(96) } as f32 / 96.0;
        let (client_w, client_h) = client_size(self.hwnd);
        let pad = (PAD * scale) as i32;
        let top = ((ART_Y + ART_SIZE + SEP_GAP + HIST_GAP + HIST_H + LIST_GAP) * scale).round() as i32;
        let bottom_gap = (BOTTOM_GAP * scale).round() as i32;
        unsafe {
            let _ = set_window_pos(
                self.listbox,
                HWND::default(),
                pad,
                top,
                (client_w - 2 * pad).max(0),
                (client_h - top - bottom_gap).max(0),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    fn on_close(&mut self) {
        unsafe {
            if self.cfg().behavior.close_to_tray {
                debug!("window close requested; hiding to the tray");
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                // The tooltip timer is killed below, so the periodic sync no
                // longer gets a chance to notice the hidden window. Run the
                // hide transition now so an active tooltip cannot outlive it.
                self.hide_track_tooltip_transition();
                // The tooltip sync timer only runs while the window is
                // visible; stop it so a tray-hidden window stops waking the
                // UI thread once a second.
                let _ = kill_timer(self.hwnd, TIMER_TOOLTIPS_ID);
                // Arm the idle release so a long tray-hidden window drops its
                // cached artwork blit (a few hundred KB); show_window() kills
                // the timer on restore.
                let _ = set_timer(self.hwnd, IDLE_ART_TIMER_ID, IDLE_ART_RELEASE_MS, None);
            } else {
                debug!("window close requested; quitting (close to tray is off)");
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }

    /// Owner-draw handler for the history listbox: paints light text on
    /// alternating black/grey rows, with a distinct header row. Without this,
    /// LBS_OWNERDRAWFIXED items render with default black text on the black
    /// background and are unreadable.
    fn draw_history_item(&self, item: &DRAWITEMSTRUCT) {
        let hdc = item.hDC;
        let index = item.itemID as usize;
        let selected = (item.itemState.0 & ODS_SELECTED.0) != 0;
        let scale = unsafe { GetDpiForWindow(self.hwnd).max(96) } as f32 / 96.0;

        let brush = if index == 0 {
            self.history_header_brush.get()
        } else if selected {
            self.history_selected_brush.get()
        } else if index.is_multiple_of(2) {
            self.history_row_even_brush.get()
        } else {
            self.history_row_odd_brush.get()
        };
        unsafe {
            let _ = FillRect(hdc, &item.rcItem, brush);
        }

        // Column layout comes from the shared HISTORY_COLUMNS table via
        // history_column_rects; the per-cell tooltip hit-test reads the same
        // geometry, so paint and tooltip can never disagree.
        let rects = history_column_rects(&item.rcItem, scale);
        let row_font = (13.0 * scale) as i32;
        let header_font = (11.0 * scale) as i32;
        let header_color = [0x9A, 0x9A, 0x9A, 0xFF];
        let accent_color = self.accent_color;

        let cell = |rect: RECT, text: &str, font: i32, color: [u8; 4], bold: bool| {
            if rect.right - rect.left <= 0 {
                return;
            }
            draw_string(&self.fonts, hdc, text, &mut { rect }, font, color, bold, false);
        };

        if index == 0 {
            // Header row.
            for (column, rect) in HISTORY_COLUMNS.iter().zip(&rects) {
                cell(*rect, column.label, header_font, header_color, true);
            }
        } else if let Some(entry) = self.history.entries.get(index - 1) {
            // Rows whose state reached the pill are highlighted in pink (the
            // accent color) with bold text; redundant re-reports and rejected
            // sessions render muted, so the bright rows are exactly what the
            // pill showed.
            let (row_color, bold) = if entry.disposition.shown() {
                (accent_color, true)
            } else {
                (HISTORY_MUTED_TEXT, false)
            };
            for (col, rect) in rects.iter().enumerate() {
                // Zero-allocate: the cell strings were precomputed at push
                // time (see `HistoryEntry::cells`).
                cell(*rect, &entry.cells[col], row_font, row_color, bold);
            }
        }
    }

    /// Owner-draw painter for the tray popup menu: the compact two-line track
    /// card, regular/disabled rows with a checkmark gutter, and flat
    /// separators. Normal runs use the Settings palette; under high contrast
    /// the system menu/highlight colors take over so the OS accessibility
    /// pairing is preserved.
    fn draw_tray_menu_item(&self, item: &DRAWITEMSTRUCT) {
        if item.itemData == 0 {
            return;
        }
        let entry = unsafe { &*(item.itemData as *const TrayMenuEntry) };
        let hdc = item.hDC;
        let colors = self.settings_colors;
        let hc = colors.high_contrast;
        let metrics = TrayMenuMetrics::for_window(self.hwnd, &self.fonts);
        let system_brush = |index: SYS_COLOR_INDEX| unsafe { GetSysColorBrush(index) };
        let menu_bg_brush = if hc {
            system_brush(COLOR_MENU)
        } else {
            self.settings_surface_brush.get()
        };
        unsafe {
            let _ = FillRect(hdc, &item.rcItem, menu_bg_brush);
        }

        match entry.kind {
            TrayMenuKind::HeaderCard => {
                if !hc {
                    unsafe {
                        let _ = FillRect(hdc, &item.rcItem, self.settings_small_fill_brush.get());
                    }
                }
                let text_left = item.rcItem.left + metrics.card_pad_x;
                let text_right = item.rcItem.right - metrics.card_pad_x;
                if text_right <= text_left {
                    return;
                }
                let title_top = item.rcItem.top + metrics.card_pad_v;
                let mut title_rect = RECT {
                    left: text_left,
                    top: title_top,
                    right: text_right,
                    bottom: title_top + metrics.card_title_h,
                };
                let title_color = if hc {
                    sys_color_rgba(COLOR_MENUTEXT)
                } else {
                    colors.text
                };
                draw_string(
                    &self.fonts,
                    hdc,
                    &entry.first,
                    &mut title_rect,
                    metrics.card_title_px,
                    title_color,
                    true,
                    false,
                );
                if !entry.second.is_empty() {
                    let detail_top = title_rect.bottom + metrics.card_gap;
                    let mut detail_rect = RECT {
                        left: text_left,
                        top: detail_top,
                        right: text_right,
                        bottom: detail_top + metrics.card_detail_h,
                    };
                    let detail_color = if hc {
                        sys_color_rgba(COLOR_MENUTEXT)
                    } else {
                        colors.muted
                    };
                    draw_string(
                        &self.fonts,
                        hdc,
                        &entry.second,
                        &mut detail_rect,
                        metrics.card_detail_px,
                        detail_color,
                        false,
                        false,
                    );
                }
            }
            TrayMenuKind::Item => {
                let selected = (item.itemState.0 & ODS_SELECTED.0) != 0;
                let disabled = (item.itemState.0 & (ODS_DISABLED.0 | ODS_GRAYED.0)) != 0;
                let checked = (item.itemState.0 & ODS_CHECKED.0) != 0;
                if selected && !disabled {
                    let highlight_brush = if hc {
                        system_brush(COLOR_HIGHLIGHT)
                    } else {
                        self.settings_hover_brush.get()
                    };
                    unsafe {
                        let _ = FillRect(hdc, &item.rcItem, highlight_brush);
                    }
                }
                let text_color = if hc {
                    if disabled {
                        sys_color_rgba(COLOR_GRAYTEXT)
                    } else if selected {
                        sys_color_rgba(COLOR_HIGHLIGHTTEXT)
                    } else {
                        sys_color_rgba(COLOR_MENUTEXT)
                    }
                } else if disabled {
                    colors.faint
                } else {
                    colors.text
                };
                if checked {
                    let mut check_rect = RECT {
                        left: item.rcItem.left + metrics.item_pad_x,
                        right: item.rcItem.left + metrics.item_pad_x + metrics.check_gutter,
                        top: item.rcItem.top,
                        bottom: item.rcItem.bottom,
                    };
                    let check_color = if hc {
                        if selected {
                            sys_color_rgba(COLOR_HIGHLIGHTTEXT)
                        } else {
                            sys_color_rgba(COLOR_MENUTEXT)
                        }
                    } else if disabled {
                        colors.faint
                    } else {
                        self.accent_color
                    };
                    draw_string(
                        &self.fonts,
                        hdc,
                        "✓",
                        &mut check_rect,
                        metrics.check_px,
                        check_color,
                        true,
                        true,
                    );
                }
                let arrow_gutter = if entry.has_submenu { metrics.arrow_gutter } else { 0 };
                let text_left = item.rcItem.left + metrics.item_pad_x + metrics.check_gutter;
                let text_right = item.rcItem.right - metrics.item_pad_x - arrow_gutter;
                if text_right > text_left {
                    let mut text_rect = RECT {
                        left: text_left,
                        top: item.rcItem.top,
                        right: text_right,
                        bottom: item.rcItem.bottom,
                    };
                    draw_string(
                        &self.fonts,
                        hdc,
                        &entry.first,
                        &mut text_rect,
                        metrics.item_px,
                        text_color,
                        false,
                        false,
                    );
                }
            }
            TrayMenuKind::Separator => {
                let line_brush = if hc {
                    system_brush(COLOR_GRAYTEXT)
                } else {
                    self.settings_border_brush.get()
                };
                let y = item.rcItem.top + (item.rcItem.bottom - item.rcItem.top) / 2;
                let thickness = metrics.scale.round().max(1.0) as i32;
                let line = RECT {
                    left: item.rcItem.left + metrics.item_pad_x,
                    top: y,
                    right: item.rcItem.right - metrics.item_pad_x,
                    bottom: y + thickness,
                };
                if line.right > line.left {
                    unsafe {
                        let _ = FillRect(hdc, &line, line_brush);
                    }
                }
            }
        }
    }

    fn on_destroy(&mut self) {
        info!("main window destroyed; app quitting");
        remove_tray_icon(self.hwnd);
        if let Some(current) = &mut self.current {
            free_art_blit(&mut current.art_blit);
            free_art_blit(&mut current.icon_blit);
        }
        unsafe {
            let _ = kill_timer(self.hwnd, TIMER_TOOLTIPS_ID);
            let _ = kill_timer(self.hwnd, TRAY_RETRY_TIMER_ID);
            if !self.tooltip_ctrl.0.is_null() {
                let _ = DestroyWindow(self.tooltip_ctrl);
                self.tooltip_ctrl = HWND::default();
            }
        }
        // The listbox font and every brush are `Owned*` handles: they drop
        // with the state box at WM_NCDESTROY and delete themselves exactly
        // once — there is no manual free list to keep in sync here.
    }

    /// Marks the whole window for repaint on the next WM_PAINT. Deliberately
    /// cheap — it only invalidates the client area and does no work at call
    /// time (no DIB recreation, no font/brush setup), so settings-mutating
    /// click arms may call it freely after every mutation to repaint the new
    /// value and hover state in the same frame.
    fn invalidate(&self) {
        unsafe {
            let _ = invalidate_rect(self.hwnd, None, false);
        }
    }

    /// Invalidates only the given client-space region, so hover highlights
    /// repaint a small band instead of the whole window.
    fn invalidate_rect(&self, rect: &RECT) {
        unsafe {
            let _ = invalidate_rect(self.hwnd, Some(rect), false);
        }
    }

    /// Invalidates only the settings rows whose hover or focus state changed
    /// (pixel-identical to repainting the whole pane: every other row is
    /// unchanged). The row rects come from the same layout the hover
    /// hit-testing and the paint use.
    fn invalidate_hover_rows(&self, client_w: i32, old: Option<(usize, SettingSub)>, new: Option<(usize, SettingSub)>) {
        let scale = unsafe { GetDpiForWindow(self.hwnd).max(96) } as f32 / 96.0;
        let sidebar_w = (SIDEBAR_W * scale).round() as i32;
        let pad = (PAD * scale) as i32;
        let items = self
            .settings_items(sidebar_w, client_w, pad, scale, self.settings_scroll_y)
            .items;
        for (row, _) in [old, new].into_iter().flatten() {
            // Row indices count rows only (headers are skipped), so walk the
            // row items to find the rect at that ordinal.
            let rect = items
                .iter()
                .filter_map(|i| match i {
                    SettingsItem::Row { rect, .. } => Some(rect),
                    _ => None,
                })
                .nth(row);
            if let Some(rect) = rect {
                self.invalidate_rect(rect);
            }
        }
    }

    /// Clears both Settings interaction cursors when the pane is left: the
    /// keyboard focus reset is explicit here, while pointer leave clears only
    /// `settings_pointer_hover`.
    fn clear_settings_pane_state(&mut self, client_w: i32) {
        let old_focus = self.settings_keyboard_focus.take();
        let old_hover = self.settings_pointer_hover.take();
        self.invalidate_hover_rows(client_w, old_focus, None);
        self.invalidate_hover_rows(client_w, old_hover, None);
    }

    fn show_window(&mut self) {
        unsafe {
            // A restored window invalidates the idle-release deadline; if the
            // blit was released, paint rebuilds it lazily.
            let _ = kill_timer(self.hwnd, IDLE_ART_TIMER_ID);
            let _ = ShowWindow(self.hwnd, SW_SHOWMAXIMIZED);
            // The foreground lock can reject SetForegroundWindow (the thread
            // never held the foreground); without a fallback the window would
            // open silently behind the current app. Bring it to the top of the
            // z-order without stealing focus instead.
            if !SetForegroundWindow(self.hwnd).as_bool() {
                let _ = set_window_pos(
                    self.hwnd,
                    HWND_TOP,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
        self.apply_pane();
        // The tooltip timer only runs while the window is visible (see
        // install_tooltip and on_close), so it must be (re)started here.
        unsafe {
            let _ = set_timer(self.hwnd, TIMER_TOOLTIPS_ID, TOOLTIP_POLL_MS, None);
        }
        // The window was hidden, so the timer skipped its syncs; rebuild
        // the tool definitions now so hover works immediately on restore.
        self.sync_tooltips();
        debug!("main window shown");
    }

    /// Supersedes any in-flight Copy logs request: the previous worker is
    /// told to stop, the generation advances so its late completion is
    /// ignored, and any prior "Copied" feedback is cleared for the new click.
    fn begin_logs_copy_request(&mut self) -> u64 {
        if let Some(previous) = self.logs_copy_request.take() {
            previous.cancel.store(true, Ordering::Relaxed);
        }
        self.logs_copy_generation = self.logs_copy_generation.wrapping_add(1).max(1);
        self.logs_copied_at = None;
        self.logs_copy_generation
    }

    /// Starts an asynchronous copy of the current run's log file to the
    /// clipboard (UTF-16 with per-line newlines preserved) and shows a
    /// pending state until the worker completion returns. Reading, UTF-8
    /// validation, and UTF-16 block preparation run off the UI thread; the
    /// UI thread keeps only the final clipboard hand-off and "Copied" state.
    /// A newer click cancels the previous request and bumps the generation
    /// so only the latest completion can update the feedback or timer.
    fn copy_logs(&mut self, hwnd: HWND) {
        let generation = self.begin_logs_copy_request();
        let path = self.cfg().logs_dir().join("log-Live.log");
        let cancel = Arc::new(AtomicBool::new(false));
        match spawn_logs_copy_worker(
            hwnd,
            path,
            generation,
            Arc::clone(&cancel),
            Arc::clone(&self.logs_copy_result),
        ) {
            Ok(()) => {
                self.logs_copy_request = Some(PendingLogsCopy { generation, cancel });
                self.invalidate();
                debug!("copy logs: background snapshot started (request {generation})");
            }
            Err(detail) => {
                let error = LogsCopyError::WorkerUnavailable(detail);
                report_logs_copy_failure(hwnd, &error);
                self.invalidate();
            }
        }
    }

    /// Accepts a worker completion only when it belongs to the currently
    /// pending request; anything else is stale and discarded.
    fn accept_logs_copy_completion(&mut self, generation: u64, outcome: LogsCopyOutcome) -> Option<LogsCopyOutcome> {
        if self
            .logs_copy_request
            .as_ref()
            .is_none_or(|request| request.generation != generation)
        {
            return None;
        }
        self.logs_copy_request = None;
        Some(outcome)
    }

    /// Cancels any in-flight Copy logs request during window teardown so its
    /// worker stops and a stale completion is never applied.
    fn cancel_logs_copy(&mut self) {
        if let Some(request) = self.logs_copy_request.take() {
            request.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Opens `path` with the OS's default handler, from the UI thread, with a
    /// COM apartment active for the call: the shell's documentation requires
    /// COM initialized before `ShellExecuteW`, and the UI thread otherwise
    /// has none. `CoUninitialize` runs only when this call's own init
    /// succeeded, so a thread that already initialized COM (either apartment
    /// model) is left exactly as it was found. Returns the raw
    /// `ShellExecuteW` result; callers treat values <= 32 as failure.
    fn shell_open(&self, path: &std::path::Path) -> i32 {
        let file = wide(&path.to_string_lossy());
        let verb = wide("open");
        unsafe {
            let initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let result = shell_execute(
                self.hwnd,
                PCWSTR(verb.as_ptr()),
                PCWSTR(file.as_ptr()),
                None,
                None,
                SW_SHOW,
            );
            if initialized {
                CoUninitialize();
            }
            result as i32
        }
    }

    /// Opens the current run's log file (`log-Live.log`) in the default
    /// application registered for its extension (i.e. the user's preferred
    /// text editor), mirroring `copy_logs`, which snapshots the same path. The OS
    /// picks the handler; `ShellExecuteW` returns a value <= 32 on failure,
    /// which is surfaced to the debug log rather than the screen.
    fn open_logs(&self) -> bool {
        let path = self.cfg().logs_dir().join("log-Live.log");
        let code = self.shell_open(&path);
        if code <= 32 {
            debug!("open logs: ShellExecuteW failed (code {code}) for {path:?}");
            false
        } else {
            info!("opened the live log in the default editor");
            true
        }
    }

    /// Opens `config.toml` in the default application registered for its
    /// extension (i.e. the user's preferred text editor), mirroring
    /// `open_logs`. The path is resolved via `Config::config_path`, the same
    /// path `save()` writes. The OS picks the handler; `ShellExecuteW` returns
    /// a value <= 32 on failure, which is surfaced to the debug log rather
    /// than the screen. Hand-edits apply on the next launch (no live reload).
    fn open_config(&self) -> bool {
        let path = match Config::config_path() {
            Ok(path) => path,
            Err(error) => {
                debug!("open config: resolving the config path failed: {error:#}");
                return false;
            }
        };
        let code = self.shell_open(&path);
        if code <= 32 {
            debug!("open config: ShellExecuteW failed (code {code}) for {path:?}");
            false
        } else {
            info!("opened config.toml in the default editor");
            true
        }
    }

    /// Relaunches the app so the on-disk `config.toml` is reloaded. The
    /// restart handshake runs on a dedicated helper; this UI method only
    /// initiates it, so the message loop keeps pumping during the bounded
    /// ready wait and successor re-verification. No app data is cleared.
    fn reload_config(&self) {
        crate::spawn_handoff_thread(self.hwnd);
    }

    /// Toggles start-on-login with the registry and config kept consistent
    ///: the registry write happens first so a failed write never
    /// leaves a config value the OS does not honor; if the subsequent config
    /// save fails (banner set by `persist_change`), the registry change is
    /// rolled back to the previous value, so the next launch cannot silently
    /// revert the user's toggle.
    fn toggle_autostart(&mut self, new_value: bool) {
        let previous = self.cfg().behavior.start_on_login;
        if let Err(error) = autostart::apply(new_value) {
            error!("start-on-login update failed: {error:#}");
            return;
        }
        self.mutate_config(|cfg| cfg.behavior.start_on_login = new_value);
        if self.config_status.is_some() {
            warn!(
                "config save failed after the start-on-login change; reverting the registry entry and the in-memory toggle"
            );
            if let Err(error) = autostart::apply(previous) {
                error!("reverting the start-on-login registry entry also failed: {error:#}");
            }
            // The in-memory value must follow the registry back: the pane
            // must not show ON while no autostart entry exists. Under
            // PersistenceDisabled/Conflict the re-save writes nothing (the
            // banner stays), so this only realigns what the UI shows with
            // what the OS honors.
            self.mutate_config(|cfg| cfg.behavior.start_on_login = previous);
        }
    }

    /// Pins the overlay to a vertical/horizontal anchor: clears any absolute
    /// override, persists the choice, and nudges the live overlay into place.
    fn apply_anchor(&mut self, vertical: VerticalPosition, horizontal: HorizontalPosition) {
        self.mutate_config(|cfg| {
            cfg.overlay.vertical = vertical;
            cfg.overlay.horizontal = horizontal;
            cfg.overlay.position_x = None;
            cfg.overlay.position_y = None;
        });
        info!("overlay position set: vertical={vertical:?} horizontal={horizontal:?}");
        let cfg = self.cfg();
        set_positions(
            self.overlay_hwnd,
            OverlayPos::from_config(&cfg),
            OverlayPos::compact_from_config(&cfg),
        );
    }

    /// Clears any custom X/Y override and returns to the default top-center anchor.
    fn reset_position(&mut self) {
        self.apply_anchor(VerticalPosition::Top, HorizontalPosition::Center);
        // If the position adjustor is open, move it back to the default spot too.
        crate::positioner::reset_position();
    }

    /// Pins the Compact layout to a vertical/horizontal anchor (independent
    /// position): clears any absolute override, persists, and nudges the live
    /// overlay into place.
    fn apply_compact_anchor(&mut self, vertical: VerticalPosition, horizontal: HorizontalPosition) {
        self.mutate_config(|cfg| {
            cfg.overlay.compact_vertical = vertical;
            cfg.overlay.compact_horizontal = horizontal;
            cfg.overlay.compact_position_x = None;
            cfg.overlay.compact_position_y = None;
        });
        info!("compact position set: vertical={vertical:?} horizontal={horizontal:?}");
        let cfg = self.cfg();
        set_positions(
            self.overlay_hwnd,
            OverlayPos::from_config(&cfg),
            OverlayPos::compact_from_config(&cfg),
        );
    }

    /// Clears the Compact layout's custom X/Y override and returns it to the
    /// default top-center anchor. The shared adjustor moves with it when open.
    fn reset_compact_position(&mut self) {
        self.apply_compact_anchor(VerticalPosition::Top, HorizontalPosition::Center);
        crate::positioner::reset_position();
    }

    /// Enables or disables the independent Compact position. The first enable
    /// initializes the Compact fields from the current Expanded position
    /// (Compact never starts from a hard-coded spot); later re-enables restore
    /// the previously customized values instead. The compact row is editable
    /// even while following, so values the user set there count as
    /// customization (`compact_is_default` returns false) and the first-enable
    /// copy is skipped, preserving them. See
    /// `config::OverlayConfig::compact_is_default`.
    fn set_compact_separate(&mut self, separate: bool) {
        // Same lock discipline as `mutate_config`: the write guard covers only
        // the in-memory mutation, and `save_checked` runs after the lock is
        // released so the disk write never stalls other config readers.
        let mut changed = {
            let mut cfg = self.config.write().unwrap_or_else(|poisoned| poisoned.into_inner());
            if separate {
                if cfg.overlay.compact_is_default() {
                    cfg.overlay.compact_vertical = cfg.overlay.vertical;
                    cfg.overlay.compact_horizontal = cfg.overlay.horizontal;
                    cfg.overlay.compact_margin = cfg.overlay.margin;
                    cfg.overlay.compact_position_x = cfg.overlay.position_x;
                    cfg.overlay.compact_position_y = cfg.overlay.position_y;
                    cfg.overlay.compact_monitor = cfg.overlay.monitor;
                    cfg.overlay.compact_monitor_device_id = cfg.overlay.monitor_device_id.clone();
                    cfg.overlay.compact_monitor_device_index = cfg.overlay.monitor_device_index;
                }
                cfg.overlay.compact_position_separate = true;
            } else {
                cfg.overlay.compact_position_separate = false;
            }
            cfg.clone()
        };
        self.persist_change(&mut changed);
        self.schedule_settings_preview();
        // The log keeps the raw field value (greppable) and the displayed
        // polarity (ON = follows Expanded = field false).
        info!(
            "compact_position_separate set to {separate} ({})",
            if separate {
                "compact position: independent"
            } else {
                "compact position: follows expanded"
            }
        );
        crate::overlay::set_compact_separate(self.overlay_hwnd, separate);
    }

    /// Sets the target display mode, persists it, and nudges the live overlay.
    /// The overlay resolves the target against the current display layout
    /// itself on every placement, so no display handles are exchanged here.
    fn apply_monitor(&mut self, mode: MonitorMode) {
        self.mutate_config(|cfg| cfg.overlay.monitor = mode);
        info!("overlay monitor set: {mode:?}");
        let cfg = self.cfg();
        set_positions(
            self.overlay_hwnd,
            OverlayPos::from_config(&cfg),
            OverlayPos::compact_from_config(&cfg),
        );
    }
}

/// Whether an incoming playback state repeats what the current activity
/// already displays. This mirrors the overlay's suppression predicate: such
/// a re-report never changes the pill, so its history row records grey
/// instead of highlighting.
fn redundant_state_row(displayed: PlaybackState, incoming: PlaybackState) -> bool {
    displayed == incoming
}

fn history_row(track: &TrackInfo, at: OffsetDateTime, state: PlaybackState) -> String {
    let artist = if track.artist.trim().is_empty() {
        ""
    } else {
        &track.artist
    };
    let status = match state {
        PlaybackState::Playing => "▶",
        PlaybackState::Paused => "‖",
        PlaybackState::Stopped => "■",
        PlaybackState::NowPlaying => "♪",
    };
    let mut row = format!("{}  {}  {} — {}", format_hms(at), status, track.title, artist);
    if !track.album.trim().is_empty() {
        row.push_str(&format!(" — {}", track.album));
    }
    row
}

/// One history table column. `fixed_w` (logical px) wins when set; otherwise
/// the column takes `share` of the flexible width left after the fixed
/// columns and the inter-column gaps, with the final column absorbing the
/// floor-truncation remainder. `min_w` floors a column's rendered width so
/// its header text fits without ellipsis (headers are 11px, rows 13px at
/// 96 DPI).
struct HistoryColumn {
    /// Header label; also the source for both header strings.
    label: &'static str,
    fixed_w: Option<f32>,
    share: f32,
    min_w: f32,
}

/// The history table's single source of truth: the owner-draw paint, the
/// per-cell tooltip hit-test, and the header strings all read this slice,
/// so adding a column cannot desync any of them.
const HISTORY_COLUMNS: [HistoryColumn; 9] = [
    HistoryColumn {
        label: "TIME",
        fixed_w: Some(78.0),
        share: 0.0,
        min_w: 0.0,
    },
    // STATE shows only a glyph, but its header must fit.
    HistoryColumn {
        label: "STATE",
        fixed_w: Some(44.0),
        share: 0.0,
        min_w: 44.0,
    },
    HistoryColumn {
        label: "TITLE",
        fixed_w: None,
        share: 0.30,
        min_w: 40.0,
    },
    HistoryColumn {
        label: "ARTIST",
        fixed_w: None,
        share: 0.20,
        min_w: 42.0,
    },
    HistoryColumn {
        label: "ALBUM",
        fixed_w: None,
        share: 0.17,
        min_w: 46.0,
    },
    HistoryColumn {
        label: "DURATION",
        fixed_w: None,
        share: 0.09,
        min_w: 66.0,
    },
    HistoryColumn {
        label: "TRACK",
        fixed_w: None,
        share: 0.06,
        min_w: 46.0,
    },
    HistoryColumn {
        label: "GENRE",
        fixed_w: None,
        share: 0.13,
        min_w: 44.0,
    },
    HistoryColumn {
        label: "SOURCE",
        fixed_w: None,
        share: 0.0,
        min_w: 52.0,
    },
];

/// The column count as a type-level constant, so `history_column_rects` can
/// return its rects by value — the owner-draw paint re-derives them per
/// visible row, and a fixed-size array keeps that allocation-free.
const HISTORY_COLUMN_COUNT: usize = HISTORY_COLUMNS.len();

const HISTORY_COL_TIME: usize = 0;
const HISTORY_COL_STATE: usize = 1;
// Indices into HISTORY_COLUMNS for the remaining columns, so a reorder
// cannot silently scramble the cell↔header mapping in `history_cell_text`.
// SOURCE (8) is the matcher's fallback arm and needs no name.
const HISTORY_COL_TITLE: usize = 2;
const HISTORY_COL_ARTIST: usize = 3;
const HISTORY_COL_ALBUM: usize = 4;
const HISTORY_COL_DURATION: usize = 5;
const HISTORY_COL_TRACK: usize = 6;
const HISTORY_COL_GENRE: usize = 7;
const HISTORY_COL_SOURCE: usize = 8;

/// Computes every column's client rect within one listbox row: pad/gap
/// scaling, floor-truncated proportional shares, remainder on the last
/// share-less column. Every column is floored at its header-fit `min_w`
/// (fixed widths are max(fixed_w, min_w) scaled); the tooltip hit-test
/// consumes the same result, so paint and hit-test can never disagree.
fn history_column_rects(row: &RECT, scale: f32) -> [RECT; HISTORY_COLUMN_COUNT] {
    let pad = (8.0 * scale) as i32;
    let gap = (4.0 * scale) as i32;
    let inner_left = row.left + pad;
    let inner_right = (row.right - pad).max(inner_left);

    // Returned by value: the owner-draw paint re-derives these per visible
    // row on every repaint, so the two Vec allocations this used to make
    // (widths, rects) ran at row-count × repaint rate.
    let mut widths = [0i32; HISTORY_COLUMN_COUNT];
    // Only genuinely fixed columns reserve space up front; the flexible
    // shares divide what remains, then each is floored at its own minimum
    // (a floor can exceed its share on a narrow window — the rects clamp
    // into the row's interior, and the hit-test sees the same result).
    let mut fixed_total = 0i32;
    for (index, column) in HISTORY_COLUMNS.iter().enumerate() {
        if let Some(w) = column.fixed_w {
            widths[index] = (w.max(column.min_w) * scale) as i32;
            fixed_total += widths[index];
        }
    }
    let gaps = gap * (HISTORY_COLUMNS.len() as i32 - 1);
    let flexible = (inner_right - inner_left - fixed_total - gaps).max(0);
    let mut used = 0i32;
    for (index, column) in HISTORY_COLUMNS.iter().enumerate() {
        if column.fixed_w.is_none() && column.share > 0.0 {
            widths[index] = ((flexible as f32 * column.share) as i32).max((column.min_w * scale) as i32);
            used += widths[index];
        }
    }
    // The last share-less column absorbs the proportion rounding remainder.
    if let Some(last) = HISTORY_COLUMNS
        .iter()
        .rposition(|c| c.fixed_w.is_none() && c.share == 0.0)
    {
        widths[last] = ((flexible - used).max(0)).max((HISTORY_COLUMNS[last].min_w * scale) as i32);
    }

    let mut x = inner_left;
    let mut rects = [RECT::default(); HISTORY_COLUMN_COUNT];
    for (index, w) in widths.into_iter().enumerate() {
        // Clamp both edges into the row's padded interior: fixed-width
        // columns can overrun a narrower-than-needed row, and an
        // unclamped left edge would invert the rect (right < left).
        let left = x.min(inner_right);
        rects[index] = RECT {
            left,
            top: row.top,
            right: (x + w).min(inner_right),
            bottom: row.bottom,
        };
        x += w + gap;
    }
    rects
}

/// The header line shown in the row-0 tooltip, derived from the shared
/// column table so it can never drift from the painted headers.
fn history_header_line() -> String {
    HISTORY_COLUMNS.iter().map(|c| c.label).collect::<Vec<_>>().join(" | ")
}

/// Maps a listbox-client x to the column index whose rect contains it. A
/// point in an inter-column gap or on a collapsed (zero-width) column
/// answers None — never a neighboring cell's text. Mirrors the paint's
/// rect arithmetic through the same `history_column_rects` source.
fn history_cell_at_x(rects: &[RECT], x: i32) -> Option<usize> {
    rects
        .iter()
        .position(|rect| x >= rect.left && x < rect.right && rect.right > rect.left)
}

/// The tooltip text of one cell: the state column spells the glyph out,
/// everything else shows the painted value verbatim. None when the field
/// is absent (the caller decides the fallback).
fn history_cell_tooltip_text(entry: &HistoryEntry, col: usize) -> Option<String> {
    match col {
        HISTORY_COL_TIME => (!entry.cells[HISTORY_COL_TIME].is_empty()).then(|| entry.cells[HISTORY_COL_TIME].clone()),
        HISTORY_COL_STATE => Some(
            match entry.state {
                PlaybackState::Playing | PlaybackState::NowPlaying => "Playing",
                PlaybackState::Paused => "Paused",
                PlaybackState::Stopped => "Stopped",
            }
            .to_string(),
        ),
        HISTORY_COL_TITLE => {
            (!entry.cells[HISTORY_COL_TITLE].is_empty()).then(|| entry.cells[HISTORY_COL_TITLE].clone())
        }
        HISTORY_COL_ARTIST => {
            (!entry.cells[HISTORY_COL_ARTIST].is_empty()).then(|| entry.cells[HISTORY_COL_ARTIST].clone())
        }
        HISTORY_COL_ALBUM => {
            (!entry.cells[HISTORY_COL_ALBUM].is_empty()).then(|| entry.cells[HISTORY_COL_ALBUM].clone())
        }
        HISTORY_COL_DURATION => {
            (!entry.cells[HISTORY_COL_DURATION].is_empty()).then(|| entry.cells[HISTORY_COL_DURATION].clone())
        }
        HISTORY_COL_TRACK => {
            (!entry.cells[HISTORY_COL_TRACK].is_empty()).then(|| entry.cells[HISTORY_COL_TRACK].clone())
        }
        HISTORY_COL_GENRE => {
            (!entry.cells[HISTORY_COL_GENRE].is_empty()).then(|| entry.cells[HISTORY_COL_GENRE].clone())
        }
        _ => (!entry.cells[HISTORY_COL_SOURCE].is_empty()).then(|| entry.cells[HISTORY_COL_SOURCE].clone()),
    }
}

/// The full tooltip line for one cell: "LABEL: value", or "LABEL: Unknown"
/// when the source did not report that field.
fn history_cell_tooltip_line(entry: &HistoryEntry, col: usize) -> String {
    let label = HISTORY_COLUMNS[col].label;
    let value = history_cell_tooltip_text(entry, col).filter(|text| !text.trim().is_empty());
    match value {
        Some(value) => format!("{label}: {value}"),
        None => format!("{label}: Unknown"),
    }
}

/// Precomputes all nine cell strings for one history row at push time, so
/// the owner-draw paint (which re-runs per visible row per repaint) never
/// allocates: the paint reads `entry.cells[col]` directly. Same content the
/// per-column matcher produced before, just materialized once.
fn history_cell_texts(track: &TrackInfo, at_label: &str, state: PlaybackState) -> [String; 9] {
    [
        at_label.to_string(),
        match state {
            PlaybackState::Playing => "▶",
            PlaybackState::Paused => "‖",
            PlaybackState::Stopped => "■",
            PlaybackState::NowPlaying => "♪",
        }
        .to_string(),
        track.title.clone(),
        if track.artist.trim().is_empty() {
            String::new()
        } else {
            track.artist.clone()
        },
        track.album.clone(),
        track
            .duration_secs
            .map(crate::events::format_duration_secs)
            .unwrap_or_default(),
        match (track.track_number, track.track_count) {
            (Some(n), Some(c)) => format!("{n}/{c}"),
            _ => String::new(),
        },
        track.genre.clone().unwrap_or_default(),
        if track.source_app.trim().is_empty() {
            String::new()
        } else {
            track.source_app.as_str().to_owned()
        },
    ]
}

fn log_art_blit_failure() {
    // A broken blit fails at repaint rate; one line per interval keeps the
    // diagnosis without flooding log-Live.log (shared throttle helper).
    if crate::logging::should_log("artwork-blit-failure", Duration::from_secs(30)) {
        error!("artwork blit failed");
    }
}

/// Logs a refused listbox mutation: `LB_ERRSPACE` (−2) means the
/// insert/delete was rejected under memory pressure, and `LB_ERR` (−1) a bad
/// index or no item — either silently desyncs the listbox from the history
/// mirror. The mirror degrades gracefully — its reads re-query
/// `LB_GETCOUNT` rather than trusting a stored count — so this is a
/// diagnostics line, not an error path.
fn log_lb_result(result: LRESULT, operation: &str) {
    match result.0 {
        -2 => debug!(
            "history listbox {operation} refused with LB_ERRSPACE (memory pressure); the list may diverge from the history mirror"
        ),
        -1 => debug!(
            "history listbox {operation} failed with LB_ERR (bad index or missing item); the list may diverge from the history mirror"
        ),
        _ => {}
    }
}

/// Builds the cached AlphaBlend source for the decoded premultiplied artwork:
/// a memory DC with the pixels in a DIB section. Built once per decode (the
/// pixels never change between repaints), so the paint path performs no
/// per-paint GDI allocation. The buffer must be exactly `base² × 4` bytes.
fn build_art_blit(pm: &[u8], base: i32) -> Option<ArtBlit> {
    if base <= 0 || pm.len() != base as usize * base as usize * 4 {
        return None;
    }
    let mem = unsafe { CreateCompatibleDC(None) };
    if mem.0.is_null() {
        return None;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: base,
            biHeight: -base,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: 0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    let hbm = unsafe { create_dib_section(Some(mem), &info, DIB_RGB_COLORS, &mut bits, None, 0) };
    let Ok(hbm) = hbm else {
        unsafe {
            let _ = DeleteDC(mem);
        }
        return None;
    };
    if bits.is_null() {
        unsafe {
            let _ = delete_object(hbm);
            let _ = DeleteDC(mem);
        }
        return None;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(pm.as_ptr(), bits.cast::<u8>(), pm.len());
        let old = select_object(mem, hbm);
        Some(ArtBlit { mem, hbm, old, base })
    }
}

/// Frees a cached art-blit source. The caller keeps it alive across repaints
/// and drops it when the artwork changes or the window is destroyed.
fn free_art_blit(blit: &mut Option<ArtBlit>) {
    blit.take();
}

/// Blits the cached premultiplied artwork into the tile at `px` pixels.
/// `src` selects the visible part of the source buffer: the now-playing tile
/// shows a centered square crop of the contained decode (the same view the
/// old square decode produced), while the app icon uses its whole buffer.
/// `AlphaBlend` with `AC_SRC_ALPHA` composites the premultiplied pixels
/// source-over, so translucent artwork blends correctly over whatever is
/// beneath the tile; a plain SRCCOPY copy would paste the premultiplied
/// values verbatim, darkening translucent pixels.
fn draw_art_blit(hdc: HDC, blit: &ArtBlit, px: i32, x: i32, y: i32, src: (i32, i32, i32, i32)) {
    if px <= 0 || src.2 <= 0 || src.3 <= 0 {
        return;
    }
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let drawn = unsafe { AlphaBlend(hdc, x, y, px, px, blit.mem, src.0, src.1, src.2, src.3, blend) };
    if !drawn.as_bool() {
        log_art_blit_failure();
    }
}

/// The source rect for a square tile inside the contained decode buffer: the
/// largest centered square of the cover, with the transparent bars excluded.
/// A square cover (or a missing size) covers the whole buffer, so its blit is
/// byte-identical to the old square decode.
fn art_square_source(base: i32, content: Option<(u16, u16)>) -> (i32, i32, i32, i32) {
    let whole = (0, 0, base, base);
    let Some((cw, ch)) = content else {
        return whole;
    };
    let (cw, ch) = (cw as i32, ch as i32);
    if cw <= 0 || ch <= 0 || cw > base || ch > base {
        return whole;
    }
    let ox = (base - cw) / 2;
    let oy = (base - ch) / 2;
    let side = cw.min(ch);
    (ox + (cw - side) / 2, oy + (ch - side) / 2, side, side)
}

fn client_size(hwnd: HWND) -> (i32, i32) {
    let mut rect = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rect);
    }
    (rect.right, rect.bottom)
}

/// Full details of a history entry, shown in the hover tooltip.
fn entry_detail(entry: &HistoryEntry) -> String {
    let mut parts = vec![
        format!(
            "{}  {}",
            format_hms(entry.at),
            match entry.state {
                PlaybackState::Playing => "Playing",
                PlaybackState::Paused => "Paused",
                PlaybackState::Stopped => "Stopped",
                PlaybackState::NowPlaying => "Playing",
            }
        ),
        entry.track.title.clone(),
    ];
    if let Some(reason) = entry.disposition.detail() {
        parts.push(format!("({reason})"));
    }
    push_track_detail_lines(&mut parts, &entry.track);
    parts.join("\n")
}

/// Details of the track in the Now Playing block, shown in that block's
/// hover tooltip. Same fields as `entry_detail` minus the timestamp and
/// filtered markers: the block is "now" and only accepted sources reach it.
fn now_playing_detail(track: &TrackInfo, state: PlaybackState) -> String {
    let mut parts = vec![
        match state {
            PlaybackState::Playing | PlaybackState::NowPlaying => "Playing",
            PlaybackState::Paused => "Paused",
            PlaybackState::Stopped => "Stopped",
        }
        .to_string(),
        track.title.clone(),
    ];
    push_track_detail_lines(&mut parts, track);
    parts.join("\n")
}

/// Appends the artist / album / context / meta / source lines shared by the
/// history-row and Now Playing tooltip builders.
fn push_track_detail_lines(parts: &mut Vec<String>, track: &TrackInfo) {
    if !track.artist.trim().is_empty() {
        parts.push(track.artist.clone());
    }
    if !track.album.trim().is_empty() {
        parts.push(track.album.clone());
    }
    // Subtitle and album artist carry useful context when the album title is
    // empty (some apps populate one but not the other).
    if track.album.trim().is_empty() {
        if !track.subtitle.trim().is_empty() {
            parts.push(track.subtitle.clone());
        }
        if !track.album_artist.trim().is_empty() {
            parts.push(track.album_artist.clone());
        }
    }
    let meta = track.meta_line(track.album.trim().is_empty());
    if !meta.is_empty() {
        parts.push(meta);
    }
    if !track.source_app.trim().is_empty() {
        parts.push(track.source_app.as_str().to_owned());
    }
}

fn register_main_class(instance: HINSTANCE, class_name: &[u16]) -> Result<()> {
    Ok(crate::winutil::register_class_once(
        &REGISTERED,
        instance,
        class_name,
        Some(window_proc),
        || None,
        "the main window",
    )?)
}

static REGISTERED: OnceLock<()> = OnceLock::new();

/// The shared system application icon, loaded once and reused for every tray
/// (re)add. `LoadIconW(None, IDI_APPLICATION)` returns a system-owned handle
/// that must never be destroyed, so a single load serves the initial add and
/// every `TaskbarCreated` re-add after an Explorer restart. The handle is
/// stored as a raw value: `HICON` is not `Send`/`Sync`.
static TRAY_ICON: OnceLock<isize> = OnceLock::new();

fn tray_icon() -> Result<HICON> {
    let raw = *TRAY_ICON.get_or_init(|| {
        match unsafe { LoadIconW(None, IDI_APPLICATION) } {
            Ok(icon) => icon.0 as isize,
            Err(error) => {
                // A failed stock-icon load (broken system resources) is a
                // normal initialization failure, not a panic. The
                // failure is cached: a re-add would log the same error.
                error!("LoadIconW(IDI_APPLICATION) failed: {error}");
                0
            }
        }
    });
    if raw == 0 {
        anyhow::bail!("the tray icon could not be loaded");
    }
    Ok(HICON(raw as *mut c_void))
}

fn install_tray_icon(hwnd: HWND) -> Result<()> {
    // A contained wndproc panic skips the normal WM_DESTROY teardown, which
    // would leave a ghost tray icon (Explorer reaps it only on hover): give
    // the panic containment a best-effort removal for this window. First
    // registration wins, and every install uses the same main-window hwnd.
    // The raw handle travels as a usize so the closure stays Send + Sync.
    let hwnd_raw = hwnd.0 as usize;
    crate::winutil::set_panic_cleanup(Box::new(move || {
        remove_tray_icon(HWND(hwnd_raw as *mut core::ffi::c_void));
    }));
    // Re-adds after an Explorer restart and retries after a failed startup
    // add must restore the live track, not the startup fallback.
    let state_ptr = window_state::<MainWindowState>(hwnd);
    let tip = if state_ptr.is_null() {
        TRAY_TIP_FALLBACK.to_string()
    } else {
        tray_tip_for(unsafe { &*state_ptr }.current.as_ref())
    };
    if !unsafe { Shell_NotifyIconW(NIM_ADD, &tray_data(hwnd, &tip)?) }.as_bool() {
        anyhow::bail!("Shell_NotifyIconW(NIM_ADD) failed");
    }
    if !state_ptr.is_null() {
        unsafe {
            (*state_ptr).last_tray_tip = tip;
        }
    }
    Ok(())
}

/// The `TaskbarCreated` message, registered once. Windows broadcasts it after
/// Explorer (re)starts; the tray icon must be re-added then or it stays gone
/// until the app restarts.
fn taskbar_created_msg() -> u32 {
    *TASKBAR_CREATED_MSG.get_or_init(|| unsafe { RegisterWindowMessageW(PCWSTR(wide("TaskbarCreated").as_ptr())) })
}

static TASKBAR_CREATED_MSG: OnceLock<u32> = OnceLock::new();

/// The main window's stable window class name.
pub(crate) const MAIN_WINDOW_CLASS: &str = "WinGlanceMainWindow";

fn remove_tray_icon(hwnd: HWND) {
    let Ok(data) = tray_data(hwnd, TRAY_TIP_FALLBACK) else {
        return;
    };
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &data);
    }
}

fn tray_data(hwnd: HWND, tip: &str) -> Result<NOTIFYICONDATAW> {
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: tray_icon()?,
        ..Default::default()
    };
    crate::winutil::copy_wide_terminated(&mut data.szTip, tip);
    Ok(data)
}

/// Tray tooltip text for the current activity, capped to what
/// `NOTIFYICONDATAW.szTip` holds.
fn tray_tip_for(current: Option<&CurrentActivity>) -> String {
    match tray_now_playing_line(current) {
        Some(line) => truncate_utf16(&line, TRAY_TIP_MAX_CHARS),
        None => TRAY_TIP_FALLBACK.to_string(),
    }
}

/// The tray menu's two-line track-info card: state + title on the first
/// line, then artist, source/app and duration (reported fields only).
#[derive(Debug, PartialEq, Eq)]
struct TrayMenuCard {
    title: String,
    detail: String,
}

/// Builds the tray-menu track card. `None` when no track title is known, so
/// the menu keeps its usual shape until media appears. `title` and `detail`
/// are plain text (drawn with `DT_NOPREFIX`, so `&` needs no escaping) and
/// each capped independently.
fn tray_menu_card(current: Option<&CurrentActivity>) -> Option<TrayMenuCard> {
    let current = current?;
    let title = single_line(&current.track.title);
    if title.is_empty() {
        return None;
    }
    let state = match current.state {
        PlaybackState::Playing | PlaybackState::NowPlaying => "Playing",
        PlaybackState::Paused => "Paused",
        PlaybackState::Stopped => "Stopped",
    };
    let title = truncate_utf16(&format!("{state}: {title}"), TRAY_MENU_HEADER_MAX_CHARS);
    let artist = single_line(&current.track.artist);
    let source = single_line(&current.track.source_app);
    let duration = current.track.duration_secs.map(crate::events::format_duration_secs);
    let mut detail_parts: Vec<&str> = Vec::new();
    if !artist.is_empty() {
        detail_parts.push(&artist);
    }
    if !source.is_empty() {
        detail_parts.push(&source);
    }
    if let Some(duration) = &duration {
        detail_parts.push(duration);
    }
    let detail = truncate_utf16(&detail_parts.join(" · "), TRAY_MENU_HEADER_MAX_CHARS);
    Some(TrayMenuCard { title, detail })
}

/// How an owner-drawn tray-menu row is painted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrayMenuKind {
    HeaderCard,
    Item,
    Separator,
}

/// Stable per-item payload stored in `MENUITEMINFOW.dwItemData` and read back
/// from `MEASUREITEMSTRUCT.itemData` / `DRAWITEMSTRUCT.itemData` during the
/// modal `TrackPopupMenu` loop. The pointers live in `TrayMenuBuilder`'s boxed
/// list, which outlives the menu handle.
struct TrayMenuEntry {
    kind: TrayMenuKind,
    first: String,
    second: String,
    has_submenu: bool,
}

impl TrayMenuEntry {
    /// Text exposed to the native menu machinery for assistive technology
    /// even though `WM_DRAWITEM` paints the row.
    fn accessible_label(&self) -> String {
        if self.second.is_empty() {
            self.first.clone()
        } else {
            format!("{} — {}", self.first, self.second)
        }
    }
}

/// Logical measurements for the tray menu at the window DPI. Measuring and
/// drawing both read this one struct so line heights, gutters and the card
/// width cap cannot drift apart.
#[derive(Clone, Copy)]
struct TrayMenuMetrics {
    scale: f32,
    item_px: i32,
    item_h: i32,
    item_pad_x: i32,
    check_px: i32,
    check_gutter: i32,
    arrow_gutter: i32,
    card_title_px: i32,
    card_title_h: i32,
    card_detail_px: i32,
    card_detail_h: i32,
    card_pad_x: i32,
    card_pad_v: i32,
    card_gap: i32,
    card_max_text_w: i32,
    separator_h: i32,
}

impl TrayMenuMetrics {
    fn for_window(hwnd: HWND, fonts: &FontProvider) -> Self {
        let scale = unsafe { GetDpiForWindow(hwnd).max(96) } as f32 / 96.0;
        let scaled = |value: f32| (value * scale).round() as i32;
        let item_px = scaled(TRAY_MENU_ITEM_PX).max(1);
        let card_title_px = scaled(TRAY_MENU_CARD_TITLE_PX).max(1);
        let card_detail_px = scaled(TRAY_MENU_CARD_DETAIL_PX).max(1);
        let (_, item_tm) = fonts.font_for(item_px, false);
        let (_, title_tm) = fonts.font_for(card_title_px, true);
        let (_, detail_tm) = fonts.font_for(card_detail_px, false);
        let item_pad_v = scaled(4.0).max(1);
        Self {
            scale,
            item_px,
            item_h: item_tm.max(item_px) + item_pad_v * 2,
            item_pad_x: scaled(10.0).max(2),
            check_px: scaled(13.0).max(1),
            check_gutter: scaled(22.0).max(1),
            arrow_gutter: scaled(20.0).max(1),
            card_title_px,
            card_title_h: title_tm.max(card_title_px),
            card_detail_px,
            card_detail_h: detail_tm.max(card_detail_px),
            card_pad_x: scaled(12.0).max(2),
            card_pad_v: scaled(7.0).max(1),
            card_gap: scaled(2.0).max(1),
            card_max_text_w: scaled(TRAY_MENU_CARD_MAX_TEXT_WIDTH).max(1),
            separator_h: scaled(9.0).max(5),
        }
    }
}

/// RAII wrapper for a popup menu being built; disarmed once the handle is
/// attached to a parent menu, which then owns its destruction.
struct TrayPopupMenu(HMENU);

impl TrayPopupMenu {
    fn new() -> Option<Self> {
        unsafe { CreatePopupMenu() }.ok().map(Self)
    }

    fn handle(&self) -> HMENU {
        self.0
    }

    fn disarm(mut self) {
        self.0 = HMENU::default();
    }
}

impl Drop for TrayPopupMenu {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                let _ = DestroyMenu(self.0);
            }
        }
    }
}

/// Applies the dark (or high-contrast system) background brush to one popup
/// menu and, through `MIM_APPLYTOSUBMENUS`, any of its submenus.
fn apply_tray_menu_info(menu: HMENU, brush: HBRUSH) {
    let info = MENUINFO {
        cbSize: std::mem::size_of::<MENUINFO>() as u32,
        fMask: MIM_BACKGROUND | MIM_APPLYTOSUBMENUS,
        hbrBack: brush,
        ..Default::default()
    };
    if let Err(error) = unsafe { set_menu_info(menu, &info) } {
        debug!("tray menu background brush could not be applied: {error}");
    }
}

/// Boxed so each descriptor keeps a stable address in `dwItemData` while the
/// vector grows; clippy's `vec_box` would otherwise suggest flattening it.
#[allow(clippy::vec_box)]
type TrayMenuEntries = Vec<Box<TrayMenuEntry>>;

/// Builds owner-drawn menu rows and keeps each row's descriptor boxed at a
/// stable address for the lifetime of the menu. Once an insertion fails,
/// `ok` turns false and later rows become no-ops so the caller can destroy the
/// partially built menu.
struct TrayMenuBuilder<'a> {
    entries: &'a mut TrayMenuEntries,
    ok: bool,
}

impl<'a> TrayMenuBuilder<'a> {
    fn new(entries: &'a mut TrayMenuEntries) -> Self {
        Self { entries, ok: true }
    }

    fn push(&mut self, menu: HMENU, id: usize, state: MENU_ITEM_STATE, submenu: Option<HMENU>, entry: TrayMenuEntry) {
        if !self.ok {
            return;
        }
        let mut boxed = Box::new(entry);
        let label = boxed.accessible_label();
        let label_wide = wide(&label);
        let mut mask = MIIM_FTYPE | MIIM_ID | MIIM_STATE | MIIM_DATA;
        if !label.is_empty() {
            mask |= MIIM_STRING;
        }
        if submenu.is_some() {
            mask |= MIIM_SUBMENU;
        }
        let info = MENUITEMINFOW {
            cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
            fMask: mask,
            fType: MFT_OWNERDRAW,
            fState: state,
            wID: id as u32,
            hSubMenu: submenu.unwrap_or_default(),
            dwItemData: (&mut *boxed as *mut TrayMenuEntry) as usize,
            dwTypeData: if label.is_empty() {
                PWSTR::null()
            } else {
                PWSTR(label_wide.as_ptr() as *mut u16)
            },
            ..Default::default()
        };
        let position = unsafe { menu_item_count(menu) }.max(0) as u32;
        if let Err(error) = unsafe { insert_menu_item(menu, position, &info) } {
            debug!("tray menu item insertion failed: {error}");
            self.ok = false;
            return;
        }
        self.entries.push(boxed);
    }

    fn item(&mut self, menu: HMENU, id: usize, checked: bool, label: impl Into<String>) {
        self.push(
            menu,
            id,
            if checked { MFS_CHECKED } else { MFS_ENABLED },
            None,
            TrayMenuEntry {
                kind: TrayMenuKind::Item,
                first: label.into(),
                second: String::new(),
                has_submenu: false,
            },
        );
    }

    fn disabled(&mut self, menu: HMENU, label: impl Into<String>) {
        self.push(
            menu,
            0,
            MFS_DISABLED,
            None,
            TrayMenuEntry {
                kind: TrayMenuKind::Item,
                first: label.into(),
                second: String::new(),
                has_submenu: false,
            },
        );
    }

    fn separator(&mut self, menu: HMENU) {
        self.push(
            menu,
            0,
            MFS_DISABLED,
            None,
            TrayMenuEntry {
                kind: TrayMenuKind::Separator,
                first: String::new(),
                second: String::new(),
                has_submenu: false,
            },
        );
    }

    fn header_card(&mut self, menu: HMENU, card: &TrayMenuCard) {
        self.push(
            menu,
            0,
            MFS_DISABLED,
            None,
            TrayMenuEntry {
                kind: TrayMenuKind::HeaderCard,
                first: card.title.clone(),
                second: card.detail.clone(),
                has_submenu: false,
            },
        );
    }

    fn attach_submenu(&mut self, menu: HMENU, label: &str, submenu: TrayPopupMenu) {
        if !self.ok {
            return;
        }
        let submenu_handle = submenu.handle();
        self.push(
            menu,
            0,
            MFS_ENABLED,
            Some(submenu_handle),
            TrayMenuEntry {
                kind: TrayMenuKind::Item,
                first: label.to_string(),
                second: String::new(),
                has_submenu: true,
            },
        );
        if self.ok {
            submenu.disarm();
        }
    }
}

/// Shared "state: title — artist" line for the tooltip and menu header.
/// State comes first because truncation drops the tail.
fn tray_now_playing_line(current: Option<&CurrentActivity>) -> Option<String> {
    let current = current?;
    let title = single_line(&current.track.title);
    if title.is_empty() {
        return None;
    }
    let state = match current.state {
        PlaybackState::Playing | PlaybackState::NowPlaying => "Playing",
        PlaybackState::Paused => "Paused",
        PlaybackState::Stopped => "Stopped",
    };
    let artist = single_line(&current.track.artist);
    Some(if artist.is_empty() {
        format!("{state}: {title}")
    } else {
        format!("{state}: {title} — {artist}")
    })
}

/// Collapses a multi-line value into one line and trims the ends. A title
/// can carry control characters from its source; a tooltip or menu entry
/// must stay single-line.
fn single_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

/// Caps `text` at `max_units` UTF-16 units (the unit `szTip` is measured in)
/// and appends an ellipsis when something was dropped. Counting UTF-16 units
/// avoids splitting a surrogate pair, which a later fixed-width copy would
/// otherwise cut in half.
fn truncate_utf16(text: &str, max_units: usize) -> String {
    if text.encode_utf16().count() <= max_units {
        return text.to_string();
    }
    if max_units == 0 {
        return String::new();
    }
    let mut truncated = String::new();
    let mut units = 0;
    for c in text.chars() {
        let len = c.len_utf16();
        if units + len > max_units - 1 {
            break;
        }
        truncated.push(c);
        units += len;
    }
    truncated.push('…');
    truncated
}

/// Shows a one-shot balloon note on the tray icon (NIF_INFO), with the given
/// info flag (error vs informational). Used for the permanent SMTC worker
/// failure and the one-shot budget-drop warning: both are visible even while
/// the tracking window is hidden (start in tray).
fn show_tray_note(hwnd: HWND, title: &str, text: &str, flags: NOTIFY_ICON_INFOTIP_FLAGS) {
    // Best-effort by design (see below): a missing icon skips the balloon.
    let Ok(mut data) = tray_data(hwnd, TRAY_TIP_FALLBACK) else {
        return;
    };
    // Only the balloon fields change: keeping NIF_TIP in `uFlags` would also
    // rewrite the tooltip back to the fallback whenever a note is shown.
    data.uFlags = NIF_INFO;
    data.dwInfoFlags = flags;
    // NUL-terminate explicitly via the shared helper (`copy_wide_terminated`
    // caps at len-1 and writes the terminator), so a truncated title/text
    // never leaves the fixed-size array unterminated — `Shell_NotifyIconW`
    // must never read past the buffer.
    crate::winutil::copy_wide_terminated(&mut data.szInfoTitle, title);
    crate::winutil::copy_wide_terminated(&mut data.szInfo, text);
    unsafe {
        if Shell_NotifyIconW(NIM_MODIFY, &data).0 == 0 {
            // The balloon is best-effort (the tray icon may be gone or the
            // notification area unavailable); the history row remains the
            // reliable fallback, and this log makes a failed update
            // diagnosable instead of silent.
            warn!("tray note failed (NIM_MODIFY)");
        }
    }
}

/// Pure mapping from a tray-menu command id to the same Settings row/action
/// the pane click path executes, so tray-originated changes run the shared
/// validation, repaint and UIA notification tail. Open and Quit are tray-only
/// commands and map to None; the menu handler keeps them separate.
fn tray_setting_action(command: usize, display_count: usize) -> Option<(SettingId, SettingAction)> {
    match command {
        MENU_PREVIEW_NOTIFY_ID => Some((SettingId::ShowSample, SettingAction::ShowSample)),
        MENU_NOTIFY_ID => Some((SettingId::Notifications, SettingAction::ToggleNotifications)),
        MENU_AUTOSTART_ID => Some((SettingId::StartOnLogin, SettingAction::ToggleStartOnLogin)),
        MENU_CLOSE_TRAY_ID => Some((SettingId::CloseToTray, SettingAction::ToggleCloseToTray)),
        MENU_DURATION_2S => Some((SettingId::Duration, SettingAction::SetDuration(2000))),
        MENU_DURATION_3S => Some((SettingId::Duration, SettingAction::SetDuration(3000))),
        MENU_DURATION_5S => Some((SettingId::Duration, SettingAction::SetDuration(5000))),
        MENU_DURATION_10S => Some((SettingId::Duration, SettingAction::SetDuration(10000))),
        MENU_DURATION_CUSTOM => Some((SettingId::Duration, SettingAction::CustomDuration)),
        MENU_MONITOR_ACTIVE => Some((SettingId::Monitor, SettingAction::SetMonitor(MonitorMode::ActiveWindow))),
        MENU_MONITOR_PRIMARY => Some((SettingId::Monitor, SettingAction::SetMonitor(MonitorMode::Primary))),
        MENU_LAYOUT_EXPANDED => Some((SettingId::Layout, SettingAction::SetLayout(LayoutMode::Expanded))),
        MENU_LAYOUT_COMPACT => Some((SettingId::Layout, SettingAction::SetLayout(LayoutMode::Compact))),
        MENU_LAYOUT_AUTO => Some((SettingId::Layout, SettingAction::SetLayout(LayoutMode::Auto))),
        MENU_LAYOUT_PERSISTENT_COMPACT => Some((
            SettingId::Layout,
            SettingAction::SetLayout(LayoutMode::PersistentCompact),
        )),
        _ if command >= MENU_MONITOR_DISPLAY_BASE
            && command < MENU_MONITOR_DISPLAY_BASE.saturating_add(display_count) =>
        {
            Some((
                SettingId::Monitor,
                SettingAction::SetMonitor(MonitorMode::Index((command - MENU_MONITOR_DISPLAY_BASE) as u32)),
            ))
        }
        _ => None,
    }
}

fn show_tray_menu(hwnd: HWND) {
    debug!("tray menu opened");
    // Modal-borrow discipline: the menu is built from an immutable read whose borrow
    // ends before the TrackPopupMenu modal loop — messages dispatched inside
    // the loop re-enter the wndproc and take the window state themselves, so
    // this frame must never hold a competing borrow across a modal scope.
    // The dispatch after the loop re-fetches the pointer for the same
    // reason.
    let state_ptr = window_state::<MainWindowState>(hwnd);
    if state_ptr.is_null() {
        return;
    }
    let state = unsafe { &*state_ptr };
    let colors = state.settings_colors;
    let hc = colors.high_contrast;
    let menu_rgb = if hc { sys_color_rgba(COLOR_MENU) } else { colors.surface };
    let menu_brush = OwnedBrush::new(unsafe { CreateSolidBrush(colorref(menu_rgb[0], menu_rgb[1], menu_rgb[2])) });
    if menu_brush.get().0.is_null() {
        return;
    }
    let mut entries: TrayMenuEntries = Vec::new();
    let Some(menu) = TrayPopupMenu::new() else {
        return;
    };
    apply_tray_menu_info(menu.handle(), menu_brush.get());
    let mut builder = TrayMenuBuilder::new(&mut entries);
    if let Some(card) = tray_menu_card(state.current.as_ref()) {
        // A disabled, greyed entry: it reports the current track but is not a
        // command, so it carries no menu id.
        builder.header_card(menu.handle(), &card);
        builder.separator(menu.handle());
    }
    builder.item(menu.handle(), MENU_OPEN_ID, false, "Open WinGlance");
    builder.item(menu.handle(), MENU_PREVIEW_NOTIFY_ID, false, "Preview track pill");
    builder.separator(menu.handle());
    builder.item(
        menu.handle(),
        MENU_NOTIFY_ID,
        state.cfg().behavior.notifications_enabled,
        "Toggle track pills",
    );
    builder.item(
        menu.handle(),
        MENU_AUTOSTART_ID,
        state.cfg().behavior.start_on_login,
        "Start with Windows",
    );
    builder.item(
        menu.handle(),
        MENU_CLOSE_TRAY_ID,
        state.cfg().behavior.close_to_tray,
        "Close window to tray",
    );
    builder.separator(menu.handle());
    // Monitor submenu: which display the pill is placed on. The display
    // entries mirror the current enumeration (Display 1 is index 0), so the
    // checkmarks line up with what the overlay resolves at placement.
    let Some(monitor_menu) = TrayPopupMenu::new() else {
        return;
    };
    apply_tray_menu_info(monitor_menu.handle(), menu_brush.get());
    // Snapshot the configured mode (Copy type) so the read guard is
    // released before the TrackPopupMenu loop below, which calls
    // mutate_config on selection.
    let monitor_mode = state.cfg().overlay.monitor;
    let displays = enumerate_displays_cached();
    builder.item(
        monitor_menu.handle(),
        MENU_MONITOR_ACTIVE,
        monitor_mode == MonitorMode::ActiveWindow,
        "Active window",
    );
    builder.item(
        monitor_menu.handle(),
        MENU_MONITOR_PRIMARY,
        monitor_mode == MonitorMode::Primary,
        "Primary",
    );
    if !displays.is_empty() {
        builder.separator(monitor_menu.handle());
        for (i, display) in displays.iter().enumerate() {
            let label = if display.primary {
                format!("Display {} (primary)", i + 1)
            } else {
                format!("Display {}", i + 1)
            };
            builder.item(
                monitor_menu.handle(),
                MENU_MONITOR_DISPLAY_BASE + i,
                monitor_mode == MonitorMode::Index(i as u32),
                label,
            );
        }
    }
    builder.attach_submenu(menu.handle(), "Monitor", monitor_menu);
    if !builder.ok {
        return;
    }
    builder.separator(menu.handle());
    // Duration submenu
    let Some(duration_menu) = TrayPopupMenu::new() else {
        return;
    };
    apply_tray_menu_info(duration_menu.handle(), menu_brush.get());
    let current_ms = state.cfg().overlay.duration_ms;
    let presets: [(u64, usize, &str); 4] = [
        (2, MENU_DURATION_2S, "2 seconds"),
        (3, MENU_DURATION_3S, "3 seconds"),
        (5, MENU_DURATION_5S, "5 seconds"),
        (10, MENU_DURATION_10S, "10 seconds"),
    ];
    // Preset membership compares milliseconds exactly: a 2999 ms custom
    // value must not light up the "2 seconds" checkmark.
    let is_preset = presets.iter().any(|(s, _, _)| current_ms == s * 1000);
    for (secs, id, label) in presets {
        builder.item(duration_menu.handle(), id, current_ms == secs * 1000, label);
    }
    // Always-available custom duration: plain "Custom" when a preset is
    // active, checked "Custom (Xs)" when the value is outside the presets.
    // Both open the input dialog.
    let custom_label = if is_preset {
        "Custom".to_string()
    } else {
        format!("Custom ({})", format_duration_label(current_ms))
    };
    builder.item(duration_menu.handle(), MENU_DURATION_CUSTOM, !is_preset, custom_label);
    // Truth about what the pill actually applies: while
    // `respect_system_message_duration` is on, the effective duration is
    // the larger of the chosen value and the system message-duration
    // preference, so the menu can check "2 seconds" while the pill stays
    // up for 5. A grayed info line surfaces the effective value when it
    // differs, so the presets never read as silently broken.
    {
        let cfg = state.cfg();
        if cfg.overlay.respect_system_message_duration {
            let effective = crate::config::effective_display_duration(
                cfg.overlay.duration_ms,
                crate::winutil::system_preferences().message_duration_ms,
                true,
            );
            if effective > cfg.overlay.duration_ms {
                let label = format!("Currently applied: {} (system)", format_duration_label(effective));
                builder.disabled(duration_menu.handle(), label);
            }
        }
    }
    builder.attach_submenu(menu.handle(), "Duration", duration_menu);
    if !builder.ok {
        return;
    }
    builder.separator(menu.handle());
    // Layout submenu: which pill layout is used. The current mode carries
    // the checkmark; Auto additionally resolves per-foreground at runtime.
    let Some(layout_menu) = TrayPopupMenu::new() else {
        return;
    };
    apply_tray_menu_info(layout_menu.handle(), menu_brush.get());
    let layout_mode = state.cfg().overlay.layout;
    builder.item(
        layout_menu.handle(),
        MENU_LAYOUT_EXPANDED,
        layout_mode == LayoutMode::Expanded,
        "Expanded",
    );
    builder.item(
        layout_menu.handle(),
        MENU_LAYOUT_COMPACT,
        layout_mode == LayoutMode::Compact,
        "Compact",
    );
    builder.item(
        layout_menu.handle(),
        MENU_LAYOUT_AUTO,
        layout_mode == LayoutMode::Auto,
        "Auto",
    );
    builder.item(
        layout_menu.handle(),
        MENU_LAYOUT_PERSISTENT_COMPACT,
        layout_mode == LayoutMode::PersistentCompact,
        "Persistent Compact",
    );
    builder.attach_submenu(menu.handle(), "Layout", layout_menu);
    if !builder.ok {
        return;
    }
    builder.separator(menu.handle());
    builder.item(menu.handle(), MENU_QUIT_ID, false, "Quit");
    if !builder.ok {
        return;
    }

    unsafe {
        let mut point = POINT::default();
        if GetCursorPos(&mut point).is_ok() {
            // The owner must be the foreground window before TrackPopupMenu,
            // or the menu will not disappear when the user clicks away from
            // it or presses Esc (documented Shell_NotifyIcon requirement).
            let _ = SetForegroundWindow(hwnd);
            let command = track_popup_menu(
                menu.handle(),
                TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
                point.x,
                point.y,
                0,
                hwnd,
                None,
            ) as usize;
            // Re-fetch the state after the modal loop: dispatched messages
            // may have mutated — or, on shutdown, destroyed — the window
            // state while the loop ran; the dispatch below must operate on
            // the current one (the build-phase borrow above ended before
            // the loop).
            let live_ptr = window_state::<MainWindowState>(hwnd);
            if live_ptr.is_null() {
                let _ = post_message(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
                return;
            }
            match command {
                MENU_OPEN_ID => {
                    let state = &mut *live_ptr;
                    state.show_window();
                }
                MENU_QUIT_ID => {
                    info!("quit requested from the tray menu");
                    // Close an open modal child first (the custom-duration
                    // dialog): its modal loop must drain over a live owner
                    // instead of running on after the owner is destroyed
                    // underneath it. Modeless owned popups (the pickers,
                    // the positioner) are destroyed with their owner by the
                    // OS and need no help.
                    crate::duration_dialog::close_if_open();
                    let _ = DestroyWindow(hwnd);
                }
                _ => {
                    if let Some((id, action)) = tray_setting_action(command, displays.len()) {
                        // Route through the Settings executor so tray toggles
                        // and choices raise the same UIA events and invalidate
                        // the same controls as a click in the pane. Only the
                        // menu dismissal below stays tray-specific. Resolve
                        // the row through a short shared borrow: the executor
                        // re-fetches the state and may run a modal dialog.
                        let row = settings_row_bounds(&*live_ptr, hwnd, id);
                        if let Some((row_index, rect)) = row {
                            let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
                            perform_setting_action(hwnd, id, row_index, &rect, action, scale);
                        } else {
                            warn!(
                                "tray setting action {} skipped: its Settings row is not laid out",
                                setting_label(id)
                            );
                        }
                    }
                }
            }
        }
        // After the modal menu loop, flush the queue with a no-op message so
        // the popup fully tears down when it was dismissed by clicking away.
        let _ = post_message(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
    }
}

/// The number of equal segments a settings row's control is split into for its
/// segmented controls. Must stay in lockstep with `settings_focus_targets` and
/// the row's click handler.
fn setting_segment_count(id: SettingId) -> usize {
    match id {
        SettingId::Duration => 5,
        SettingId::Layout => 4,
        _ => 1,
    }
}

/// The exact interaction rectangle (client coordinates) of a settings
/// sub-control inside its row's `rect`, from the same geometry the paint and
/// mouse hit-test use (`segment_rects`, `halve`, `position_parts`, or the
/// control split). `None` when the layout has no such sub-control (a stale or
/// foreign encoded tag). Single geometry source for keyboard focus, the focus
/// outline, the click point, and the UIA bounds — the four must never drift
/// apart.
fn setting_sub_rect(id: SettingId, sub: SettingSub, rect: &RECT, scale: f32) -> Option<RECT> {
    let control = row_split(rect, scale).control;
    match sub {
        SettingSub::None => Some(control),
        SettingSub::Seg(i) => segment_rects(&control, setting_segment_count(id), (4.0 * scale) as i32)
            .get(i)
            .copied(),
        SettingSub::Anchor(i) => position_parts(rect, scale).anchors.get(i).copied(),
        SettingSub::Reset => Some(position_parts(rect, scale).reset),
        SettingSub::Adjust => Some(position_parts(rect, scale).adjust),
        SettingSub::Open | SettingSub::OpenConfig => Some(halve(&control, (4.0 * scale) as i32).0),
        SettingSub::Copy | SettingSub::ReloadConfig => Some(halve(&control, (4.0 * scale) as i32).1),
    }
}

/// The point inside a settings row's `rect` that activates `sub` — the center
/// of the exact interaction rectangle (`setting_sub_rect`), so the UIA
/// activation path clicks the same geometry the provider enumerates. `None`
/// when the layout has no such sub-control (a stale or foreign encoded tag).
fn setting_sub_click_point(id: SettingId, sub: SettingSub, rect: &RECT, scale: f32) -> Option<(i32, i32)> {
    setting_sub_rect(id, sub, rect, scale).map(|r| ((r.left + r.right) / 2, (r.top + r.bottom) / 2))
}

/// Semantic action produced by the pure Settings hit-test. Geometry is
/// resolved before any config/Win32 work begins, so the executor below is a
/// narrow impure shell rather than a second hit-test state machine.
#[derive(Clone, Copy, Debug, PartialEq)]
enum SettingAction {
    ToggleNotifications,
    ToggleStartOnLogin,
    ToggleCloseToTray,
    ToggleMetrolistCoverFallback,
    SetDuration(u64),
    CustomDuration,
    ToggleRespectSystemDuration,
    SetLayout(LayoutMode),
    ToggleDismissOnHover,
    ToggleExpandCompactOnHover,
    ToggleHideForAutoCompactSources,
    ToggleExcludeFromCapture,
    ToggleClickThrough,
    ToggleFadePersistentPill,
    ToggleGlassEffect,
    CycleGlassBlur,
    CycleGlassOpacity,
    ShowGlassGuide,
    ToggleSeparateCompact,
    SetCompactAnchor(VerticalPosition, HorizontalPosition),
    ResetCompactPosition,
    AdjustCompactPosition,
    OpenAutoCompactApps,
    OpenPinnedSource,
    SetAnchor(VerticalPosition, HorizontalPosition),
    ResetPosition,
    AdjustPosition,
    ShowSample,
    CycleMonitor,
    SetMonitor(MonitorMode),
    OpenLogs,
    CopyLogs,
    OpenConfig,
    Restart,
    OpenAllowedApps,
}

fn anchor_for_index(index: usize) -> (VerticalPosition, HorizontalPosition) {
    match index {
        0 => (VerticalPosition::Top, HorizontalPosition::Left),
        1 => (VerticalPosition::Top, HorizontalPosition::Center),
        2 => (VerticalPosition::Top, HorizontalPosition::Right),
        3 => (VerticalPosition::Bottom, HorizontalPosition::Left),
        4 => (VerticalPosition::Bottom, HorizontalPosition::Center),
        _ => (VerticalPosition::Bottom, HorizontalPosition::Right),
    }
}

/// Pure row-local hit test: translates one settings row + point into a
/// descriptive action. It does not read config, touch Win32, persist, or open
/// a modal. Mouse and UIA activation both reuse this exact mapping.
fn setting_action_at(id: SettingId, rect: &RECT, x: i32, y: i32, scale: f32) -> Option<SettingAction> {
    let control = row_split(rect, scale).control;
    match id {
        SettingId::Notifications => Some(SettingAction::ToggleNotifications),
        SettingId::StartOnLogin => Some(SettingAction::ToggleStartOnLogin),
        SettingId::CloseToTray => Some(SettingAction::ToggleCloseToTray),
        SettingId::MetrolistCoverFallback => Some(SettingAction::ToggleMetrolistCoverFallback),
        SettingId::Duration => {
            let segments = segment_rects(&control, 5, (4.0 * scale) as i32);
            let index = segments.iter().position(|s| x >= s.left && x < s.right)?;
            match index {
                0 => Some(SettingAction::SetDuration(2000)),
                1 => Some(SettingAction::SetDuration(3000)),
                2 => Some(SettingAction::SetDuration(5000)),
                3 => Some(SettingAction::SetDuration(10000)),
                _ => Some(SettingAction::CustomDuration),
            }
        }
        SettingId::RespectSystemDuration => Some(SettingAction::ToggleRespectSystemDuration),
        SettingId::Layout => {
            let segments = segment_rects(&control, 4, (4.0 * scale) as i32);
            let index = segments.iter().position(|s| x >= s.left && x < s.right)?;
            let mode = [
                LayoutMode::Expanded,
                LayoutMode::Compact,
                LayoutMode::Auto,
                LayoutMode::PersistentCompact,
            ][index];
            Some(SettingAction::SetLayout(mode))
        }
        SettingId::DismissOnHover => Some(SettingAction::ToggleDismissOnHover),
        SettingId::ExpandCompactOnHover => Some(SettingAction::ToggleExpandCompactOnHover),
        SettingId::HideForAutoCompactSources => Some(SettingAction::ToggleHideForAutoCompactSources),
        SettingId::ExcludeFromCapture => Some(SettingAction::ToggleExcludeFromCapture),
        SettingId::ClickThrough => Some(SettingAction::ToggleClickThrough),
        SettingId::FadePersistentPill
        | SettingId::GlassEffect
        | SettingId::GlassBlur
        | SettingId::GlassOpacity
        | SettingId::GlassGuide => Some(visual_setting_action(id)),
        SettingId::SeparateCompact => Some(SettingAction::ToggleSeparateCompact),
        SettingId::CompactPosition | SettingId::Position => {
            let parts = position_parts(rect, scale);
            let compact = id == SettingId::CompactPosition;
            if let Some(index) = parts
                .anchors
                .iter()
                .position(|a| x >= a.left && x < a.right && y >= a.top && y < a.bottom)
            {
                let (vertical, horizontal) = anchor_for_index(index);
                return Some(if compact {
                    SettingAction::SetCompactAnchor(vertical, horizontal)
                } else {
                    SettingAction::SetAnchor(vertical, horizontal)
                });
            }
            if x >= parts.reset.left && x < parts.reset.right && y >= parts.reset.top && y < parts.reset.bottom {
                return Some(if compact {
                    SettingAction::ResetCompactPosition
                } else {
                    SettingAction::ResetPosition
                });
            }
            if x >= parts.adjust.left && x < parts.adjust.right && y >= parts.adjust.top && y < parts.adjust.bottom {
                return Some(if compact {
                    SettingAction::AdjustCompactPosition
                } else {
                    SettingAction::AdjustPosition
                });
            }
            None
        }
        SettingId::AutoCompactApps => Some(SettingAction::OpenAutoCompactApps),
        SettingId::PinnedSource => Some(SettingAction::OpenPinnedSource),
        SettingId::ShowSample => Some(SettingAction::ShowSample),
        SettingId::Monitor => Some(SettingAction::CycleMonitor),
        SettingId::CopyLogs => {
            let (open, copy) = halve(&control, (4.0 * scale) as i32);
            if x >= open.left && x < open.right {
                Some(SettingAction::OpenLogs)
            } else if x >= copy.left && x < copy.right {
                Some(SettingAction::CopyLogs)
            } else {
                None
            }
        }
        SettingId::OpenConfig => {
            let (open, restart) = halve(&control, (4.0 * scale) as i32);
            if x >= open.left && x < open.right {
                Some(SettingAction::OpenConfig)
            } else if x >= restart.left && x < restart.right {
                Some(SettingAction::Restart)
            } else {
                None
            }
        }
        SettingId::AllowedApps => Some(SettingAction::OpenAllowedApps),
    }
}

const GLASS_BLUR_PRESETS: [u8; 6] = [32, 24, 20, 16, 12, 8];
const GLASS_OPACITY_PRESETS: [u8; 6] = [30, 20, 14, 10, 5, 0];

fn next_tuning_preset(current: u8, presets: &[u8]) -> u8 {
    if let Some(index) = presets.iter().position(|value| *value == current) {
        presets[(index + 1) % presets.len()]
    } else {
        presets
            .iter()
            .copied()
            .find(|value| *value < current)
            .unwrap_or(presets[0])
    }
}

#[derive(Clone, Copy)]
struct VisualSettingRowValues {
    fade_persistent_pill: bool,
    glass_effect: bool,
    glass_blur_amount: u8,
    glass_opacity_percent: u8,
    accent: [u8; 4],
    faint: [u8; 4],
    muted: [u8; 4],
}

fn visual_setting_row(id: SettingId, values: VisualSettingRowValues) -> (&'static str, String, [u8; 4]) {
    let VisualSettingRowValues {
        fade_persistent_pill,
        glass_effect,
        glass_blur_amount,
        glass_opacity_percent,
        accent,
        faint,
        muted,
    } = values;
    match id {
        SettingId::GlassEffect => (
            "Windows 11 glass effect",
            if glass_effect { "ON" } else { "OFF" }.to_string(),
            if glass_effect { accent } else { faint },
        ),
        SettingId::GlassBlur => ("Glass blur (click to cycle)", format!("{glass_blur_amount} px"), muted),
        SettingId::GlassOpacity => (
            "Glass opacity (click to cycle)",
            format!("{glass_opacity_percent}%"),
            muted,
        ),
        SettingId::GlassGuide => ("Glass tuning guide", "Open guide".to_string(), muted),
        _ => (
            "Fade Persistent Compact Pill after duration",
            if fade_persistent_pill { "Yes" } else { "No" }.to_string(),
            if fade_persistent_pill { accent } else { faint },
        ),
    }
}

fn visual_setting_action(id: SettingId) -> SettingAction {
    match id {
        SettingId::GlassEffect => SettingAction::ToggleGlassEffect,
        SettingId::GlassBlur => SettingAction::CycleGlassBlur,
        SettingId::GlassOpacity => SettingAction::CycleGlassOpacity,
        SettingId::GlassGuide => SettingAction::ShowGlassGuide,
        _ => SettingAction::ToggleFadePersistentPill,
    }
}

fn visual_setting_label(id: SettingId) -> &'static str {
    match id {
        SettingId::GlassEffect => "Windows 11 glass effect",
        SettingId::GlassBlur => "Glass blur (click to cycle)",
        SettingId::GlassOpacity => "Glass opacity (click to cycle)",
        SettingId::GlassGuide => "Glass tuning guide",
        _ => "Fade Persistent Compact Pill after duration",
    }
}

fn visual_setting_value(id: SettingId, cfg: &Config) -> String {
    match id {
        SettingId::GlassEffect => on_off(cfg.overlay.glass_effect),
        SettingId::GlassBlur => format!("{} px", cfg.overlay.glass_blur_amount),
        SettingId::GlassOpacity => format!("{}%", cfg.overlay.glass_opacity_percent),
        SettingId::GlassGuide => "Open guide".into(),
        _ if cfg.overlay.fade_persistent_pill => "Yes".into(),
        _ => "No".into(),
    }
}

fn perform_visual_setting(hwnd: HWND, state: &mut MainWindowState, action: SettingAction) {
    match action {
        SettingAction::ToggleGlassEffect => {
            let new_value = !state.cfg().overlay.glass_effect;
            state.mutate_config(|cfg| cfg.overlay.glass_effect = new_value);
            set_glass_effect(state.overlay_hwnd, new_value);
            info!("glass effect set: {new_value}");
        }
        SettingAction::CycleGlassBlur => {
            let opacity = state.cfg().overlay.glass_opacity_percent;
            let next = next_tuning_preset(state.cfg().overlay.glass_blur_amount, &GLASS_BLUR_PRESETS);
            state.mutate_config(|cfg| cfg.overlay.glass_blur_amount = next);
            set_glass_tuning(state.overlay_hwnd, next, opacity);
            info!("glass blur tuning set: {next} px");
        }
        SettingAction::CycleGlassOpacity => {
            let blur = state.cfg().overlay.glass_blur_amount;
            let next = next_tuning_preset(state.cfg().overlay.glass_opacity_percent, &GLASS_OPACITY_PRESETS);
            state.mutate_config(|cfg| cfg.overlay.glass_opacity_percent = next);
            set_glass_tuning(state.overlay_hwnd, blur, next);
            info!("glass opacity tuning set: {next}%");
        }
        SettingAction::ShowGlassGuide => show_glass_tuning_guide(hwnd),
        _ => {
            let new_value = !state.cfg().overlay.fade_persistent_pill;
            state.mutate_config(|cfg| cfg.overlay.fade_persistent_pill = new_value);
            set_fade_persistent_pill(state.overlay_hwnd, new_value);
            info!("fade persistent pill set: {new_value}");
        }
    }
}

/// Pure Settings-pane hit test shared by the mouse path. Row indexing counts
/// only interactive rows, matching UIA runtime ids and focus targets.
fn hit_test_settings(
    items: &[SettingsItem],
    x: i32,
    y: i32,
    scale: f32,
) -> Option<(SettingId, usize, RECT, SettingAction)> {
    let mut row_index = 0usize;
    for item in items {
        if let SettingsItem::Row { id, rect } = item {
            if y >= rect.top && y < rect.bottom {
                let action = setting_action_at(*id, rect, x, y, scale)?;
                return Some((*id, row_index, *rect, action));
            }
            row_index += 1;
        }
    }
    None
}

fn show_glass_tuning_guide(hwnd: HWND) {
    let body = wide(
        "Recommended glass presets (blur / opacity)\n\n\
         Balanced glass — 16 px / 10%  [default]\n\
         Cleaner / more transparent — 12 px / 5%\n\
         Soft premium glass — 20 px / 10%\n\
         Very subtle tint — 16 px / 5%\n\
         Frosted look — 20 px / 14%\n\
         Ultra-light glass — 8 px / 5%\n\
         Blur-forward, almost no tint — 24 px / 5%\n\
         Near-clear baseline — 12 px / 0%\n\n\
         Use Glass blur and Glass opacity in Settings to customize further.",
    );
    let title = wide("WinGlance glass tuning guide");
    unsafe {
        let _ = MessageBoxW(
            Some(hwnd),
            PCWSTR(body.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

/// Executes a pre-resolved Settings action. Persistence, Win32 calls, worker
/// control and restart stay here; geometry and action selection stay pure.
fn perform_setting_action(hwnd: HWND, id: SettingId, row_index: usize, rect: &RECT, action: SettingAction, scale: f32) {
    let state_ptr = window_state::<MainWindowState>(hwnd);
    if state_ptr.is_null() {
        return;
    }
    let state = unsafe { &mut *state_ptr };
    let control_rect = row_split(rect, scale).control;
    let toggle_before = setting_toggle_on(id, &state.cfg());
    let before_name = setting_row_name(id, &state.cfg());
    match action {
        SettingAction::ToggleNotifications => {
            let new_value = !state.cfg().behavior.notifications_enabled;
            if unsafe { post_message(state.overlay_hwnd, TOGGLE_MSG, WPARAM(0), LPARAM(0)) }.is_err() {
                error!("posting the track pills toggle to the overlay failed");
            } else {
                state.mutate_config(|cfg| cfg.behavior.notifications_enabled = new_value);
                push_control(
                    &state.control_mailbox,
                    &state.control_tx,
                    ControlCommand::SetNotificationsEnabled(new_value),
                );
            }
            state.invalidate();
        }
        SettingAction::ToggleStartOnLogin => {
            let new_value = !state.cfg().behavior.start_on_login;
            state.toggle_autostart(new_value);
            state.invalidate();
        }
        SettingAction::ToggleCloseToTray => {
            let new_value = !state.cfg().behavior.close_to_tray;
            state.mutate_config(|cfg| cfg.behavior.close_to_tray = new_value);
            info!("close to tray {}", if new_value { "enabled" } else { "disabled" });
            state.invalidate();
        }
        SettingAction::ToggleMetrolistCoverFallback => {
            let new_value = !state.cfg().behavior.metrolist_cover_fallback;
            state.mutate_config(|cfg| cfg.behavior.metrolist_cover_fallback = new_value);
            push_control(
                &state.control_mailbox,
                &state.control_tx,
                ControlCommand::SetMetrolistCoverFallback(new_value),
            );
            info!(
                "Metrolist cover fallback {}",
                if new_value { "enabled" } else { "disabled" }
            );
            state.invalidate();
        }
        SettingAction::SetDuration(duration) => {
            state.mutate_config(|cfg| cfg.overlay.duration_ms = duration);
            state.push_effective_duration();
            state.invalidate();
        }
        SettingAction::CustomDuration => {
            let current_ms = state.cfg().overlay.duration_ms;
            let chosen = crate::duration_dialog::show_duration_dialog(hwnd, current_ms);
            let state_ptr = window_state::<MainWindowState>(hwnd);
            if !state_ptr.is_null() {
                let state = unsafe { &mut *state_ptr };
                if let Some(duration) = chosen {
                    state.mutate_config(|cfg| cfg.overlay.duration_ms = duration);
                    state.push_effective_duration();
                    info!("custom overlay duration set to {duration} ms");
                }
                state.invalidate();
                raise_settings_name_changed(hwnd, row_index, &before_name, &setting_row_name(id, &state.cfg()));
            }
            return;
        }
        SettingAction::ToggleRespectSystemDuration => {
            let new_value = !state.cfg().overlay.respect_system_message_duration;
            state.mutate_config(|cfg| cfg.overlay.respect_system_message_duration = new_value);
            state.push_effective_duration();
            info!("respect system message duration set: {new_value}");
            state.invalidate();
        }
        SettingAction::SetLayout(mode) => {
            state.mutate_config(|cfg| cfg.overlay.layout = mode);
            set_layout(state.overlay_hwnd, mode);
            info!("layout mode set: {mode:?}");
            state.invalidate();
        }
        SettingAction::ToggleDismissOnHover => {
            let new_value = !state.cfg().overlay.dismiss_on_hover;
            state.mutate_config(|cfg| cfg.overlay.dismiss_on_hover = new_value);
            set_dismiss_on_hover(state.overlay_hwnd, new_value);
            info!("dismiss on hover set: {new_value}");
            state.invalidate();
        }
        SettingAction::ToggleExpandCompactOnHover => {
            let new_value = !state.cfg().overlay.expand_compact_on_hover;
            state.mutate_config(|cfg| cfg.overlay.expand_compact_on_hover = new_value);
            set_expand_compact_on_hover(state.overlay_hwnd, new_value);
            info!("expand compact on hover set: {new_value}");
            state.invalidate();
        }
        SettingAction::ToggleHideForAutoCompactSources => {
            let new_value = !state.cfg().behavior.hide_for_auto_compact_sources;
            state.mutate_config(|cfg| cfg.behavior.hide_for_auto_compact_sources = new_value);
            set_hide_for_auto_compact_sources(state.overlay_hwnd, new_value);
            info!("hide for auto compact sources set: {new_value}");
            state.invalidate();
        }
        SettingAction::ToggleExcludeFromCapture => {
            let new_value = !state.cfg().overlay.exclude_from_capture;
            state.mutate_config(|cfg| cfg.overlay.exclude_from_capture = new_value);
            set_capture_exclusion(state.overlay_hwnd, new_value);
            info!("exclude from screen capture set: {new_value}");
            state.invalidate();
        }
        SettingAction::ToggleClickThrough => {
            let new_value = !state.cfg().overlay.click_through;
            state.mutate_config(|cfg| cfg.overlay.click_through = new_value);
            set_click_through(state.overlay_hwnd, new_value);
            info!("click through set: {new_value}");
            state.invalidate();
        }
        action @ (SettingAction::ToggleGlassEffect
        | SettingAction::ToggleFadePersistentPill
        | SettingAction::CycleGlassBlur
        | SettingAction::CycleGlassOpacity
        | SettingAction::ShowGlassGuide) => {
            perform_visual_setting(hwnd, state, action);
            state.invalidate();
        }
        SettingAction::ToggleSeparateCompact => {
            let new_value = !state.cfg().overlay.compact_position_separate;
            state.set_compact_separate(new_value);
            state.invalidate();
        }
        SettingAction::SetCompactAnchor(vertical, horizontal) => {
            state.apply_compact_anchor(vertical, horizontal);
            state.invalidate();
        }
        SettingAction::ResetCompactPosition => {
            state.reset_compact_position();
            state.invalidate();
        }
        SettingAction::AdjustCompactPosition => {
            let _ = crate::positioner::open_compact(hwnd, state.overlay_hwnd);
            state.invalidate();
        }
        SettingAction::OpenAutoCompactApps => {
            if !process_picker::open(
                hwnd,
                &control_rect,
                &state.cfg().behavior.auto_compact_sources,
                &[],
                state.auto_sources_result.clone(),
                AUTO_SOURCES_RESULT_MSG,
            ) {
                debug!("auto-compact sources picker failed to open");
                show_tray_note(
                    hwnd,
                    "WinGlance",
                    "Could not list apps for the auto-compact picker.",
                    NIIF_ERROR,
                );
            }
        }
        SettingAction::OpenPinnedSource => {
            let current: Vec<String> = state.cfg().behavior.pinned_source.clone().into_iter().collect();
            if !process_picker::open(
                hwnd,
                &control_rect,
                &current,
                &state.cfg().behavior.media_sources,
                state.pinned_source_result.clone(),
                PINNED_SOURCE_RESULT_MSG,
            ) {
                debug!("pinned-source picker failed to open");
                show_tray_note(
                    hwnd,
                    "WinGlance",
                    "Could not list apps for the pinned-source picker.",
                    NIIF_ERROR,
                );
            }
        }
        SettingAction::SetAnchor(vertical, horizontal) => {
            state.apply_anchor(vertical, horizontal);
            state.invalidate();
        }
        SettingAction::ResetPosition => {
            state.reset_position();
            state.invalidate();
        }
        SettingAction::AdjustPosition => {
            let _ = crate::positioner::open(hwnd, state.overlay_hwnd);
            state.invalidate();
        }
        SettingAction::ShowSample => show_sample(state.overlay_hwnd),
        SettingAction::CycleMonitor => {
            let displays = enumerate_displays_cached();
            let next = next_monitor_mode(state.cfg().overlay.monitor, displays.len());
            state.apply_monitor(next);
            state.invalidate();
        }
        SettingAction::SetMonitor(mode) => {
            state.apply_monitor(mode);
            state.invalidate();
        }
        SettingAction::OpenLogs => {
            if state.open_logs() {
                state.logs_opened_at = Some(Instant::now());
                unsafe { set_timer(hwnd, TIMER_OPENED_ID, 2000, None) };
                state.invalidate();
            } else {
                show_tray_note(
                    hwnd,
                    "WinGlance",
                    "Opening the log file failed. The file lives in the diagnostics row's folder.",
                    NIIF_ERROR,
                );
            }
        }
        SettingAction::CopyLogs => state.copy_logs(hwnd),
        SettingAction::OpenConfig => {
            if state.open_config() {
                state.config_opened_at = Some(Instant::now());
                unsafe { set_timer(hwnd, TIMER_OPENED_ID, 2000, None) };
                state.invalidate();
            } else {
                show_tray_note(
                    hwnd,
                    "WinGlance",
                    "Opening config.toml failed. The file lives in the diagnostics row's folder.",
                    NIIF_ERROR,
                );
            }
        }
        SettingAction::Restart => state.reload_config(),
        SettingAction::OpenAllowedApps => {
            if !process_picker::open(
                hwnd,
                &control_rect,
                &state.cfg().behavior.media_sources,
                &[],
                state.picker_result.clone(),
                PICKER_RESULT_MSG,
            ) {
                debug!("process picker failed to open");
                show_tray_note(
                    hwnd,
                    "WinGlance",
                    "Could not list apps for the allowed-apps picker.",
                    NIIF_ERROR,
                );
            }
        }
    }
    if setting_is_toggle(id) {
        raise_settings_toggle_event(hwnd, row_index, toggle_before, setting_toggle_on(id, &state.cfg()));
    }
    raise_settings_name_changed(hwnd, row_index, &before_name, &setting_row_name(id, &state.cfg()));
}

/// Compatibility entry for UIA activation: compute the same pure action from
/// its resolved click point, then execute it.
fn apply_settings_row_click(hwnd: HWND, id: &SettingId, row_index: usize, rect: &RECT, x: i32, y: i32, scale: f32) {
    if let Some(action) = setting_action_at(*id, rect, x, y, scale) {
        perform_setting_action(hwnd, *id, row_index, rect, action, scale);
    }
}

#[cfg(test)]
mod setting_action_tests {
    use super::*;

    fn row() -> RECT {
        RECT {
            left: 0,
            top: 0,
            right: 700,
            bottom: 80,
        }
    }

    #[test]
    fn duration_hit_test_returns_typed_preset_and_custom_actions() {
        let rect = row();
        let control = row_split(&rect, 1.0).control;
        let segments = segment_rects(&control, 5, 4);
        let center = |r: RECT| ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        let (x0, y0) = center(segments[0]);
        assert!(matches!(
            setting_action_at(SettingId::Duration, &rect, x0, y0, 1.0),
            Some(SettingAction::SetDuration(2000))
        ));
        let (x4, y4) = center(segments[4]);
        assert!(matches!(
            setting_action_at(SettingId::Duration, &rect, x4, y4, 1.0),
            Some(SettingAction::CustomDuration)
        ));
    }

    #[test]
    fn position_hit_test_preserves_anchor_identity() {
        let rect = row();
        let parts = position_parts(&rect, 1.0);
        let target = parts.anchors[5];
        let x = (target.left + target.right) / 2;
        let y = (target.top + target.bottom) / 2;
        assert!(matches!(
            setting_action_at(SettingId::Position, &rect, x, y, 1.0),
            Some(SettingAction::SetAnchor(
                VerticalPosition::Bottom,
                HorizontalPosition::Right
            ))
        ));
    }

    #[test]
    fn toggle_rows_route_to_their_typed_actions() {
        let rect = row();
        let control = row_split(&rect, 1.0).control;
        let (x, y) = ((control.left + control.right) / 2, (control.top + control.bottom) / 2);
        assert_eq!(
            setting_action_at(SettingId::Notifications, &rect, x, y, 1.0),
            Some(SettingAction::ToggleNotifications)
        );
        assert_eq!(
            setting_action_at(SettingId::CloseToTray, &rect, x, y, 1.0),
            Some(SettingAction::ToggleCloseToTray)
        );
        assert_eq!(
            setting_action_at(SettingId::MetrolistCoverFallback, &rect, x, y, 1.0),
            Some(SettingAction::ToggleMetrolistCoverFallback)
        );
    }

    #[test]
    fn split_rows_resolve_each_side_without_effects() {
        let rect = row();
        let control = row_split(&rect, 1.0).control;
        let (left, right) = halve(&control, 4);
        assert!(matches!(
            setting_action_at(SettingId::OpenConfig, &rect, (left.left + left.right) / 2, 10, 1.0),
            Some(SettingAction::OpenConfig)
        ));
        assert!(matches!(
            setting_action_at(SettingId::OpenConfig, &rect, (right.left + right.right) / 2, 10, 1.0),
            Some(SettingAction::Restart)
        ));
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // The body is panic-contained; a panic logs, posts quit (normal
    // teardown) and answers with DefWindowProcW instead of unwinding across
    // the ABI.
    crate::winutil::guarded_wndproc(hwnd, message, wparam, lparam, "the main window procedure", || unsafe {
        window_proc_body(hwnd, message, wparam, lparam)
    })
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn window_proc_body(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // Explorer (re)started and rebuilt the notification area: re-add the
    // tray icon, which Explorer's restart wiped. A failed
    // RegisterWindowMessageW returns 0 (WM_NULL), so never treat WM_NULL as
    // the TaskbarCreated broadcast.
    if message != 0 && message == taskbar_created_msg() {
        return handle_taskbar_created(hwnd);
    }
    // Session end (logoff/shutdown): consent through DefWindowProcW, but
    // remove the tray icon first so no ghost icon lingers in a session that
    // is about to disappear — only when the session is *really* ending.
    // wParam == FALSE means another app vetoed the shutdown after our
    // WM_QUERYENDSESSION consent and the session continues; removing the
    // icon there would strand the app without a tray until the next
    // Explorer restart. Best-effort; config saves are atomic renames, so
    // there is nothing else to flush here.
    if message == WM_ENDSESSION {
        if wparam.0 != 0 {
            remove_tray_icon(hwnd);
        }
        return DefWindowProcW(hwnd, message, wparam, lparam);
    }
    if message == WM_NCCREATE {
        let create = lparam.0 as *const CREATESTRUCTW;
        if !create.is_null() {
            let state = (*create).lpCreateParams as *mut MainWindowState;
            if !state.is_null() {
                set_window_state(hwnd, state);
                (*state).hwnd = hwnd;
                MAIN_STATE_CLAIMED.claim();
            }
        }
    }

    let state_ptr = window_state::<MainWindowState>(hwnd);
    match message {
        WM_CREATE | WM_PAINT | WM_SIZE | WM_DPICHANGED => {
            dispatch_window_layout_message(hwnd, message, wparam, lparam, state_ptr)
        }
        WM_TIMER
            if matches!(
                wparam.0,
                TRAY_RETRY_TIMER_ID | TIMER_LOGS_ID | TIMER_OPENED_ID | TIMER_TOOLTIPS_ID | IDLE_ART_TIMER_ID
            ) =>
        {
            dispatch_timer_message(hwnd, message, wparam, lparam, state_ptr)
        }
        WM_NOTIFY => dispatch_timer_message(hwnd, message, wparam, lparam, state_ptr),
        WM_VSCROLL | WM_MOUSEWHEEL => dispatch_settings_scroll_message(hwnd, message, wparam, lparam, state_ptr),
        WM_GETOBJECT => dispatch_settings_uia_message(hwnd, message, wparam, lparam, state_ptr),
        WM_KEYDOWN => dispatch_settings_keyboard_message(hwnd, message, wparam, lparam, state_ptr),
        WM_LBUTTONDOWN => dispatch_primary_click_message(hwnd, message, wparam, lparam, state_ptr),
        WM_SETTINGS_ACTIVATE_MSG => dispatch_settings_activate_message(hwnd, message, wparam, lparam, state_ptr),
        WM_MOUSEMOVE | WM_MOUSELEAVE => dispatch_pointer_hover_message(hwnd, message, wparam, lparam, state_ptr),
        WM_CTLCOLORLISTBOX | WM_DRAWITEM | WM_MEASUREITEM => {
            dispatch_owner_draw_message(hwnd, message, wparam, lparam, state_ptr)
        }
        MEDIA_EVENT_MSG
        | RESTART_RESULT_MSG
        | POSITION_MSG
        | COMPACT_POSITION_MSG
        | PICKER_RESULT_MSG
        | AUTO_SOURCES_RESULT_MSG
        | PINNED_SOURCE_RESULT_MSG
        | WM_SETTINGS_PREVIEW_MSG
        | WM_LOGS_COPY_RESULT_MSG => dispatch_app_message(hwnd, message, wparam, lparam, state_ptr),
        WM_DISPLAYCHANGE | WM_CLOSE | WM_SETTINGCHANGE | WM_DESTROY => {
            dispatch_window_state_message(hwnd, message, wparam, lparam, state_ptr)
        }
        WM_TRAY => dispatch_tray_message(hwnd, message, wparam, lparam, state_ptr),
        WM_SETTINGS_SNAPSHOT_MSG | WM_SETTINGS_FOCUS_MSG => {
            dispatch_settings_provider_message(hwnd, message, wparam, lparam, state_ptr)
        }
        WM_NCDESTROY => dispatch_nc_destroy_message(hwnd, message, wparam, lparam, state_ptr),
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn handle_taskbar_created(hwnd: HWND) -> LRESULT {
    debug!("Explorer restarted the notification area; re-adding the tray icon");
    match install_tray_icon(hwnd) {
        Ok(()) => {
            // A success while the startup retry budget is still armed
            // (e.g. the timer fired between Explorer's restart and this
            // broadcast): clear it, or the timer's next NIM_ADD would
            // target an already-installed (hwnd, uID) and march the
            // budget to its give-up error line for nothing.
            let state_ptr = window_state::<MainWindowState>(hwnd);
            if !state_ptr.is_null() {
                let state = &mut *state_ptr;
                if state.tray_add_attempts != 0 {
                    state.tray_add_attempts = 0;
                    let _ = kill_timer(hwnd, TRAY_RETRY_TIMER_ID);
                    info!("tray icon re-added after an Explorer restart; retry budget cleared");
                }
            }
        }
        Err(error) => {
            error!("re-adding the tray icon after an Explorer restart failed: {error}");
            // Explorer will not broadcast again until its next restart,
            // so a failed re-add must re-arm the retry budget rather
            // than leave the app icon-less until then.
            let state_ptr = window_state::<MainWindowState>(hwnd);
            if !state_ptr.is_null() {
                let state = &mut *state_ptr;
                state.tray_add_attempts = 1;
                let _ = set_timer(hwnd, TRAY_RETRY_TIMER_ID, TRAY_RETRY_INTERVAL_MS, None);
            }
        }
    }
    LRESULT(0)
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn dispatch_window_layout_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    match message {
        WM_CREATE => {
            if !state_ptr.is_null() {
                (*state_ptr).create_children();
                // The overlay received the raw config at creation; apply the
                // system message-duration preference to its copy now.
                (*state_ptr).push_effective_duration();
            }
            // Color the window title bar with the effective accent (system
            // highlight under high contrast, art accent otherwise) so the
            // frame reads as one theme. Applied here, after the frame is
            // realized, rather than right after CreateWindowExW.
            if !state_ptr.is_null() {
                (*state_ptr).apply_title_bar_color();
            }
            LRESULT(0)
        }
        WM_PAINT => {
            if !state_ptr.is_null() {
                (*state_ptr).paint();
            }
            LRESULT(0)
        }
        WM_SIZE => {
            if !state_ptr.is_null() {
                (*state_ptr).layout();
                // A new client height re-clamps the Settings scroll range and
                // may show/hide the dynamic scrollbar.
                let (client_w, client_h) = client_size(hwnd);
                (*state_ptr).sync_settings_scroll(client_w, client_h);
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            // Apply the system-suggested rect first: for a *restored*
            // window dragged across monitors, the OS computes the size that
            // keeps the physical dimensions at the new scale — ignoring it
            // left stale pixels no font rebuild can fix. Maximized windows
            // are resized by the system itself (IsZoomed) and keep their
            // bounds; the pointer may be null per the WM_DPICHANGED contract.
            let suggested = lparam.0 as *const RECT;
            if !suggested.is_null() && !IsZoomed(hwnd).as_bool() {
                let rect = unsafe { *suggested };
                let _ = set_window_pos(
                    hwnd,
                    HWND_TOP,
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            if !state_ptr.is_null() {
                (*state_ptr).on_dpi_changed((wparam.0 >> 16) as u32);
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn dispatch_timer_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    if message == WM_NOTIFY {
        return handle_tooltip_notify(hwnd, message, wparam, lparam, state_ptr);
    }
    match wparam.0 {
        TRAY_RETRY_TIMER_ID => handle_tray_retry_timer(hwnd, message, wparam, lparam, state_ptr),
        TIMER_LOGS_ID => handle_logs_timer(hwnd, message, wparam, lparam, state_ptr),
        TIMER_OPENED_ID => handle_opened_timer(hwnd, message, wparam, lparam, state_ptr),
        TIMER_TOOLTIPS_ID => handle_tooltips_timer(hwnd, message, wparam, lparam, state_ptr),
        IDLE_ART_TIMER_ID => handle_idle_art_timer(hwnd, message, wparam, lparam, state_ptr),
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn handle_tray_retry_timer(
    hwnd: HWND,
    _message: u32,
    _wparam: WPARAM,
    _lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    if !state_ptr.is_null() {
        let state = &mut *state_ptr;
        if install_tray_icon(hwnd).is_ok() {
            info!("tray icon installed on retry {}", state.tray_add_attempts);
            state.tray_add_attempts = 0;
            let _ = kill_timer(hwnd, TRAY_RETRY_TIMER_ID);
        } else {
            state.tray_add_attempts += 1;
            if state.tray_add_attempts >= TRAY_RETRY_MAX_ATTEMPTS {
                error!(
                    "the tray icon could not be added after {} attempts over the backoff schedule; \
                     pills are unaffected and an Explorer restart will re-add it",
                    state.tray_add_attempts
                );
                state.tray_add_attempts = 0;
                let _ = kill_timer(hwnd, TRAY_RETRY_TIMER_ID);
            } else {
                // Backoff: 2 s doubling to a 60 s cap, so a slow
                // logon keeps retrying for minutes instead of giving
                // up after the old ~8 s window.
                let _ = set_timer(
                    hwnd,
                    TRAY_RETRY_TIMER_ID,
                    tray_retry_delay_ms(state.tray_add_attempts),
                    None,
                );
            }
        }
    }
    LRESULT(0)
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn handle_logs_timer(
    hwnd: HWND,
    _message: u32,
    _wparam: WPARAM,
    _lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    unsafe {
        let _ = kill_timer(hwnd, TIMER_LOGS_ID);
    }
    if !state_ptr.is_null() {
        let state = &mut *state_ptr;
        if let Some(copied_at) = state.logs_copied_at {
            match logs_copied_feedback_remaining(copied_at.elapsed()) {
                // A stale timer message from an earlier copy must not clear
                // the newer "Copied" feedback: re-arm for the time still owed.
                Some(remaining_ms) => unsafe {
                    let _ = set_timer(hwnd, TIMER_LOGS_ID, remaining_ms, None);
                },
                None => {
                    state.logs_copied_at = None;
                    state.invalidate();
                }
            }
        }
    }
    LRESULT(0)
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn handle_opened_timer(
    hwnd: HWND,
    _message: u32,
    _wparam: WPARAM,
    _lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    unsafe {
        let _ = kill_timer(hwnd, TIMER_OPENED_ID);
    }
    if !state_ptr.is_null() {
        let state = &mut *state_ptr;
        state.logs_opened_at = None;
        state.config_opened_at = None;
        state.invalidate();
    }
    LRESULT(0)
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn handle_tooltips_timer(
    _hwnd: HWND,
    _message: u32,
    _wparam: WPARAM,
    _lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    if !state_ptr.is_null() {
        unsafe {
            (*state_ptr).sync_tooltips();
        }
    }
    LRESULT(0)
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn handle_idle_art_timer(
    hwnd: HWND,
    _message: u32,
    _wparam: WPARAM,
    _lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    if !state_ptr.is_null() {
        let state = &mut *state_ptr;
        // show_window() kills this timer, so firing while the window
        // is visible would be a logic error elsewhere; the check
        // keeps the free from ever racing a paint.
        if !unsafe { IsWindowVisible(hwnd).as_bool() }
            && let Some(current) = &mut state.current
        {
            free_art_blit(&mut current.art_blit);
            free_art_blit(&mut current.icon_blit);
        }
    }
    LRESULT(0)
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn handle_tooltip_notify(
    _hwnd: HWND,
    _message: u32,
    _wparam: WPARAM,
    lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    // The track-mode tooltip registers its tool with
    // LPSTR_TEXTCALLBACK, so when the control prepares to display it
    // requests text through TTN_GETDISPINFO. The hover poller stages
    // the exact string to show into the window-owned wide buffer on
    // every activation; serving that pointer keeps the displayed
    // text and the dwell decision in lockstep. Without this answer
    // the control never shows the tooltip at all.
    if !state_ptr.is_null() && lparam.0 != 0 {
        let nmhdr = unsafe { &*(lparam.0 as *const NMHDR) };
        // Only our own tooltip control's notifications are answered:
        // the shared text-buffer contract must not silently extend
        // to a future child control forwarding the same message.
        if nmhdr.code == TTN_GETDISPINFOW && nmhdr.hwndFrom == (*state_ptr).tooltip_ctrl {
            let state = &mut *state_ptr;
            let info = unsafe { &mut *(lparam.0 as *mut NMTTDISPINFOW) };
            info.lpszText = PWSTR(state.tooltip_text.as_mut_ptr());
            info.hinst = HINSTANCE::default();
        }
    }
    LRESULT(0)
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn dispatch_settings_scroll_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    match message {
        WM_VSCROLL => {
            // The dynamic vertical scrollbar drives Settings-pane scrolling;
            // outside the Settings pane the message belongs to the default
            // handler (the Activity listbox has its own scrollbar).
            if !state_ptr.is_null() {
                let state = &mut *state_ptr;
                if state.active_pane == Pane::Settings {
                    let (client_w, client_h) = client_size(state.hwnd);
                    let scale = unsafe { GetDpiForWindow(state.hwnd).max(96) } as f32 / 96.0;
                    let row_h = (34.0 * scale) as i32;
                    let page = (client_h - row_h).max(row_h);
                    let code = (wparam.0 & 0xFFFF) as i32;
                    let delta = match SCROLLBAR_COMMAND(code) {
                        SB_LINEUP => -row_h,
                        SB_LINEDOWN => row_h,
                        SB_PAGEUP => -page,
                        SB_PAGEDOWN => page,
                        // Absolute jumps: a delta that the clamp turns into
                        // the real top/bottom without risking overflow.
                        SB_TOP => -state.settings_scroll_y,
                        SB_BOTTOM => i32::MAX,
                        SB_THUMBPOSITION | SB_THUMBTRACK => {
                            let requested = (wparam.0 >> 16) as i32;
                            requested - state.settings_scroll_y
                        }
                        _ => 0,
                    };
                    state.scroll_settings_by(delta, client_w, client_h);
                    return LRESULT(0);
                }
            }
            DefWindowProcW(hwnd, message, wparam, lparam)
        }
        WM_MOUSEWHEEL => {
            // In the Settings pane the wheel scrolls the settings document;
            // everywhere else it falls through so children (the history
            // listbox) and the default handler keep their wheel behavior.
            if !state_ptr.is_null() {
                let state = &mut *state_ptr;
                if state.active_pane == Pane::Settings {
                    let (client_w, client_h) = client_size(state.hwnd);
                    let scale = unsafe { GetDpiForWindow(state.hwnd).max(96) } as f32 / 96.0;
                    let row_h = (34.0 * scale) as i32;
                    // Three rows per wheel notch; wheel-up (positive) scrolls the
                    // content up (toward smaller offsets).
                    let notches = (((wparam.0 >> 16) as i16 as i32) / 120).clamp(-128, 128);
                    state.scroll_settings_by(-notches * 3 * row_h, client_w, client_h);
                    return LRESULT(0);
                }
            }
            DefWindowProcW(hwnd, message, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn dispatch_settings_uia_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    match message {
        WM_GETOBJECT => {
            // UI Automation asks for a provider with lParam == UiaRootObjectId;
            // MSAA OBJID_* queries keep the DefWindowProcW answer. Only the
            // Settings pane is exposed, and only once the window state exists
            // (installed at WM_NCCREATE, before any UIA query can arrive on a
            // created window). Provider construction is panic-contained so an
            // internal error can never unwind across the OS callback boundary.
            if lparam.0 == UiaRootObjectId as isize
                && !state_ptr.is_null()
                && unsafe { (*state_ptr).active_pane == Pane::Settings }
            {
                let provider = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    crate::accessibility::settings_provider(hwnd)
                }));
                match provider {
                    Ok(Some(provider)) => {
                        return UiaReturnRawElementProvider(hwnd, wparam, lparam, &provider);
                    }
                    Ok(None) => {}
                    Err(panic) => {
                        error!("the settings UIA provider panicked: {panic:?}");
                    }
                }
            }
            DefWindowProcW(hwnd, message, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn dispatch_settings_keyboard_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    if message != WM_KEYDOWN {
        return DefWindowProcW(hwnd, message, wparam, lparam);
    }
    if state_ptr.is_null() {
        return LRESULT(0);
    }
    let state = &mut *state_ptr;
    let key = VIRTUAL_KEY(wparam.0 as u16);
    if state.active_pane != Pane::Settings {
        enter_settings_from_keyboard(hwnd, state, key);
        return DefWindowProcW(hwnd, message, wparam, lparam);
    }
    navigate_settings_from_keyboard(hwnd, state, key);
    LRESULT(0)
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn enter_settings_from_keyboard(hwnd: HWND, state: &mut MainWindowState, key: VIRTUAL_KEY) {
    if !matches!(key, VK_TAB | VK_RETURN | VK_SPACE | VK_DOWN | VK_RIGHT) {
        return;
    }
    state.active_pane = Pane::Settings;
    state.apply_pane();
    crate::accessibility::raise_settings_structure_changed(hwnd, None);
    let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
    let (client_w, client_h) = client_size(hwnd);
    let sidebar_w = (SIDEBAR_W * scale).round() as i32;
    let pad = (PAD * scale) as i32;
    focus_first_settings_target(hwnd, state, sidebar_w, client_w, client_h, pad, scale);
    state.invalidate();
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn navigate_settings_from_keyboard(hwnd: HWND, state: &mut MainWindowState, key: VIRTUAL_KEY) {
    let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
    navigate_settings_keyboard(hwnd, state, key, shift);
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn navigate_settings_keyboard(hwnd: HWND, state: &mut MainWindowState, key: VIRTUAL_KEY, shift: bool) {
    let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
    let (client_w, _) = client_size(hwnd);
    let sidebar_w = (SIDEBAR_W * scale).round() as i32;
    let pad = (PAD * scale) as i32;
    let targets = state.settings_focus_targets(sidebar_w, client_w, pad, scale);
    if targets.is_empty() {
        return;
    }
    let idx = state
        .settings_keyboard_focus
        .and_then(|(row, sub)| {
            targets
                .iter()
                .position(|target| target.row_index == row && target.sub == sub)
        })
        .unwrap_or(0);
    match key {
        VK_TAB => {
            let next = if shift {
                (idx + targets.len() - 1) % targets.len()
            } else {
                (idx + 1) % targets.len()
            };
            state.focus_settings_target(&targets, next, client_w);
        }
        VK_DOWN | VK_RIGHT => state.focus_settings_target(&targets, (idx + 1) % targets.len(), client_w),
        VK_UP | VK_LEFT => {
            state.focus_settings_target(&targets, (idx + targets.len() - 1) % targets.len(), client_w);
        }
        VK_RETURN | VK_SPACE => {
            if let Some(target) = targets.get(idx) {
                let lp = LPARAM(target.cx as isize | (target.cy as isize) << 16);
                let _ = post_message(hwnd, WM_LBUTTONDOWN, WPARAM(0), lp);
            }
        }
        VK_ESCAPE => leave_settings_from_keyboard(hwnd, state, client_w),
        VK_PRIOR => scroll_settings_page(state, client_w, -1),
        VK_NEXT => scroll_settings_page(state, client_w, 1),
        VK_HOME => {
            let (_, client_h) = client_size(hwnd);
            state.set_settings_scroll(0, client_w, client_h);
        }
        VK_END => {
            let (_, client_h) = client_size(hwnd);
            state.set_settings_scroll(i32::MAX, client_w, client_h);
        }
        _ => {}
    }
}

fn leave_settings_from_keyboard(hwnd: HWND, state: &mut MainWindowState, client_w: i32) {
    let leaving = crate::accessibility::settings_provider(hwnd);
    state.active_pane = Pane::Activity;
    state.clear_settings_pane_state(client_w);
    state.apply_pane();
    crate::accessibility::raise_settings_structure_changed(hwnd, leaving);
    state.invalidate();
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn scroll_settings_page(state: &mut MainWindowState, client_w: i32, direction: i32) {
    let (_, client_h) = client_size(state.hwnd);
    let scale = GetDpiForWindow(state.hwnd).max(96) as f32 / 96.0;
    let row_h = (34.0 * scale) as i32;
    let page = (client_h - row_h).max(row_h);
    state.scroll_settings_by(direction * page, client_w, client_h);
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn dispatch_primary_click_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    if message != WM_LBUTTONDOWN {
        return DefWindowProcW(hwnd, message, wparam, lparam);
    }
    if state_ptr.is_null() {
        return LRESULT(0);
    }
    let state = &mut *state_ptr;
    let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
    let x = (lparam.0 & 0xFFFF) as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i32;
    let sidebar_w = (SIDEBAR_W * scale).round() as i32;
    let pad = (PAD * scale) as i32;
    let (client_w, _) = client_size(hwnd);
    if x < sidebar_w {
        handle_sidebar_click(hwnd, state, y, sidebar_w, client_w, pad, scale);
        return LRESULT(0);
    }
    if state.active_pane == Pane::Activity {
        handle_activity_position_click(hwnd, state, x, y, (sidebar_w, client_w, pad, scale));
    } else if state.active_pane == Pane::Settings {
        handle_settings_content_click(hwnd, state, x, y, (sidebar_w, client_w, pad, scale));
    }
    LRESULT(0)
}

fn handle_sidebar_click(
    hwnd: HWND,
    state: &mut MainWindowState,
    y: i32,
    sidebar_w: i32,
    client_w: i32,
    pad: i32,
    scale: f32,
) {
    let item_h = (32.0 * scale) as i32;
    let item0_y = (40.0 * scale) as i32;
    let item1_y = item0_y + item_h + (4.0 * scale) as i32;
    let previous = state.active_pane;
    let leaving = if previous == Pane::Settings {
        crate::accessibility::settings_provider(hwnd)
    } else {
        None
    };
    let (_, client_h) = client_size(hwnd);
    if y >= item0_y && y < item0_y + item_h {
        state.active_pane = Pane::Activity;
    } else if y >= item1_y && y < item1_y + item_h {
        state.active_pane = Pane::Settings;
    }
    if previous != state.active_pane {
        crate::accessibility::raise_settings_structure_changed(
            hwnd,
            if previous == Pane::Settings { leaving } else { None },
        );
        debug!("switched to the {:?} pane", state.active_pane);
        if state.active_pane == Pane::Settings {
            focus_first_settings_target(hwnd, state, sidebar_w, client_w, client_h, pad, scale);
        }
        if state.active_pane == Pane::Activity {
            state.clear_settings_pane_state(client_w);
        }
    }
    state.apply_pane();
    if state.active_pane == Pane::Settings {
        let (client_w, client_h) = client_size(hwnd);
        state.sync_settings_scroll(client_w, client_h);
    }
    state.invalidate();
}

fn focus_first_settings_target(
    hwnd: HWND,
    state: &mut MainWindowState,
    sidebar_w: i32,
    client_w: i32,
    client_h: i32,
    pad: i32,
    scale: f32,
) {
    state.sync_settings_scroll(client_w, client_h);
    let targets = state.settings_focus_targets(sidebar_w, client_w, pad, scale);
    if let Some(first) = targets.first().copied() {
        state.apply_settings_focus(hwnd, client_w, client_h, scale, first.row_index, first.sub, first.cy);
    }
}

fn handle_activity_position_click(hwnd: HWND, state: &MainWindowState, x: i32, y: i32, geometry: (i32, i32, i32, f32)) {
    let (sidebar_w, client_w, pad, scale) = geometry;
    let pos_rect = activity_position_rect(sidebar_w, client_w, scale, pad);
    if activity_position_hit(&pos_rect, x, y) {
        let _ = crate::positioner::open(hwnd, state.overlay_hwnd);
    }
}

fn handle_settings_content_click(hwnd: HWND, state: &MainWindowState, x: i32, y: i32, geometry: (i32, i32, i32, f32)) {
    let (sidebar_w, client_w, pad, scale) = geometry;
    let items = state
        .settings_items(sidebar_w, client_w, pad, scale, state.settings_scroll_y)
        .items;
    if let Some((id, row_index, rect, action)) = hit_test_settings(&items, x, y, scale) {
        perform_setting_action(hwnd, id, row_index, &rect, action, scale);
    }
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn dispatch_settings_activate_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    if message != WM_SETTINGS_ACTIVATE_MSG {
        return DefWindowProcW(hwnd, message, wparam, lparam);
    }
    if state_ptr.is_null() {
        return LRESULT(0);
    }
    let encoded = wparam.0 as i32;
    if encoded & 0x80 == 0 {
        return LRESULT(0);
    }
    let Some(sub) = setting_sub_from_tag(encoded & 0x7F) else {
        return LRESULT(0);
    };
    activate_settings_runtime_target(hwnd, &mut *state_ptr, (encoded >> 8) as usize, sub);
    LRESULT(0)
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn activate_settings_runtime_target(hwnd: HWND, state: &mut MainWindowState, row_index: usize, sub: SettingSub) {
    let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
    let sidebar_w = (SIDEBAR_W * scale).round() as i32;
    let pad = (PAD * scale) as i32;
    let (client_w, client_h) = client_size(hwnd);
    if state.active_pane != Pane::Settings {
        state.active_pane = Pane::Settings;
        state.apply_pane();
        crate::accessibility::raise_settings_structure_changed(hwnd, None);
        state.sync_settings_scroll(client_w, client_h);
    }
    let items = state
        .settings_items(sidebar_w, client_w, pad, scale, state.settings_scroll_y)
        .items;
    let mut row = 0usize;
    for item in &items {
        if let SettingsItem::Row { id, rect } = item {
            if row == row_index {
                if let Some((x, y)) = setting_sub_click_point(*id, sub, rect, scale) {
                    apply_settings_row_click(hwnd, id, row_index, rect, x, y, scale);
                }
                break;
            }
            row += 1;
        }
    }
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn dispatch_pointer_hover_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    match message {
        WM_MOUSEMOVE => {
            if !state_ptr.is_null() {
                handle_main_mouse_move(hwnd, &mut *state_ptr, lparam);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if !state_ptr.is_null() {
                handle_main_mouse_leave(&mut *state_ptr);
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn handle_main_mouse_move(hwnd: HWND, state: &mut MainWindowState, lparam: LPARAM) {
    update_settings_pointer_hover(hwnd, state, lparam);
    update_activity_position_hover(hwnd, state, lparam);
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn update_settings_pointer_hover(hwnd: HWND, state: &mut MainWindowState, lparam: LPARAM) {
    if state.active_pane != Pane::Settings {
        if let Some(old) = state.settings_pointer_hover {
            state.settings_pointer_hover = None;
            let (client_w, _) = client_size(hwnd);
            state.invalidate_hover_rows(client_w, Some(old), None);
        }
        return;
    }
    let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
    let x = (lparam.0 & 0xFFFF) as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i32;
    let sidebar_w = (SIDEBAR_W * scale).round() as i32;
    let pad = (PAD * scale) as i32;
    let (client_w, _) = client_size(hwnd);
    let hover = if x < sidebar_w {
        None
    } else {
        state.settings_hover_at(x, y, sidebar_w, client_w, pad, scale)
    };
    if hover != state.settings_pointer_hover {
        let old = state.settings_pointer_hover;
        state.settings_pointer_hover = hover;
        state.invalidate_hover_rows(client_w, old, hover);
    }
    track_main_mouse_leave(hwnd);
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn update_activity_position_hover(hwnd: HWND, state: &mut MainWindowState, lparam: LPARAM) {
    if state.active_pane != Pane::Activity {
        if state.position_hover {
            state.position_hover = false;
        }
        return;
    }
    let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
    let x = (lparam.0 & 0xFFFF) as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i32;
    let sidebar_w = (SIDEBAR_W * scale).round() as i32;
    let pad = (PAD * scale) as i32;
    let (client_w, _) = client_size(hwnd);
    let pos_rect = activity_position_rect(sidebar_w, client_w, scale, pad);
    let over = activity_position_hit(&pos_rect, x, y);
    if over != state.position_hover {
        state.position_hover = over;
        state.invalidate_rect(&pos_rect);
    }
    track_main_mouse_leave(hwnd);
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn track_main_mouse_leave(hwnd: HWND) {
    let mut tme = TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    let _ = TrackMouseEvent(&mut tme);
}

fn handle_main_mouse_leave(state: &mut MainWindowState) {
    if let Some(old) = state.settings_pointer_hover {
        state.settings_pointer_hover = None;
        let (client_w, _) = client_size(state.hwnd);
        state.invalidate_hover_rows(client_w, Some(old), None);
    }
    if state.position_hover {
        state.position_hover = false;
        state.invalidate();
    }
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn dispatch_owner_draw_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    match message {
        WM_CTLCOLORLISTBOX => {
            let hdc = HDC(wparam.0 as *mut c_void);
            SetTextColor(hdc, colorref(0xE6, 0xE6, 0xE6));
            SetBkColor(hdc, colorref(0, 0, 0));
            LRESULT(GetStockObject(windows::Win32::Graphics::Gdi::BLACK_BRUSH).0 as isize)
        }
        WM_MEASUREITEM => {
            if lparam.0 != 0 && !state_ptr.is_null() {
                let measure = &mut *(lparam.0 as *mut MEASUREITEMSTRUCT);
                if measure.CtlType == ODT_MENU && measure.itemData != 0 {
                    let entry = &*(measure.itemData as *const TrayMenuEntry);
                    let fonts = &(*state_ptr).fonts;
                    let metrics = TrayMenuMetrics::for_window(hwnd, fonts);
                    match entry.kind {
                        TrayMenuKind::HeaderCard => {
                            let title_w = string_width(fonts, &entry.first, metrics.card_title_px, true);
                            let detail_w = if entry.second.is_empty() {
                                0
                            } else {
                                string_width(fonts, &entry.second, metrics.card_detail_px, false)
                            };
                            let text_w = title_w.max(detail_w).clamp(0, metrics.card_max_text_w);
                            measure.itemWidth = (metrics.card_pad_x * 2 + text_w).max(1) as u32;
                            let mut height = metrics.card_pad_v * 2 + metrics.card_title_h;
                            if !entry.second.is_empty() {
                                height += metrics.card_gap + metrics.card_detail_h;
                            }
                            measure.itemHeight = height.max(1) as u32;
                        }
                        TrayMenuKind::Item => {
                            let text_w = string_width(fonts, &entry.first, metrics.item_px, false);
                            let mut width = metrics.item_pad_x * 2 + metrics.check_gutter + text_w;
                            if entry.has_submenu {
                                width += metrics.arrow_gutter;
                            }
                            measure.itemWidth = width.max(1) as u32;
                            measure.itemHeight = metrics.item_h.max(1) as u32;
                        }
                        TrayMenuKind::Separator => {
                            measure.itemWidth = (metrics.item_pad_x * 2 + metrics.check_gutter).max(1) as u32;
                            measure.itemHeight = metrics.separator_h.max(1) as u32;
                        }
                    }
                    return LRESULT(1);
                }
            }
            DefWindowProcW(hwnd, message, wparam, lparam)
        }
        WM_DRAWITEM => {
            if !state_ptr.is_null() && lparam.0 != 0 {
                let item = &*(lparam.0 as *const DRAWITEMSTRUCT);
                if item.CtlType == ODT_MENU {
                    if item.itemData != 0 {
                        (*state_ptr).draw_tray_menu_item(item);
                    }
                } else if item.CtlID as usize == LISTBOX_ID && item.hwndItem == (*state_ptr).listbox {
                    (*state_ptr).draw_history_item(item);
                }
            }
            LRESULT(1)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn dispatch_app_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    match message {
        MEDIA_EVENT_MSG => handle_media_event_message(hwnd, message, wparam, lparam, state_ptr),
        RESTART_RESULT_MSG => handle_restart_result_message(hwnd, message, wparam, lparam, state_ptr),
        POSITION_MSG => handle_position_message(hwnd, message, wparam, lparam, state_ptr),
        COMPACT_POSITION_MSG => handle_compact_position_message(hwnd, message, wparam, lparam, state_ptr),
        PICKER_RESULT_MSG => handle_picker_result_message(hwnd, message, wparam, lparam, state_ptr),
        AUTO_SOURCES_RESULT_MSG => handle_auto_sources_result_message(hwnd, message, wparam, lparam, state_ptr),
        PINNED_SOURCE_RESULT_MSG => handle_pinned_source_result_message(hwnd, message, wparam, lparam, state_ptr),
        WM_SETTINGS_PREVIEW_MSG => handle_settings_preview_message(state_ptr),
        WM_LOGS_COPY_RESULT_MSG => handle_logs_copy_result_message(hwnd, message, wparam, lparam, state_ptr),
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn handle_logs_copy_result_message(
    hwnd: HWND,
    _message: u32,
    _wparam: WPARAM,
    _lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    if !state_ptr.is_null() {
        let state = &mut *state_ptr;
        let result = state
            .logs_copy_result
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some((generation, outcome)) = result {
            finish_logs_copy(state, hwnd, generation, outcome);
        }
    }
    LRESULT(0)
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn handle_settings_preview_message(state_ptr: *mut MainWindowState) -> LRESULT {
    if !state_ptr.is_null() {
        let state = &mut *state_ptr;
        let mut config = state.cfg().clone();
        // The overlay stores the effective duration in its private snapshot,
        // while the main config retains the user's raw value. Preserve that
        // contract when refreshing the whole snapshot.
        config.overlay.duration_ms = crate::config::effective_display_duration(
            config.overlay.duration_ms,
            crate::winutil::system_preferences().message_duration_ms,
            config.overlay.respect_system_message_duration,
        );
        preview_settings_change(state.overlay_hwnd, config);
    }
    LRESULT(0)
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn handle_media_event_message(
    _hwnd: HWND,
    _message: u32,
    _wparam: WPARAM,
    _lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    if !state_ptr.is_null() {
        (*state_ptr).receive_events();
    }
    LRESULT(0)
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn handle_restart_result_message(
    _hwnd: HWND,
    _message: u32,
    _wparam: WPARAM,
    _lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    // Success exits from the handoff helper immediately after the
    // singleton transfer. Receiving this message therefore means the
    // bounded background attempt failed and restored the guard. Keep
    // the UI alive and responsive; the worker already logged the
    // specific failure reason.
    if !state_ptr.is_null() {
        debug!("restart handoff completed without exit; current instance remains active");
        (*state_ptr).invalidate();
    }
    LRESULT(0)
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn handle_position_message(
    _hwnd: HWND,
    _message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    if !state_ptr.is_null() {
        let state = &mut *state_ptr;
        // Custom position posted by the positioner (logical pixels).
        let x = wparam.0 as i32;
        let y = lparam.0 as i32;
        state.mutate_config(|cfg| {
            cfg.overlay.position_x = Some(x);
            cfg.overlay.position_y = Some(y);
        });
        info!("overlay position set from the adjustor: ({x}, {y})");
        let cfg = state.cfg();
        set_positions(
            state.overlay_hwnd,
            OverlayPos::from_config(&cfg),
            OverlayPos::compact_from_config(&cfg),
        );
    }
    LRESULT(0)
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn handle_compact_position_message(
    _hwnd: HWND,
    _message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    // Custom Compact position posted by the positioner (logical
    // pixels). Applied unconditionally: the compact row and tray
    // submenu are always editable, so a legitimately open adjustor
    // must persist even while "follows Expanded" is ON — the values
    // are stored and take effect once the follow toggle is OFF.
    if !state_ptr.is_null() {
        let state = &mut *state_ptr;
        let x = wparam.0 as i32;
        let y = lparam.0 as i32;
        state.mutate_config(|cfg| {
            cfg.overlay.compact_position_x = Some(x);
            cfg.overlay.compact_position_y = Some(y);
        });
        info!("compact position set from the adjustor: ({x}, {y})");
        let cfg = state.cfg();
        set_positions(
            state.overlay_hwnd,
            OverlayPos::from_config(&cfg),
            OverlayPos::compact_from_config(&cfg),
        );
    }
    LRESULT(0)
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn handle_picker_result_message(
    hwnd: HWND,
    _message: u32,
    _wparam: WPARAM,
    _lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    // The picker writes its confirmed patterns into the shared result
    // slot (never into the message itself) and posts this bare
    // message. Taking the slot is safe even when the message was
    // posted by a foreign process: it can only deliver values this
    // process's own picker produced.
    if !state_ptr.is_null() {
        let state = &mut *state_ptr;
        let patterns = state
            .picker_result
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(patterns) = patterns {
            apply_and_announce_settings_row(state, hwnd, SettingId::AllowedApps, |state| {
                let command = ControlCommand::SetAllowedSources(patterns.clone());
                state.mutate_config(|cfg| cfg.behavior.media_sources = patterns);
                push_control(&state.control_mailbox, &state.control_tx, command);
                state.invalidate();
            });
        }
    }
    LRESULT(0)
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn handle_auto_sources_result_message(
    hwnd: HWND,
    _message: u32,
    _wparam: WPARAM,
    _lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    // Same contract as PICKER_RESULT_MSG, but for the Auto-compact
    // sources picker: the confirmed patterns land in the shared slot
    // and are taken here into `behavior.auto_compact_sources`.
    if !state_ptr.is_null() {
        let state = &mut *state_ptr;
        let patterns = state
            .auto_sources_result
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(patterns) = patterns {
            apply_and_announce_settings_row(state, hwnd, SettingId::AutoCompactApps, |state| {
                state.mutate_config(|cfg| cfg.behavior.auto_compact_sources = patterns);
                state.invalidate();
            });
        }
    }
    LRESULT(0)
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn handle_pinned_source_result_message(
    hwnd: HWND,
    _message: u32,
    _wparam: WPARAM,
    _lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    // Same contract as PICKER_RESULT_MSG, but for the single-select
    // pinned-source picker: at most one pattern lands in the shared
    // slot and is taken here into `behavior.pinned_source` (an empty
    // result clears the pin). The live overlay keeps its own config
    // snapshot, so the change is pushed there too — the pin only
    // decides what the persistent pill returns to after a dismiss.
    if !state_ptr.is_null() {
        let state = &mut *state_ptr;
        let patterns = state
            .pinned_source_result
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(patterns) = patterns {
            let pin = patterns.into_iter().next();
            apply_and_announce_settings_row(state, hwnd, SettingId::PinnedSource, |state| {
                state.mutate_config(|cfg| cfg.behavior.pinned_source = pin);
                set_pinned_source(state.overlay_hwnd, state.cfg().behavior.pinned_source.clone());
                state.invalidate();
            });
        }
    }
    LRESULT(0)
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn dispatch_window_state_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    match message {
        WM_DISPLAYCHANGE => {
            // A display was added, removed, or reordered (or its resolution
            // changed). Invalidate the shared display cache so the next tray
            // menu or settings paint picks up the new layout.
            invalidate_display_cache();
            LRESULT(0)
        }
        WM_CLOSE => {
            if !state_ptr.is_null() {
                (*state_ptr).on_close();
            }
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            // A system preference changed: re-sample animation,
            // overlapped-content, high-contrast and message-duration
            // preferences, rebuild the settings chrome from the new colors,
            // and re-check the effective pill duration — all without a
            // restart. The overlay consults the shared preference snapshot at
            // render time, so the next pill frame picks the change up.
            if !state_ptr.is_null() {
                let state = &mut *state_ptr;
                let prefs = crate::winutil::refresh_system_preferences();
                debug!("re-sampled system preferences after WM_SETTINGCHANGE: {prefs:?}");
                state.rebuild_settings_appearance();
                // The effective accent may have flipped (e.g. high contrast
                // toggled): rebuild the accent-derived brushes too, not just
                // the title bar — they were only refreshed on creation
                // and palette changes, leaving mixed-theme fills until the
                // next artwork change.
                state.rebuild_accent_brushes();
                state.apply_title_bar_color();
                state.push_effective_duration();
                state.invalidate();
            }
            DefWindowProcW(hwnd, message, wparam, lparam)
        }
        WM_DESTROY => {
            // Disconnect the UIA provider while the window and its state still
            // exist — the same defensive detach the overlay applies.
            crate::accessibility::detach_hwnd_provider(hwnd);
            if !state_ptr.is_null() {
                (*state_ptr).on_destroy();
            }
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn dispatch_tray_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    match message {
        WM_TRAY => {
            let event = lparam.0 as u32;
            if event == WM_RBUTTONUP {
                // The menu owns its window-state borrows itself: the
                // modal loop must never run under this frame's borrow.
                show_tray_menu(hwnd);
            } else if event == WM_LBUTTONDOWN || (event == WM_LBUTTONDBLCLK && !state_ptr.is_null()) {
                // Left-click opens the tracking window :
                // the habitual single-click gesture gets a response instead
                // of silence. A double click then fires this twice —
                // `show_window` is idempotent (restore/foreground of an
                // already-visible window), which is the accepted trade for
                // not adding a defer timer that delays the single click.
                if !state_ptr.is_null() {
                    (*state_ptr).show_window();
                }
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn dispatch_settings_provider_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    match message {
        WM_SETTINGS_SNAPSHOT_MSG => {
            // A UIA provider thread asked for a fresh Settings snapshot. The
            // UI thread is the only one allowed to read the window-state box,
            // so it builds the snapshot here; the requesting thread waits on
            // the event this build signals.
            if !state_ptr.is_null() {
                build_settings_ui_snapshot(hwnd);
            }
            LRESULT(0)
        }
        WM_SETTINGS_FOCUS_MSG => {
            // A provider SetFocus arrived from a UIA thread; move the focus
            // here, on the owner thread.
            if !state_ptr.is_null() {
                focus_setting_at_body(
                    hwnd,
                    wparam.0,
                    setting_sub_from_tag(lparam.0 as i32).unwrap_or(SettingSub::None),
                );
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

#[allow(unsafe_op_in_unsafe_fn)]
unsafe fn dispatch_nc_destroy_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    state_ptr: *mut MainWindowState,
) -> LRESULT {
    match message {
        WM_NCDESTROY => {
            // Explicit timer kills before the handle becomes invalid — OS
            // auto-kills on DestroyWindow, but explicit makes teardown
            // reviewable and suppresses one stray fire.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(Some(hwnd), TIMER_LOGS_ID);
                let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(Some(hwnd), TIMER_TOOLTIPS_ID);
                let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(Some(hwnd), IDLE_ART_TIMER_ID);
                let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(Some(hwnd), TIMER_OPENED_ID);
                let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(Some(hwnd), TRAY_RETRY_TIMER_ID);
            }
            // Stop any in-flight Copy logs worker before the state box is
            // released; its completion slot is shared and stays safe.
            if !state_ptr.is_null() {
                (*state_ptr).cancel_logs_copy();
            }
            // Slot clear first, box second — the canonical order every window
            // applies via the shared helper.
            release_window_state(hwnd, state_ptr);
            // Drop the shared snapshot so a provider that outlives the window
            // can no longer read window data; its next request fails to post
            // and degrades to empty answers. Same teardown contract as the
            // overlay's name-cell null (accessibility::clear_uia_provider_state).
            crate::accessibility::clear_uia_provider_state(&SETTINGS_UI_SNAPSHOT);
            DefWindowProcW(hwnd, message, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

// ────────────────────────────────────────────────────────────────────────────
// Accessibility: the Settings pane is owner-drawn, so UI Automation
// needs an explicit fragment provider. These free functions read the window
// state by `HWND` (the provider runs on UIA's thread, not the wndproc borrow)
// and hand the live layout/focus to `accessibility::settings_provider`.
// ────────────────────────────────────────────────────────────────────────────

/// Human-readable label for a settings row, matching the painted text.
fn setting_label(id: SettingId) -> &'static str {
    match id {
        SettingId::Notifications => "Track pills",
        SettingId::Duration => "Duration",
        SettingId::RespectSystemDuration => "Respect system message duration",
        SettingId::StartOnLogin => "Start on login",
        SettingId::CloseToTray => "Close to tray",
        SettingId::AllowedApps => "Allowed apps",
        SettingId::MetrolistCoverFallback => "Metrolist cover fallback",
        SettingId::Layout => "Layout",
        SettingId::Position => "Expanded Position",
        SettingId::SeparateCompact => "Compact Position follows Expanded Position",
        SettingId::CompactPosition => "Compact Position",
        SettingId::DismissOnHover => "Dismiss on hover",
        SettingId::ExpandCompactOnHover => "Expand compact on hover",
        SettingId::HideForAutoCompactSources => "Hide Persistent Compact Pill for Auto-compact Apps",
        SettingId::ExcludeFromCapture => "Exclude from screen capture",
        SettingId::ClickThrough => "Click-through",
        SettingId::FadePersistentPill
        | SettingId::GlassEffect
        | SettingId::GlassBlur
        | SettingId::GlassOpacity
        | SettingId::GlassGuide => visual_setting_label(id),
        SettingId::PinnedSource => "Pinned source",
        SettingId::Monitor => "Monitor",
        SettingId::ShowSample => "Preview track pill",
        SettingId::CopyLogs => "Logs",
        SettingId::OpenConfig => "Config",
        SettingId::AutoCompactApps => "Auto-compact apps",
    }
}

/// Whether the row is an ON/OFF toggle (versus a button or segmented control).
fn setting_is_toggle(id: SettingId) -> bool {
    matches!(
        id,
        SettingId::Notifications
            | SettingId::RespectSystemDuration
            | SettingId::StartOnLogin
            | SettingId::CloseToTray
            | SettingId::MetrolistCoverFallback
            | SettingId::SeparateCompact
            | SettingId::DismissOnHover
            | SettingId::ExpandCompactOnHover
            | SettingId::HideForAutoCompactSources
            | SettingId::FadePersistentPill
            | SettingId::ExcludeFromCapture
            | SettingId::ClickThrough
            | SettingId::GlassEffect
    )
}

/// The UIA name a settings row answers with — the label alone when the
/// value is empty, else "Label: value". Single source for both the
/// provider (`settings_children_from`) and the name-changed announcements,
/// so the announced name can never drift from what a client would read.
fn setting_row_name(id: SettingId, cfg: &Config) -> String {
    let value = setting_value(id, cfg);
    if value.is_empty() {
        setting_label(id).to_string()
    } else {
        format!("{}: {}", setting_label(id), value)
    }
}

/// The current displayed value text for a row (used to build the UIA name).
fn setting_value(id: SettingId, cfg: &Config) -> String {
    match id {
        SettingId::Notifications => on_off(cfg.behavior.notifications_enabled),
        SettingId::RespectSystemDuration => on_off(cfg.overlay.respect_system_message_duration),
        SettingId::StartOnLogin => on_off(cfg.behavior.start_on_login),
        SettingId::CloseToTray => on_off(cfg.behavior.close_to_tray),
        SettingId::MetrolistCoverFallback => on_off(cfg.behavior.metrolist_cover_fallback),
        // Polarity is inverted from the persisted field: "ON" means the Compact
        // pill follows the Expanded position (field `false`).
        SettingId::SeparateCompact => on_off(!cfg.overlay.compact_position_separate),
        SettingId::DismissOnHover => on_off(cfg.overlay.dismiss_on_hover),
        SettingId::ExpandCompactOnHover => on_off(cfg.overlay.expand_compact_on_hover),
        SettingId::HideForAutoCompactSources => on_off(cfg.behavior.hide_for_auto_compact_sources),
        SettingId::ExcludeFromCapture => on_off(cfg.overlay.exclude_from_capture),
        SettingId::ClickThrough => on_off(cfg.overlay.click_through),
        SettingId::FadePersistentPill
        | SettingId::GlassEffect
        | SettingId::GlassBlur
        | SettingId::GlassOpacity
        | SettingId::GlassGuide => visual_setting_value(id, cfg),
        // No pin is spelled out (like the empty Auto-compact list) so the UIA
        // name never reads a bare "Pinned source:".
        SettingId::PinnedSource => cfg.behavior.pinned_source.clone().unwrap_or_else(|| "None".into()),
        // The configured duration, plus the same "(system Ns)" suffix the
        // painted row shows when the system preference wins — a screen
        // reader must not hide the reason the configured value is not the
        // effective one.
        SettingId::Duration => {
            let prefs = crate::winutil::system_preferences();
            let effective = crate::config::effective_display_duration(
                cfg.overlay.duration_ms,
                prefs.message_duration_ms,
                cfg.overlay.respect_system_message_duration,
            );
            if effective > cfg.overlay.duration_ms {
                format!(
                    "{} (system {})",
                    format_duration_label(cfg.overlay.duration_ms),
                    format_duration_label(effective)
                )
            } else {
                format_duration_label(cfg.overlay.duration_ms)
            }
        }
        // The painted row is the bare "Preview track pill" button.
        SettingId::ShowSample => String::new(),
        // The Layout row is a segmented control: the painted row carries no
        // value text (the segments show it), so the UIA name is the label
        // alone — never a Rust Debug spelling.
        SettingId::Layout => String::new(),
        // Same spellings the painted row uses — routed through the same
        // helper the paint calls, so the two can never drift.
        SettingId::Monitor => monitor_label(cfg, crate::overlay::enumerate_displays_cached().len()),
        SettingId::Position => position_label(cfg),
        SettingId::CompactPosition => compact_position_label(cfg),
        // An empty allow-list means every source is allowed; an empty
        // auto-compact list means none. The painted values lead with the
        // fullscreen coverage; the UIA value mirrors them word for word.
        SettingId::AllowedApps => {
            if cfg.behavior.media_sources.is_empty() {
                "All".into()
            } else {
                cfg.behavior.media_sources.join(", ")
            }
        }
        SettingId::AutoCompactApps => {
            if cfg.behavior.auto_compact_sources.is_empty() {
                "Full screen apps".into()
            } else {
                format!("Full screen apps, {}", cfg.behavior.auto_compact_sources.join(", "))
            }
        }
        // Sub-button order matches the painted buttons (open on the left).
        SettingId::CopyLogs => "Open logs / Copy logs".into(),
        SettingId::OpenConfig => "Open config / Restart app".into(),
    }
}

/// The current toggle state for a row, when it is a toggle.
fn setting_toggle_on(id: SettingId, cfg: &Config) -> bool {
    match id {
        SettingId::Notifications => cfg.behavior.notifications_enabled,
        SettingId::RespectSystemDuration => cfg.overlay.respect_system_message_duration,
        SettingId::StartOnLogin => cfg.behavior.start_on_login,
        SettingId::CloseToTray => cfg.behavior.close_to_tray,
        SettingId::MetrolistCoverFallback => cfg.behavior.metrolist_cover_fallback,
        SettingId::SeparateCompact => !cfg.overlay.compact_position_separate,
        SettingId::DismissOnHover => cfg.overlay.dismiss_on_hover,
        SettingId::ExpandCompactOnHover => cfg.overlay.expand_compact_on_hover,
        SettingId::HideForAutoCompactSources => cfg.behavior.hide_for_auto_compact_sources,
        SettingId::ExcludeFromCapture => cfg.overlay.exclude_from_capture,
        SettingId::ClickThrough => cfg.overlay.click_through,
        SettingId::FadePersistentPill => cfg.overlay.fade_persistent_pill,
        SettingId::GlassEffect => cfg.overlay.glass_effect,
        _ => false,
    }
}

/// The toggle value spelling for UIA names: matches the painted rows'
/// "ON"/"OFF" exactly, so what a screen reader announces is word-for-word
/// what the screen shows.
fn on_off(value: bool) -> String {
    if value { "ON" } else { "OFF" }.into()
}

/// The Settings content rectangle (client coordinates) for the provider's root
/// bounding box. Null-safe for a state-less window.
pub(crate) fn settings_content_rect(hwnd: HWND) -> RECT {
    let (client_w, client_h) = client_size(hwnd);
    let scale = unsafe { GetDpiForWindow(hwnd).max(96) } as f32 / 96.0;
    let sidebar_w = (SIDEBAR_W * scale).round() as i32;
    RECT {
        left: sidebar_w,
        top: 0,
        right: client_w,
        bottom: client_h,
    }
}

/// An immutable picture of the Settings pane for UI Automation. Built on the
/// UI thread (the only thread that may read the window-state box) and shared
/// by `Arc`; provider threads read this snapshot instead of the live state,
/// so their reads can never race the UI thread's writes or deref a box that
/// teardown already freed. Every field is owned, so the snapshot stays valid
/// even after the window is gone.
#[derive(Clone, Default)]
pub(crate) struct SettingsUiSnapshot {
    /// Every focusable control with the fields the provider answers from.
    pub children: Vec<crate::accessibility::SettingChild>,
    /// The currently focused (hovered) control, if any.
    pub focus: Option<(usize, SettingSub)>,
}

/// The id of the thread that owns the window state. Set once at startup;
/// provider helpers use it to detect calls that already run on the UI thread
/// (those read the state directly — a posted request would never be
/// processed by the very thread making it).
static UI_THREAD_ID: OnceLock<u32> = OnceLock::new();

/// The last Settings snapshot the UI thread built, tagged with a strictly
/// increasing build generation. Provider threads wait — bounded — for a
/// generation newer than the one they saw before posting their request, so a
/// read is never answered with a build that predates its own request. The UI
/// thread replaces the slot wholesale under the lock, so a reader always
/// sees one complete snapshot.
///
/// The UI thread is the **only** writer: stores are serialized and strictly
/// monotonic in generation, and the WM_NCDESTROY clear is the terminal write
/// (no store can follow a destroyed window), so the guarded-write question —
/// a stale writer clobbering a newer value — never arises; provider threads
/// only ever read clones of the Arc.
static SETTINGS_UI_SNAPSHOT: Mutex<Option<(u64, Arc<SettingsUiSnapshot>)>> = Mutex::new(None);

/// How long a provider thread waits for the UI thread to rebuild the
/// snapshot. The rebuild normally lands within the same scheduler quantum as
/// the posted message (~1 ms); the bound only bites when the UI thread is
/// wedged or the window is tearing down, and assistive tech must never be
/// stalled indefinitely by either.
const SETTINGS_SNAPSHOT_WAIT_MS: u64 = 250;

/// Signals a requesting provider thread that a fresh snapshot is stored.
/// Auto-reset: one waiter wakes per build; later waiters time out and read
/// the slot, which still holds a complete snapshot.
fn settings_snapshot_event() -> HANDLE {
    // The handle value is inert data — the object it names is kernel-owned and
    // safely shared — so the Send+Sync wrapper is sound for the static.
    struct SnapshotEvent(HANDLE);
    unsafe impl Send for SnapshotEvent {}
    unsafe impl Sync for SnapshotEvent {}
    static EVENT: OnceLock<SnapshotEvent> = OnceLock::new();
    EVENT
        .get_or_init(|| SnapshotEvent(unsafe { CreateEventW(None, false, false, None).unwrap_or_default() }))
        .0
}

/// Records the thread that owns the windows, so provider helpers can tell
/// whether they already run on it. Called from `main` before any window is
/// created.
pub(crate) fn mark_ui_thread() {
    let _ = UI_THREAD_ID.set(unsafe { GetCurrentThreadId() });
}

fn on_ui_thread() -> bool {
    UI_THREAD_ID
        .get()
        .is_some_and(|id| *id == unsafe { GetCurrentThreadId() })
}

/// When the UI thread last stored a Settings snapshot. Provider queries
/// arriving within `SNAPSHOT_STALENESS` share that build instead of forcing
/// one rebuild per property: a Narrator tree walk over N controls would
/// otherwise cost N full rebuilds plus a UI-thread round trip each.
static LAST_SNAPSHOT_BUILD: Mutex<Option<Instant>> = Mutex::new(None);
/// How long a stored snapshot may be served without a rebuild. Bounds how
/// far a UIA answer can lag a settings change; short enough to be
/// imperceptible next to the provider round trip itself.
const SNAPSHOT_STALENESS: Duration = Duration::from_millis(150);

/// Stores a snapshot under the next generation and wakes any thread waiting
/// for a build.
fn store_settings_ui_snapshot(snapshot: Arc<SettingsUiSnapshot>) {
    let mut slot = SETTINGS_UI_SNAPSHOT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let generation = slot.as_ref().map(|(generation, _)| *generation + 1).unwrap_or(1);
    *slot = Some((generation, snapshot));
    drop(slot);
    *LAST_SNAPSHOT_BUILD
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Instant::now());
    // Best-effort: a failed signal only costs a waiting thread its next poll
    // slice before it reads the slot anyway.
    unsafe {
        let _ = SetEvent(settings_snapshot_event());
    }
}

/// The generation of the newest stored build, or 0 when none was ever built.
/// A waiter captures it before posting its request and then waits for a
/// strictly newer generation, so a stale signal can never satisfy it.
fn snapshot_generation() -> u64 {
    SETTINGS_UI_SNAPSHOT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
        .map(|(generation, _)| *generation)
        .unwrap_or(0)
}

/// The newest stored build, or None when nothing was ever built (no window,
/// or teardown cleared it). Clones the Arc so the caller never holds the
/// lock.
fn snapshot_slot() -> Option<(u64, Arc<SettingsUiSnapshot>)> {
    SETTINGS_UI_SNAPSHOT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// The last complete snapshot, or an empty default when none was ever built.
/// A provider must degrade to empty answers, never crash.
fn current_settings_ui_snapshot() -> Arc<SettingsUiSnapshot> {
    snapshot_slot().map(|(_, snapshot)| snapshot).unwrap_or_default()
}

/// Builds the snapshot from the live window state. Only ever called on the
/// UI thread, which owns the box; returns an empty snapshot when the window
/// state is gone.
fn build_settings_ui_snapshot(hwnd: HWND) -> Arc<SettingsUiSnapshot> {
    let state = crate::winutil::window_state::<MainWindowState>(hwnd);
    let snapshot = if state.is_null() {
        SettingsUiSnapshot::default()
    } else {
        let state = unsafe { &*state };
        SettingsUiSnapshot {
            children: settings_children_from(state, hwnd),
            focus: state.settings_keyboard_focus,
        }
    };
    let snapshot = Arc::new(snapshot);
    store_settings_ui_snapshot(snapshot.clone());
    snapshot
}

/// The snapshot to answer a provider call with. On the UI thread the live
/// state is read directly; anywhere else the UI thread is asked (by message)
/// to rebuild it. The answer is returned once a build strictly newer than
/// the request lands — the posted message is what triggers it — or, after a
/// bounded wait, a failed post, or a window that is gone, from the last
/// complete build. The window-state box is never dereferenced off the UI
/// thread, and assistive tech is never stalled beyond the bound.
fn settings_ui_snapshot(hwnd: HWND) -> Arc<SettingsUiSnapshot> {
    if on_ui_thread() {
        return build_settings_ui_snapshot(hwnd);
    }
    // Freshness sharing: a snapshot built within the staleness window is
    // served directly, so a burst of provider queries (one per property of
    // one control) costs one UI-thread rebuild instead of one per query.
    // Every answer still resolves against a complete build; the tolerance
    // only bounds how far it can lag a settings change.
    let built_recently = LAST_SNAPSHOT_BUILD
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .is_some_and(|t| t.elapsed() < SNAPSHOT_STALENESS);
    if built_recently && snapshot_slot().is_some() {
        return current_settings_ui_snapshot();
    }
    let wanted = snapshot_generation();
    let event = settings_snapshot_event();
    let posted = unsafe { post_message(hwnd, WM_SETTINGS_SNAPSHOT_MSG, WPARAM(0), LPARAM(0)) };
    let deadline = Instant::now() + Duration::from_millis(SETTINGS_SNAPSHOT_WAIT_MS);
    while posted.is_ok() && !event.0.is_null() {
        // The UI thread's answer may already be stored (or a concurrent
        // request's answer — any build newer than ours is equally valid).
        if let Some((generation, snapshot)) = snapshot_slot().as_ref()
            && *generation > wanted
        {
            return Arc::clone(snapshot);
        }
        // The window is gone; the posted message was discarded and no build
        // will ever land.
        if !unsafe { is_window(hwnd) } {
            break;
        }
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        // Short slices so a destroyed window is noticed promptly; a signal
        // wakes the wait immediately.
        let slice = deadline.saturating_duration_since(now).as_millis().min(50) as u32;
        unsafe { WaitForSingleObject(event, slice) };
    }
    current_settings_ui_snapshot()
}

/// The current keyboard focus, as the provider uses it for `HasKeyboardFocus`.
/// Null-safe: no window state means no focus.
pub(crate) fn settings_focus(hwnd: HWND) -> Option<(usize, SettingSub)> {
    settings_ui_snapshot(hwnd).focus
}

/// A stable small tag per `SettingSub` variant, used to derive UIA runtime ids
/// that survive provider rebuilds. Distinct variants get distinct tags; the
/// `Seg`/`Anchor` indices fold into the same tag space via their payload.
/// Layouts today never exceed a handful of segments or anchors; a row that
/// would overflow the 16-slot tag space is a programming error, so it panics
/// here instead of silently colliding with another control's runtime id.
pub(crate) fn setting_sub_tag(sub: SettingSub) -> i32 {
    match sub {
        SettingSub::None => 0x00,
        SettingSub::Reset => 0x10,
        SettingSub::Adjust => 0x11,
        SettingSub::Open => 0x20,
        SettingSub::Copy => 0x21,
        SettingSub::OpenConfig => 0x22,
        SettingSub::ReloadConfig => 0x23,
        SettingSub::Seg(i) => {
            assert!(i <= 0x0F, "a settings row cannot exceed 16 segments");
            0x40 + i as i32
        }
        SettingSub::Anchor(i) => {
            assert!(i <= 0x0F, "a settings row cannot exceed 16 anchor targets");
            0x50 + i as i32
        }
    }
}

/// The stable UIA runtime id for one focusable Settings control. Same
/// (row, sub) always maps to the same non-zero id.
pub(crate) fn setting_runtime_id(row_index: usize, sub: SettingSub) -> i32 {
    ((row_index as i32) << 8) | 0x80 | setting_sub_tag(sub)
}

/// Inverse of `setting_sub_tag` for the tags this app encodes. Unknown tags
/// (a corrupt or foreign activation message) map to `None`, so a message can
/// never be decoded into a control that does not exist.
pub(crate) fn setting_sub_from_tag(tag: i32) -> Option<SettingSub> {
    match tag {
        0x00 => Some(SettingSub::None),
        0x10 => Some(SettingSub::Reset),
        0x11 => Some(SettingSub::Adjust),
        0x20 => Some(SettingSub::Open),
        0x21 => Some(SettingSub::Copy),
        0x22 => Some(SettingSub::OpenConfig),
        0x23 => Some(SettingSub::ReloadConfig),
        0x40..=0x4F => Some(SettingSub::Seg((tag - 0x40) as usize)),
        0x50..=0x5F => Some(SettingSub::Anchor((tag - 0x50) as usize)),
        _ => None,
    }
}

/// Snapshot of the focusable Settings controls for the UIA provider. Null-safe:
/// an empty list means "nothing to expose". Answered from the UI-thread
/// snapshot; the caller never dereferences the window-state box itself.
pub(crate) fn settings_accessibility_children(hwnd: HWND) -> Vec<crate::accessibility::SettingChild> {
    settings_ui_snapshot(hwnd).children.clone()
}

/// Materializes the focusable Settings controls from a live window state.
/// UI-thread only — `build_settings_ui_snapshot` calls it while holding the
/// state the UI thread owns.
fn settings_children_from(state: &MainWindowState, hwnd: HWND) -> Vec<crate::accessibility::SettingChild> {
    let scale = unsafe { GetDpiForWindow(hwnd).max(96) } as f32 / 96.0;
    let (client_w, _) = client_size(hwnd);
    let sidebar_w = (SIDEBAR_W * scale).round() as i32;
    let pad = (PAD * scale) as i32;
    let cfg = state.cfg();
    // Row index -> SettingId (headers are not rows).
    let row_ids: Vec<SettingId> = state
        .settings_items(sidebar_w, client_w, pad, scale, 0)
        .items
        .iter()
        .filter_map(|it| match it {
            SettingsItem::Row { id, .. } => Some(*id),
            _ => None,
        })
        .collect();
    state
        .settings_focus_targets(sidebar_w, client_w, pad, scale)
        .into_iter()
        .map(|t| {
            let (name, control_type, toggle) = match row_ids.get(t.row_index).copied() {
                Some(id) => {
                    let name = setting_row_name(id, &cfg);
                    let control_type = if setting_is_toggle(id) {
                        UIA_CheckBoxControlTypeId
                    } else {
                        UIA_ButtonControlTypeId
                    };
                    let toggle = if setting_is_toggle(id) {
                        Some(setting_toggle_on(id, &cfg))
                    } else {
                        None
                    };
                    (name, control_type, toggle)
                }
                None => ("Setting".to_string(), UIA_ButtonControlTypeId, None),
            };
            // The bounds are the control's EXACT interaction rectangle from
            // the shared layout model (never a fabricated box): UIA bounds
            // equal the clickable visual target, so hit-testing and Narrator
            // agree with the painted control and adjacent segments cannot
            // overlap in UIA space.
            crate::accessibility::SettingChild {
                row_index: t.row_index,
                sub: t.sub,
                rect: t.rect,
                name,
                control_type,
                toggle,
                runtime_id: setting_runtime_id(t.row_index, t.sub),
            }
        })
        .collect()
}

/// The row index (rows only, matching the UIA child enumeration and the
/// click handler's count) of the settings row for `id` in the current
/// layout, or None when the row is not laid out. Used to raise name-changed
/// events from the async picker-result paths, where the click-time row is
/// no longer in scope.
fn settings_row_bounds(state: &MainWindowState, hwnd: HWND, id: SettingId) -> Option<(usize, RECT)> {
    let scale = unsafe { GetDpiForWindow(hwnd).max(96) } as f32 / 96.0;
    let (client_w, _) = client_size(hwnd);
    let sidebar_w = (SIDEBAR_W * scale).round() as i32;
    let pad = (PAD * scale) as i32;
    let mut row_index = 0usize;
    for item in &state
        .settings_items(sidebar_w, client_w, pad, scale, state.settings_scroll_y)
        .items
    {
        if let SettingsItem::Row { id: item_id, rect } = item {
            if *item_id == id {
                return Some((row_index, *rect));
            }
            row_index += 1;
        }
    }
    None
}

fn settings_row_index(state: &MainWindowState, hwnd: HWND, id: SettingId) -> Option<usize> {
    settings_row_bounds(state, hwnd, id).map(|(row_index, _)| row_index)
}

/// Raises the UIA focus-changed event for the Settings control the keyboard
/// cursor moved onto, so assistive tech follows the same focus the window
/// paints. No UIA client listening is normal, so failures log at debug level.
fn raise_settings_focus_event(hwnd: HWND, focus: Option<(usize, SettingSub)>) {
    let Some((row, sub)) = focus else {
        return;
    };
    if hwnd.0.is_null() {
        return;
    }
    if let Some(provider) = crate::accessibility::settings_child_provider(hwnd, row, sub)
        && let Err(error) = unsafe { UiaRaiseAutomationEvent(&provider, UIA_AutomationFocusChangedEventId) }
    {
        debug!("raising the settings focus-changed UIA event failed: {error}");
    }
}

/// The sub-control a value-change announcement is raised against: the
/// row's first focusable child as laid out right now. Toggle and
/// button rows expose their whole control as one `None` child, but segmented
/// rows (duration, layout, monitor, position anchors) expose only their
/// individual `Seg(n)` segments — raising against the literal `None` there
/// resolves no provider and silently drops the announcement even though the
/// docs promise it. Resolving from the live children keeps the raised
/// element identical to an element the client already sees.
fn settings_announce_sub(hwnd: HWND, row_index: usize) -> SettingSub {
    settings_accessibility_children(hwnd)
        .into_iter()
        .find(|child| child.row_index == row_index)
        .map(|child| child.sub)
        .unwrap_or(SettingSub::None)
}

/// Raises the UIA toggle property-changed event for a Settings row whose ON/OFF
/// value just flipped. `before`/`after` are the displayed toggle states.
fn raise_settings_toggle_event(hwnd: HWND, row_index: usize, before: bool, after: bool) {
    if hwnd.0.is_null() || before == after {
        return;
    }
    let sub = settings_announce_sub(hwnd, row_index);
    let Some(provider) = crate::accessibility::settings_child_provider(hwnd, row_index, sub) else {
        return;
    };
    let old = windows::Win32::System::Variant::VARIANT::from(if before { ToggleState_On.0 } else { ToggleState_Off.0 });
    let new = windows::Win32::System::Variant::VARIANT::from(if after { ToggleState_On.0 } else { ToggleState_Off.0 });
    if let Err(error) =
        unsafe { UiaRaiseAutomationPropertyChangedEvent(&provider, UIA_ToggleToggleStatePropertyId, &old, &new) }
    {
        debug!("raising the settings toggle UIA event failed: {error}");
    }
}

/// Raises the UIA name property-changed event for a Settings control whose
/// displayed name just changed — the settings-pane analogue of the pill's
/// name-changed raise. The accessible name embeds the current value
/// ("Label: value"), so a value change is a name change; announcing it keeps
/// a screen reader tracking the focused control in sync with what the pane
/// shows after the rebuild. Same fresh-provider-per-event pattern as the
/// toggle event; failures log at debug level.
fn raise_settings_name_changed(hwnd: HWND, row_index: usize, before: &str, after: &str) {
    if hwnd.0.is_null() || before == after {
        return;
    }
    let sub = settings_announce_sub(hwnd, row_index);
    let Some(provider) = crate::accessibility::settings_child_provider(hwnd, row_index, sub) else {
        return;
    };
    let old = windows::Win32::System::Variant::VARIANT::from(BSTR::from(before));
    let new = windows::Win32::System::Variant::VARIANT::from(BSTR::from(after));
    if let Err(error) = unsafe { UiaRaiseAutomationPropertyChangedEvent(&provider, UIA_NamePropertyId, &old, &new) } {
        debug!("raising the settings name-changed UIA event failed: {error}");
    }
}

/// Applies a picker result to a settings row and announces the row's new
/// name when the displayed value actually changed. Captures the row's name
/// (and index) before `apply` runs, applies it, then raises name-changed —
/// a no-op when the row is not laid out or the confirmed result left the
/// value unchanged.
fn apply_and_announce_settings_row(
    state: &mut MainWindowState,
    hwnd: HWND,
    id: SettingId,
    apply: impl FnOnce(&mut MainWindowState),
) {
    let row = settings_row_index(state, hwnd, id);
    let before = row.map(|_| setting_row_name(id, &state.cfg()));
    apply(state);
    if let (Some(row), Some(before)) = (row, before) {
        raise_settings_name_changed(hwnd, row, &before, &setting_row_name(id, &state.cfg()));
    }
}

/// Pushes a worker control command into the latest-value control mailbox
/// and posts a best-effort wake-up hint onto the merged signal channel. The
/// worker never polls the shared config anymore, so every behavior change
/// made here must be pushed, or the worker would keep its stale snapshot
/// until the next restart. The mailbox never drops: it keeps the newest
/// value per command kind until the worker drains it at its next
/// event-loop turn — even when a saturated signal queue drops the wake-up
/// (that only costs latency), and even across worker restarts (the mailbox
/// is shared, and a replacement worker drains what its predecessor left).
fn push_control(mailbox: &Arc<Mutex<ControlMailbox>>, wake_tx: &SyncSender<Signal>, command: ControlCommand) {
    mailbox
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push(command);
    let _ = wake_tx.try_send(Signal::ControlWake);
}

/// Moves the keyboard focus to a control (used by the provider's SetFocus and
/// Invoke/Toggle). Reuses the focus path including auto-scroll, so the control
/// stays on screen. The focus state lives in the window-state box, which only
/// the UI thread may touch: on the UI thread the move happens in place,
/// anywhere else it is handed off by message.
pub(crate) fn focus_setting_at(hwnd: HWND, row_index: usize, sub: SettingSub) {
    if on_ui_thread() {
        focus_setting_at_body(hwnd, row_index, sub);
        return;
    }
    let tag = setting_sub_tag(sub);
    let _ = unsafe { post_message(hwnd, WM_SETTINGS_FOCUS_MSG, WPARAM(row_index), LPARAM(tag as isize)) };
}

/// The UI-thread half of `focus_setting_at`; runs on the thread that owns the
/// window state (either directly, or via `WM_SETTINGS_FOCUS_MSG`).
fn focus_setting_at_body(hwnd: HWND, row_index: usize, sub: SettingSub) {
    let state = crate::winutil::window_state::<MainWindowState>(hwnd);
    if state.is_null() {
        return;
    }
    let state = unsafe { &mut *state };
    let (client_w, client_h) = client_size(hwnd);
    let scale = unsafe { GetDpiForWindow(hwnd).max(96) } as f32 / 96.0;
    let sidebar_w = (SIDEBAR_W * scale).round() as i32;
    let pad = (PAD * scale) as i32;
    // Clamp the live scroll offset before deriving targets, so a stale offset
    // after a pane/resize change cannot make validation or recentering use
    // coordinates from outside the reachable document range.
    state.sync_settings_scroll(client_w, client_h);
    // Commit hover only when the pair exists in the live layout: a stale
    // provider snapshot (taken before a settings change removed the row) or
    // a crafted message must not leave hover pointing at a control that does
    // not exist. Mirrors the strict validation on the activate path.
    let targets = state.settings_focus_targets(sidebar_w, client_w, pad, scale);
    let Some(target) = targets
        .iter()
        .find(|t| t.row_index == row_index && t.sub == sub)
        .copied()
    else {
        return;
    };
    state.apply_settings_focus(hwnd, client_w, client_h, scale, target.row_index, target.sub, target.cy);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_menu_fixed_ids_never_intrude_into_the_display_range() {
        // Display entries own the id namespace from MENU_MONITOR_DISPLAY_BASE
        // upward; a fixed command id landing inside that range would be
        // mis-dispatched as a display switch (or vice versa) once enough
        // displays are attached — exactly the Display 5 → Custom-Duration /
        // Display 7 → Preview collisions the old 1023 base produced.
        let fixed = [
            MENU_OPEN_ID,
            MENU_NOTIFY_ID,
            MENU_AUTOSTART_ID,
            MENU_CLOSE_TRAY_ID,
            MENU_QUIT_ID,
            MENU_DURATION_2S,
            MENU_DURATION_3S,
            MENU_DURATION_5S,
            MENU_DURATION_10S,
            MENU_MONITOR_ACTIVE,
            MENU_MONITOR_PRIMARY,
            MENU_LAYOUT_EXPANDED,
            MENU_LAYOUT_COMPACT,
            MENU_LAYOUT_AUTO,
            MENU_LAYOUT_PERSISTENT_COMPACT,
            MENU_DURATION_CUSTOM,
            MENU_PREVIEW_NOTIFY_ID,
        ];
        for id in fixed {
            assert!(
                id < MENU_MONITOR_DISPLAY_BASE,
                "fixed tray id {id} intrudes into the display-entry range starting at {MENU_MONITOR_DISPLAY_BASE}"
            );
        }
    }

    #[test]
    fn tray_setting_commands_map_to_shared_settings_actions() {
        // Every tray command that changes a setting must resolve to the same
        // SettingId/SettingAction that the Settings pane dispatches, so the
        // tray handler can reuse perform_setting_action's validation and UIA
        // notification tail. Open and Quit stay tray-only commands.
        assert_eq!(tray_setting_action(MENU_OPEN_ID, 4), None);
        assert_eq!(tray_setting_action(MENU_QUIT_ID, 4), None);
        assert_eq!(
            tray_setting_action(MENU_PREVIEW_NOTIFY_ID, 4),
            Some((SettingId::ShowSample, SettingAction::ShowSample))
        );
        assert_eq!(
            tray_setting_action(MENU_NOTIFY_ID, 4),
            Some((SettingId::Notifications, SettingAction::ToggleNotifications))
        );
        assert_eq!(
            tray_setting_action(MENU_AUTOSTART_ID, 4),
            Some((SettingId::StartOnLogin, SettingAction::ToggleStartOnLogin))
        );
        assert_eq!(
            tray_setting_action(MENU_CLOSE_TRAY_ID, 4),
            Some((SettingId::CloseToTray, SettingAction::ToggleCloseToTray))
        );
        for (command, expected) in [
            (MENU_DURATION_2S, 2000),
            (MENU_DURATION_3S, 3000),
            (MENU_DURATION_5S, 5000),
            (MENU_DURATION_10S, 10000),
        ] {
            assert_eq!(
                tray_setting_action(command, 4),
                Some((SettingId::Duration, SettingAction::SetDuration(expected)))
            );
        }
        assert_eq!(
            tray_setting_action(MENU_DURATION_CUSTOM, 4),
            Some((SettingId::Duration, SettingAction::CustomDuration))
        );
        assert_eq!(
            tray_setting_action(MENU_MONITOR_ACTIVE, 4),
            Some((SettingId::Monitor, SettingAction::SetMonitor(MonitorMode::ActiveWindow)))
        );
        assert_eq!(
            tray_setting_action(MENU_MONITOR_PRIMARY, 4),
            Some((SettingId::Monitor, SettingAction::SetMonitor(MonitorMode::Primary)))
        );
        for (command, mode) in [
            (MENU_LAYOUT_EXPANDED, LayoutMode::Expanded),
            (MENU_LAYOUT_COMPACT, LayoutMode::Compact),
            (MENU_LAYOUT_AUTO, LayoutMode::Auto),
            (MENU_LAYOUT_PERSISTENT_COMPACT, LayoutMode::PersistentCompact),
        ] {
            assert_eq!(
                tray_setting_action(command, 4),
                Some((SettingId::Layout, SettingAction::SetLayout(mode)))
            );
        }
        // Display entries resolve only inside the live display count; a
        // command past the last enumerated display is ignored rather than
        // selecting a nonexistent monitor index.
        assert_eq!(
            tray_setting_action(MENU_MONITOR_DISPLAY_BASE, 2),
            Some((SettingId::Monitor, SettingAction::SetMonitor(MonitorMode::Index(0))))
        );
        assert_eq!(
            tray_setting_action(MENU_MONITOR_DISPLAY_BASE + 1, 2),
            Some((SettingId::Monitor, SettingAction::SetMonitor(MonitorMode::Index(1))))
        );
        assert_eq!(tray_setting_action(MENU_MONITOR_DISPLAY_BASE + 2, 2), None);
        assert_eq!(tray_setting_action(MENU_MONITOR_DISPLAY_BASE, 0), None);
    }

    #[test]
    fn tray_retry_backoff_doubles_to_a_sixty_second_cap() {
        assert_eq!(tray_retry_delay_ms(1), 2000);
        assert_eq!(tray_retry_delay_ms(2), 4000);
        assert_eq!(tray_retry_delay_ms(3), 8000);
        assert_eq!(tray_retry_delay_ms(4), 16000);
        assert_eq!(tray_retry_delay_ms(5), 32000);
        assert_eq!(tray_retry_delay_ms(6), 60000, "the schedule caps at 60 s");
        assert_eq!(
            tray_retry_delay_ms(12),
            60000,
            "the cap holds to the end of the schedule"
        );
    }

    /// A uniquely-named temporary directory removed on drop, so the
    /// settings-save regression can run the full save path against a temp
    /// config instead of touching live `%APPDATA%`.
    struct TempDir {
        dir: std::path::PathBuf,
    }

    impl TempDir {
        fn new(tag: &str) -> Self {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!("winglance-mainwin-{tag}-{}-{stamp}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self { dir }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn failed_save_shows_a_persistent_banner_cleared_by_a_later_successful_save() {
        use crate::config::test_hooks;
        // The save path must run against a temp file, never live %APPDATA%.
        let guard = TempDir::new("save-fail-banner");
        let config_path = guard.dir.join("config.toml");
        std::fs::write(&config_path, "overlay.duration_ms = 4000\n").unwrap();
        let _ = test_hooks::CONFIG_PATH_OVERRIDE.set(config_path.clone());

        let config = Config::load().expect("the temp config must load");
        let mut state = MainWindowState::new(
            Arc::new(RwLock::new(config)),
            EventQueue::default(),
            HWND::default(),
            HINSTANCE::default(),
            {
                let (tx, _rx) = std::sync::mpsc::sync_channel(1);
                tx
            },
            Arc::new(Mutex::new(ControlMailbox::default())),
        );
        let disk_before = std::fs::read(&config_path).unwrap();

        // A failed save: the in-memory change applies, the disk does not move,
        // and the persistent SaveFailed banner appears (category Other for the
        // injected non-OS error).
        test_hooks::set_fail_next_save(&config_path);
        state.mutate_config(|c| c.overlay.duration_ms = 5000);
        assert_eq!(state.config_status, Some(ConfigStatus::SaveFailed(SaveFailKind::Other)));
        assert_eq!(state.cfg().overlay.duration_ms, 5000, "the change applies in memory");
        assert_eq!(
            std::fs::read(&config_path).unwrap(),
            disk_before,
            "disk bytes must be untouched after a failed save"
        );

        // The banner is part of the Settings layout whenever the pane is
        // (re)shown, exactly like the Conflict banner — pane hide/show never
        // clears the status (only persist_change writes it).
        let with_banner = MainWindowState::build_settings_layout(
            100,
            800,
            16,
            1.0,
            0,
            Some(ConfigStatus::SaveFailed(SaveFailKind::Other)),
        );
        assert!(
            with_banner
                .items
                .iter()
                .any(|i| matches!(i, SettingsItem::Banner { .. })),
            "the SaveFailed status must render a banner when the pane is shown"
        );
        assert!(with_banner.content_extent > 800, "the banner adds document height");

        // The banner persists across further failed saves.
        test_hooks::set_fail_next_save(&config_path);
        state.mutate_config(|c| c.overlay.duration_ms = 6000);
        assert_eq!(
            state.config_status,
            Some(ConfigStatus::SaveFailed(SaveFailKind::Other)),
            "a second failed save must not clear the banner"
        );

        // A later successful save writes the disk and clears the banner.
        state.mutate_config(|c| c.overlay.duration_ms = 7000);
        assert_eq!(state.config_status, None, "a successful save clears the banner");
        let reloaded: Config = toml::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert_eq!(reloaded.overlay.duration_ms, 7000, "the successful save persists");
    }

    /// Reads the BSTR payload of a VT_BSTR VARIANT. The layout is the
    /// windows 0.62 generated `VARIANT` (VARIANT -> VARIANT_0 ->
    /// VARIANT_0_0, whose `bstrVal` union field holds a `ManuallyDrop<BSTR>`)
    /// — pinned here so the name assertions don't depend on the crate's
    /// feature-gated `TryFrom<&VARIANT> for BSTR` conversion.
    fn variant_bstr(variant: &windows::Win32::System::Variant::VARIANT) -> String {
        use windows::Win32::System::Variant::VT_BSTR;
        unsafe {
            let v = &variant.Anonymous.Anonymous;
            assert_eq!(v.vt, VT_BSTR, "expected a BSTR variant");
            // `bstrVal` is a union field (VARIANT_0_0_0), so reading it is
            // unsafe; it holds a ManuallyDrop<BSTR> for a VT_BSTR value.
            let bstr: BSTR = (*v.Anonymous.bstrVal).clone();
            bstr.to_string()
        }
    }

    #[test]
    fn retained_settings_provider_resolves_live_state_and_degrades_after_teardown() {
        // Acceptance: one provider retained across a toggle, a
        // scroll/DPI rebuild, and teardown must answer the CURRENT name,
        // toggle state, focus, and bounds on every query — and unavailable
        // (empty) state after the snapshot is cleared, never stale window
        // data. The provider resolves by (row, sub) identity against the
        // generation-tagged snapshot, so the same COM object tracks every
        // change.
        use std::convert::TryFrom;
        use windows::Win32::UI::Accessibility::{
            IRawElementProviderFragment, IToggleProvider, ToggleState_Off, ToggleState_On,
            UIA_HasKeyboardFocusPropertyId, UIA_NamePropertyId, UIA_TogglePatternId,
        };
        use windows::core::Interface;
        let _guard = SNAPSHOT_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        crate::accessibility::clear_uia_provider_state(&SETTINGS_UI_SNAPSHOT);

        let make_child = |toggle: bool, rect: RECT| crate::accessibility::SettingChild {
            row_index: 3,
            sub: SettingSub::None,
            rect,
            name: format!("Track pills: {}", if toggle { "On" } else { "Off" }),
            control_type: UIA_CheckBoxControlTypeId,
            toggle: Some(toggle),
            runtime_id: setting_runtime_id(3, SettingSub::None),
        };
        // Snapshot 1: toggle ON, control at rect A.
        let rect_a = RECT {
            left: 100,
            top: 200,
            right: 300,
            bottom: 234,
        };
        store_settings_ui_snapshot(Arc::new(SettingsUiSnapshot {
            children: vec![make_child(true, rect_a)],
            focus: None,
        }));

        // Retain ONE provider (UIA core holds it across every later change).
        let provider = crate::accessibility::settings_child_provider(HWND::default(), 3, SettingSub::None)
            .expect("the control must exist in snapshot 1");
        let fragment: IRawElementProviderFragment = provider.cast().unwrap();
        // The windows 0.62 COM interface methods are `unsafe fn`.
        let toggle: IToggleProvider = unsafe { provider.GetPatternProvider(UIA_TogglePatternId) }
            .unwrap()
            .cast()
            .unwrap();

        // Snapshot 1 answers: ON, rect A, current name.
        assert_eq!(unsafe { toggle.ToggleState() }.unwrap().0, ToggleState_On.0);
        let bounds = unsafe { fragment.BoundingRectangle() }.unwrap();
        assert_eq!(
            (bounds.left, bounds.top, bounds.width, bounds.height),
            (100.0, 200.0, 200.0, 34.0),
            "bounds must be the exact rect from the snapshot"
        );
        assert_eq!(
            variant_bstr(&unsafe { provider.GetPropertyValue(UIA_NamePropertyId) }.unwrap()),
            "Track pills: On"
        );

        // The toggle flips and a scroll/DPI rebuild moves the control (rect
        // B): the SAME retained provider must now answer OFF at rect B.
        let rect_b = RECT {
            left: 40,
            top: 40,
            right: 240,
            bottom: 74,
        };
        store_settings_ui_snapshot(Arc::new(SettingsUiSnapshot {
            children: vec![make_child(false, rect_b)],
            focus: None,
        }));
        assert_eq!(
            unsafe { toggle.ToggleState() }.unwrap().0,
            ToggleState_Off.0,
            "no stale toggle state"
        );
        let bounds = unsafe { fragment.BoundingRectangle() }.unwrap();
        assert_eq!(
            (bounds.left, bounds.top, bounds.width, bounds.height),
            (40.0, 40.0, 200.0, 34.0),
            "no stale bounds after the layout change"
        );
        assert_eq!(
            variant_bstr(&unsafe { provider.GetPropertyValue(UIA_NamePropertyId) }.unwrap()),
            "Track pills: Off",
            "no stale name after the toggle"
        );

        // Keyboard focus tracks the live focus cell.
        store_settings_ui_snapshot(Arc::new(SettingsUiSnapshot {
            children: vec![make_child(false, rect_b)],
            focus: Some((3, SettingSub::None)),
        }));
        let focused: bool =
            bool::try_from(&unsafe { provider.GetPropertyValue(UIA_HasKeyboardFocusPropertyId) }.unwrap()).unwrap();
        assert!(focused, "HasKeyboardFocus must follow the live focus cell");

        // Teardown (WM_NCDESTROY clears the snapshot): the SAME retained
        // provider must degrade to unavailable answers, never stale window
        // data.
        crate::accessibility::clear_uia_provider_state(&SETTINGS_UI_SNAPSHOT);
        assert_eq!(
            unsafe { toggle.ToggleState() }.unwrap().0,
            ToggleState_Off.0,
            "no stale toggle state after teardown"
        );
        assert_eq!(
            unsafe { fragment.BoundingRectangle() }.unwrap().width,
            0.0,
            "no stale bounds after teardown"
        );
        assert_eq!(
            variant_bstr(&unsafe { provider.GetPropertyValue(UIA_NamePropertyId) }.unwrap()),
            "",
            "no stale name after teardown"
        );
        let focused: bool =
            bool::try_from(&unsafe { provider.GetPropertyValue(UIA_HasKeyboardFocusPropertyId) }.unwrap()).unwrap();
        assert!(!focused, "no focus after teardown");
        assert!(
            unsafe { provider.GetPatternProvider(UIA_TogglePatternId) }.is_err(),
            "no patterns after teardown"
        );
    }

    #[test]
    fn setting_row_name_pins_the_provider_name_format() {
        // The name-changed raise and the provider both build names through
        // setting_row_name; these golden strings pin the "Label: value"
        // format and the value spellings, so any drift — a format change, a
        // re-spelled value, a reordered label — fails here and becomes a
        // conscious, reviewed edit.
        let mut cfg = Config::default();

        // Toggles: label + ON/OFF, word-for-word the painted values.
        cfg.behavior.notifications_enabled = true;
        assert_eq!(setting_row_name(SettingId::Notifications, &cfg), "Track pills: ON");
        cfg.behavior.notifications_enabled = false;
        assert_eq!(setting_row_name(SettingId::Notifications, &cfg), "Track pills: OFF");
        cfg.overlay.dismiss_on_hover = true;
        assert_eq!(
            setting_row_name(SettingId::DismissOnHover, &cfg),
            "Dismiss on hover: ON"
        );
        cfg.overlay.exclude_from_capture = false;
        assert_eq!(
            setting_row_name(SettingId::ExcludeFromCapture, &cfg),
            "Exclude from screen capture: OFF"
        );
        cfg.overlay.exclude_from_capture = true;
        assert_eq!(
            setting_row_name(SettingId::ExcludeFromCapture, &cfg),
            "Exclude from screen capture: ON"
        );
        cfg.overlay.click_through = false;
        assert_eq!(setting_row_name(SettingId::ClickThrough, &cfg), "Click-through: OFF");
        cfg.overlay.click_through = true;
        assert_eq!(setting_row_name(SettingId::ClickThrough, &cfg), "Click-through: ON");
        cfg.behavior.metrolist_cover_fallback = false;
        assert_eq!(
            setting_row_name(SettingId::MetrolistCoverFallback, &cfg),
            "Metrolist cover fallback: OFF"
        );
        assert!(!setting_toggle_on(SettingId::MetrolistCoverFallback, &cfg));
        cfg.behavior.metrolist_cover_fallback = true;
        assert_eq!(
            setting_row_name(SettingId::MetrolistCoverFallback, &cfg),
            "Metrolist cover fallback: ON"
        );
        assert!(setting_toggle_on(SettingId::MetrolistCoverFallback, &cfg));

        // Formatted values. Duration mirrors the painted row: the configured
        // value, plus the "(system Ns)" suffix when the system preference
        // wins — computed through the same expression, so the assertion is
        // machine-independent.
        cfg.overlay.duration_ms = 5000;
        cfg.overlay.respect_system_message_duration = true;
        let prefs = crate::winutil::system_preferences();
        let effective = crate::config::effective_display_duration(
            cfg.overlay.duration_ms,
            prefs.message_duration_ms,
            cfg.overlay.respect_system_message_duration,
        );
        let expected_duration = if effective > cfg.overlay.duration_ms {
            format!(
                "Duration: {} (system {})",
                format_duration_label(cfg.overlay.duration_ms),
                format_duration_label(effective)
            )
        } else {
            format!("Duration: {}", format_duration_label(cfg.overlay.duration_ms))
        };
        assert_eq!(setting_row_name(SettingId::Duration, &cfg), expected_duration);
        // The Layout row is a segmented control: the painted row carries no
        // value text, so the UIA name is the label alone (never a Rust
        // Debug spelling).
        cfg.overlay.layout = LayoutMode::PersistentCompact;
        assert_eq!(setting_row_name(SettingId::Layout, &cfg), "Layout");
        cfg.overlay.monitor = MonitorMode::ActiveWindow;
        assert_eq!(
            setting_row_name(SettingId::Monitor, &cfg),
            "Monitor: Active window",
            "the UIA name uses the painted spelling, not the Debug format"
        );

        // Position: the anchor label when uncustomized, custom coords when set.
        cfg.overlay.position_x = None;
        cfg.overlay.position_y = None;
        assert_eq!(
            setting_row_name(SettingId::Position, &cfg),
            "Expanded Position: top-center"
        );
        cfg.overlay.position_x = Some(120);
        cfg.overlay.position_y = Some(80);
        assert_eq!(
            setting_row_name(SettingId::Position, &cfg),
            "Expanded Position: Custom (120, 80)"
        );

        // List rows: the empty-list spellings and a populated list, word for
        // word what the painted row shows.
        cfg.behavior.media_sources = vec![];
        assert_eq!(setting_row_name(SettingId::AllowedApps, &cfg), "Allowed apps: All");
        cfg.behavior.media_sources = vec!["spotify".to_string()];
        assert_eq!(setting_row_name(SettingId::AllowedApps, &cfg), "Allowed apps: spotify");
        cfg.behavior.auto_compact_sources = vec![];
        assert_eq!(
            setting_row_name(SettingId::AutoCompactApps, &cfg),
            "Auto-compact apps: Full screen apps"
        );

        // Pin: None spelled out, or the pin name.
        cfg.behavior.pinned_source = None;
        assert_eq!(setting_row_name(SettingId::PinnedSource, &cfg), "Pinned source: None");
        cfg.behavior.pinned_source = Some("spotify".to_string());
        assert_eq!(
            setting_row_name(SettingId::PinnedSource, &cfg),
            "Pinned source: spotify"
        );
    }

    #[test]
    fn setting_sub_tag_round_trips_through_from_tag() {
        // The UIA focus handoff encodes a control into the message payload via
        // setting_sub_tag and decodes it with setting_sub_from_tag; every
        // variant (including the payload-carrying segments and anchors) must
        // survive the round trip.
        let variants = [
            SettingSub::None,
            SettingSub::Reset,
            SettingSub::Adjust,
            SettingSub::Open,
            SettingSub::Copy,
            SettingSub::OpenConfig,
            SettingSub::ReloadConfig,
            SettingSub::Seg(0),
            SettingSub::Seg(3),
            SettingSub::Anchor(0),
            SettingSub::Anchor(5),
        ];
        for variant in variants {
            assert_eq!(
                setting_sub_from_tag(setting_sub_tag(variant)),
                Some(variant),
                "tag round trip must preserve the control"
            );
        }
        // An unknown tag (a message from a newer build) is rejected as `None`
        // so a foreign message can never name a control that does not exist.
        assert_eq!(setting_sub_from_tag(0x7F), None);
    }

    /// Serializes the tests that touch the shared `SETTINGS_UI_SNAPSHOT`
    /// static: `concurrent_teardown_never_strands_a_provider_read` storms it
    /// from many threads, and `snapshot_generation_advances_with_each_store`
    /// asserts exact generation arithmetic — without the lock they race each
    /// other's interleaved writes on the same static.
    static SNAPSHOT_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn settings_snapshot_defaults_to_empty_when_nothing_is_stored() {
        // A provider asked before the UI thread ever built a snapshot (or after
        // teardown cleared it) must degrade to empty answers, never crash.
        // (The snapshot built by `snapshot_generation_advances_with_each_store`
        // is also empty, so the assertion holds regardless of test order.)
        let snapshot = current_settings_ui_snapshot();
        assert!(snapshot.children.is_empty());
        assert!(snapshot.focus.is_none());
    }

    #[test]
    fn snapshot_generation_advances_with_each_store() {
        let _serialize = SNAPSHOT_TEST_LOCK.lock().unwrap();
        // Each stored build gets a strictly newer generation, so a waiter
        // that captured the old one can tell a fresh build from a stale one.
        let first = Arc::new(SettingsUiSnapshot::default());
        store_settings_ui_snapshot(first);
        let before = snapshot_generation();
        assert!(before > 0, "the first store must land on a non-zero generation");
        store_settings_ui_snapshot(Arc::new(SettingsUiSnapshot::default()));
        assert!(snapshot_generation() > before, "each build must advance the generation");
        // The slot always holds the newest build, tagged with that generation.
        let (generation, stored) = snapshot_slot().expect("a snapshot is stored");
        assert_eq!(generation, snapshot_generation());
        assert!(stored.children.is_empty());
    }

    #[test]
    fn concurrent_teardown_never_strands_a_provider_read() {
        let _serialize = SNAPSHOT_TEST_LOCK.lock().unwrap();
        // Teardown (WM_NCDESTROY) clears the shared snapshot via
        // clear_uia_provider_state while provider threads read it. The
        // storm races a fresh build against the clear, and an injector
        // poisons the lock mid-read. Every reader must finish — recovering
        // the poison through the production read pattern — so a teardown
        // can never strand a provider read.
        use std::time::{Duration, Instant};
        let deadline = Instant::now() + Duration::from_millis(400);

        // Readers: the provider threads. Half use the post-teardown read
        // (current_settings_ui_snapshot); half go through the full
        // settings_ui_snapshot entry, whose post to a gone window fails and
        // falls back to the same slot read.
        let mut readers = Vec::new();
        for use_full_path in [false, true] {
            for _ in 0..4 {
                readers.push(std::thread::spawn(move || {
                    let mut reads = 0usize;
                    while Instant::now() < deadline {
                        if use_full_path {
                            let _ = settings_ui_snapshot(HWND::default());
                        } else {
                            let _ = current_settings_ui_snapshot();
                        }
                        reads += 1;
                    }
                    reads
                }));
            }
        }

        // Builder: stores a fresh build like build_settings_ui_snapshot.
        let builder = std::thread::spawn(move || {
            while Instant::now() < deadline {
                store_settings_ui_snapshot(Arc::new(SettingsUiSnapshot::default()));
            }
        });

        // Teardown: clears the slot like WM_NCDESTROY.
        let teardown = std::thread::spawn(move || {
            while Instant::now() < deadline {
                crate::accessibility::clear_uia_provider_state(&SETTINGS_UI_SNAPSHOT);
            }
        });

        // Poison injector: panics while holding the lock mid-read, so every
        // later lock in the storm must go through the recovery path. Bounded
        // so the panic hook's stderr output stays small.
        let injector = std::thread::spawn(move || {
            let mut injections = 0u32;
            while injections < 8 && Instant::now() < deadline {
                let _ = std::panic::catch_unwind(|| {
                    let _guard = SETTINGS_UI_SNAPSHOT.lock().unwrap();
                    std::thread::sleep(Duration::from_millis(1));
                    panic!("injected poison while holding the snapshot lock");
                });
                injections += 1;
            }
            injections
        });

        // All threads must terminate: a reader stranded on the poisoned lock
        // would hang these joins forever.
        for handle in readers {
            let _ = handle.join().expect("a provider read must never be stranded");
        }
        builder.join().expect("the builder must finish");
        teardown.join().expect("the teardown must finish");
        injector.join().expect("the injector must finish");

        // Teardown wins in the end: one final clear empties the slot and the
        // production read degrades to the empty default.
        crate::accessibility::clear_uia_provider_state(&SETTINGS_UI_SNAPSHOT);
        assert!(snapshot_slot().is_none());
        assert!(current_settings_ui_snapshot().children.is_empty());
    }

    fn track(title: &str) -> TrackInfo {
        TrackInfo {
            title: title.into(),
            artist: "The Artist".into(),
            album: "The Album".into(),
            album_artist: String::new(),
            subtitle: String::new(),
            artwork: None,
            decoded_art: None,
            app_icon: None,
            source_app: "Spotify".into(),
            duration_secs: None,
            track_number: None,
            track_count: None,
            genre: None,
            ..TrackInfo::default()
        }
    }

    #[test]
    fn metadata_refresh_keeps_stored_state_and_detail_truthful() {
        let mut state = headless_main_window_state();
        let mut first = track("Song");
        first.playback_state = Some(PlaybackState::Playing);
        state.add_track(first);
        assert_eq!(state.history.len(), 1);
        assert_eq!(state.history.entries[0].state, PlaybackState::Playing);

        // Same media refreshes in place with a changed playback state and new
        // metadata: the stored entry must agree with the cells and the tooltip
        // detail, not keep the old state while only repainting the row. Genre
        // is not a `same_media` discriminator, so this is an update rather
        // than a new-media row.
        let mut refreshed = track("Song");
        refreshed.genre = Some("Rock".into());
        refreshed.playback_state = Some(PlaybackState::Paused);
        state.add_track(refreshed);

        assert_eq!(state.history.len(), 1, "refresh must not append a duplicate row");
        let entry = &state.history.entries[0];
        assert_eq!(entry.state, PlaybackState::Paused);
        assert_eq!(
            entry.cells,
            history_cell_texts(&entry.track, &entry.at_label, PlaybackState::Paused)
        );
        assert_eq!(entry.track.genre.as_deref(), Some("Rock"));
        assert_eq!(entry.cells[7], "Rock");
        let detail = entry_detail(entry);
        assert!(detail.lines().next().is_some_and(|line| line.contains("Paused")));
        assert!(detail.lines().any(|line| line == "Rock"));
        assert!(detail.lines().any(|line| line == "The Album"));
    }

    fn activity(title: &str, artist: &str, state: PlaybackState) -> CurrentActivity {
        let mut track = track(title);
        track.artist = artist.into();
        CurrentActivity {
            track,
            state,
            meta_line: String::new(),
            art_blit: None,
            art_fingerprint: None,
            art_decode_failed: false,
            icon_blit: None,
        }
    }

    #[test]
    fn tray_tip_describes_the_current_track_and_playback_state() {
        // State prefix, fallbacks for a missing track or artist,
        // control-character collapsing, and the shell's UTF-16 tip cap.
        for (state, prefix) in [
            (PlaybackState::Playing, "Playing"),
            (PlaybackState::NowPlaying, "Playing"),
            (PlaybackState::Paused, "Paused"),
            (PlaybackState::Stopped, "Stopped"),
        ] {
            let current = activity("Song", "Artist", state);
            assert_eq!(tray_tip_for(Some(&current)), format!("{prefix}: Song — Artist"));
        }
        assert_eq!(tray_tip_for(None), TRAY_TIP_FALLBACK);

        // A blank title keeps the fallback; a blank artist drops the em dash.
        let blank = activity("   ", "Artist", PlaybackState::Playing);
        assert_eq!(tray_tip_for(Some(&blank)), TRAY_TIP_FALLBACK);
        let no_artist = activity("Song", "  ", PlaybackState::Playing);
        assert_eq!(tray_tip_for(Some(&no_artist)), "Playing: Song");

        // Control characters collapse to one line.
        let multi = activity("Line one\nLine two", "Artist", PlaybackState::Playing);
        assert_eq!(tray_tip_for(Some(&multi)), "Playing: Line one Line two — Artist");

        // Each emoji is two UTF-16 units; a byte- or char-based cap that
        // landed mid-pair would leave a lone surrogate for the shell to read.
        let long = activity(&"😀".repeat(200), "", PlaybackState::Playing);
        let tip = tray_tip_for(Some(&long));
        assert!(tip.ends_with('…'));
        assert_eq!(tip.encode_utf16().count(), TRAY_TIP_MAX_CHARS - 1);
    }

    #[test]
    fn truncate_utf16_keeps_whole_code_points_and_the_ellipsis() {
        assert_eq!(truncate_utf16("abcdef", 4), "abc…");
        assert_eq!(truncate_utf16("abc", 4), "abc");
        assert_eq!(truncate_utf16("abc", 0), "");
        assert_eq!(truncate_utf16("😀😀", 3), "😀…");
        assert_eq!(truncate_utf16("😀😀", 2), "…");
    }

    #[test]
    fn tray_menu_card_builds_two_lines_and_caps_both() {
        // The card's first line carries state + title, the second carries the
        // reported detail fields; both lines are capped independently.
        let rock = activity("Rock & Roll", "AC/DC", PlaybackState::Playing);
        let card = tray_menu_card(Some(&rock)).expect("card");
        assert_eq!(card.title, "Playing: Rock & Roll");
        assert_eq!(card.detail, "AC/DC · Spotify");
        assert_eq!(tray_menu_card(None), None);
        let blank = activity("", "Artist", PlaybackState::Playing);
        assert_eq!(tray_menu_card(Some(&blank)), None);

        // Unreported fields are omitted; a reported duration is shown.
        let mut full = activity("Song", "Artist", PlaybackState::Paused);
        full.track.source_app = SourceIdentity::default();
        full.track.duration_secs = Some(245);
        let card = tray_menu_card(Some(&full)).expect("card");
        assert_eq!(card.title, "Paused: Song");
        assert_eq!(card.detail, "Artist · 4:05");

        let long = activity(&"x".repeat(300), &"y".repeat(300), PlaybackState::Paused);
        let card = tray_menu_card(Some(&long)).expect("card");
        assert!(card.title.ends_with('…'));
        assert_eq!(card.title.encode_utf16().count(), TRAY_MENU_HEADER_MAX_CHARS);
        assert!(card.detail.ends_with('…'));
        assert_eq!(card.detail.encode_utf16().count(), TRAY_MENU_HEADER_MAX_CHARS);
    }

    #[test]
    fn history_column_rects_matches_paint_arithmetic_and_collapses_gracefully() {
        // 96 DPI, wide row: fixed columns take their scaled width, the
        // flexible shares divide the remainder proportionally, and the last
        // share-less column (SOURCE) absorbs the rounding remainder. Seams
        // must tile exactly: each column starts where the previous one ended
        // plus the gap.
        let scale = 1.0f32;
        let row = RECT {
            left: 0,
            top: 0,
            right: 1200,
            bottom: 18,
        };
        let rects = history_column_rects(&row, scale);
        assert_eq!(rects.len(), HISTORY_COLUMNS.len());
        let gap = (4.0 * scale) as i32;
        for pair in rects.windows(2) {
            assert_eq!(pair[0].right + gap, pair[1].left, "columns must tile with the gap");
        }
        assert_eq!((rects[0].left - row.left), (8.0 * scale) as i32);
        assert_eq!(row.right - rects.last().unwrap().right, (8.0 * scale) as i32);
        let duration = &HISTORY_COLUMNS[5];
        assert_eq!(duration.label, "DURATION", "column order sanity");
        // The DURATION width honors its share of the flexible pool
        // ((inner - fixed - gaps) derived from this row) and never drops
        // below its header-fit minimum.
        let flexible_pool =
            (row.right - row.left) - 2 * ((8.0 * scale) as i32) - ((78.0 + 44.0) * scale) as i32 - 8 * gap;
        let expected = ((flexible_pool as f32 * duration.share) as i32).max((duration.min_w * scale) as i32);
        assert_eq!(rects[5].right - rects[5].left, expected, "share-with-minimum width");
        // Every header fits: no column renders narrower than its minimum.
        for (index, rect) in rects.iter().enumerate() {
            let min = (HISTORY_COLUMNS[index]
                .min_w
                .max(HISTORY_COLUMNS[index].fixed_w.unwrap_or(0.0))
                * scale) as i32;
            assert!(
                rect.right - rect.left >= min,
                "column {index} renders at least its header-fit minimum"
            );
        }

        // Degenerate row: narrower than a single fixed column — the padded
        // interior collapses, so every rect renders zero-width (nothing
        // paints), never inverting.
        let tiny = RECT {
            left: 0,
            top: 0,
            right: 12,
            bottom: 18,
        };
        let rects = history_column_rects(&tiny, scale);
        for rect in &rects {
            assert_eq!(rect.right, rect.left, "clamped to zero width, never inverted");
        }

        // Extreme DPI: the same invariants hold at 200% — the row scales
        // with it (a 2x monitor doubles the window's pixel width), so the
        // columns still tile and every header still fits.
        let scaled_row = RECT {
            left: 0,
            top: 0,
            right: (1200.0 * 2.0) as i32,
            bottom: 18,
        };
        let rects = history_column_rects(&scaled_row, 2.0);
        for pair in rects.windows(2) {
            assert_eq!(pair[0].right + (4.0 * 2.0) as i32, pair[1].left, "tiled at 2x");
        }
        for (index, rect) in rects.iter().enumerate() {
            let min = (HISTORY_COLUMNS[index]
                .min_w
                .max(HISTORY_COLUMNS[index].fixed_w.unwrap_or(0.0))
                * 2.0) as i32;
            assert!(rect.right - rect.left >= min, "column {index} header fits at 2x");
        }
    }

    /// Reads one precomputed cell (the production paint indexes `cells`
    /// directly; this accessor keeps the column-indexed assertions
    /// readable). Out-of-range columns fall back to the source cell, the
    /// same fallback the old matcher's catch-all arm provided.
    fn history_cell_text(entry: &HistoryEntry, col: usize) -> String {
        entry
            .cells
            .get(col)
            .cloned()
            .unwrap_or_else(|| entry.cells[HISTORY_COL_SOURCE].clone())
    }

    #[test]
    fn history_cell_text_covers_every_column_and_skips_absent_fields() {
        // Full track: every reported column renders its value. The cells are
        // precomputed at construction, so the track is built completely
        // first.
        let mut full_track = track("Song");
        full_track.duration_secs = Some(225);
        full_track.track_number = Some(3);
        full_track.track_count = Some(12);
        full_track.genre = Some("Synthwave".into());
        let entry = HistoryEntry {
            id: 0,
            at: local_now(),
            at_label: "12:34:56".into(),
            cells: history_cell_texts(&full_track, "12:34:56", PlaybackState::NowPlaying),
            track: full_track,
            state: PlaybackState::NowPlaying,
            disposition: HistoryDisposition::Shown,
        };
        assert_eq!(history_cell_text(&entry, HISTORY_COL_TIME), "12:34:56");
        // The STATE cell paints the glyph; words live only in tooltips that
        // need them elsewhere.
        assert_eq!(history_cell_text(&entry, HISTORY_COL_STATE), "♪");
        assert_eq!(history_cell_text(&entry, 2), "Song");
        assert_eq!(history_cell_text(&entry, 5), "3:45");
        assert_eq!(history_cell_text(&entry, 6), "3/12");
        assert_eq!(history_cell_text(&entry, 7), "Synthwave");

        // Absent fields render empty so paint skips and the tooltip can
        // answer "no text" rather than a stale neighbor value.
        let bare_track = track("Song");
        let bare = HistoryEntry {
            cells: history_cell_texts(&bare_track, "12:34:56", PlaybackState::NowPlaying),
            track: bare_track,
            ..entry
        };
        assert_eq!(history_cell_text(&bare, 5), "");
        assert_eq!(history_cell_text(&bare, 7), "");
        // Out-of-range column falls back to the source app (last column).
        assert_eq!(history_cell_text(&bare, 99), "Spotify");
    }

    #[test]
    fn history_header_line_lists_all_columns_in_order() {
        assert_eq!(
            history_header_line(),
            "TIME | STATE | TITLE | ARTIST | ALBUM | DURATION | TRACK | GENRE | SOURCE"
        );
    }

    #[test]
    fn history_cell_tooltip_line_labels_values_and_unknowns() {
        let mut tooltip_track = track("Song");
        tooltip_track.genre = Some("Synthwave".into());
        let entry = HistoryEntry {
            id: 0,
            at: local_now(),
            at_label: "12:00:00".into(),
            cells: history_cell_texts(&tooltip_track, "12:00:00", PlaybackState::Paused),
            track: tooltip_track,
            state: PlaybackState::Paused,
            disposition: HistoryDisposition::Shown,
        };
        // A reported value reads "LABEL: value" (the cells were precomputed
        // with the genre set).
        assert_eq!(history_cell_tooltip_line(&entry, 7), "GENRE: Synthwave");
        // The state column spells the glyph out as a word.
        assert_eq!(history_cell_tooltip_line(&entry, HISTORY_COL_STATE), "STATE: Paused");
        // An unreported field says Unknown instead of the whole-row fallback.
        assert_eq!(history_cell_tooltip_line(&entry, 6), "TRACK: Unknown");
    }

    #[test]
    fn history_cell_at_x_answers_none_on_gaps_and_collapsed_cells() {
        // Build rects straight from the shared geometry so the test pins the
        // exact paint arithmetic.
        let row = RECT {
            left: 0,
            top: 0,
            right: 1200,
            bottom: 18,
        };
        let rects = history_column_rects(&row, 1.0);
        let gap = 4i32;

        // The center of each rect answers that column's index.
        for (index, rect) in rects.iter().enumerate() {
            if rect.right > rect.left {
                let middle = rect.left + (rect.right - rect.left) / 2;
                assert_eq!(
                    history_cell_at_x(&rects, middle),
                    Some(index),
                    "center of column {index}"
                );
            }
        }
        // Left edge inclusive, right edge exclusive.
        let first = &rects[0];
        assert_eq!(history_cell_at_x(&rects, first.left), Some(0));
        assert_eq!(
            history_cell_at_x(&rects, first.right),
            None,
            "right edge is a gap pixel"
        );

        // Every inter-column gap pixel answers None.
        for pair in rects.windows(2) {
            let gap_x = pair[0].right;
            assert_eq!(history_cell_at_x(&rects, gap_x + gap / 2), None, "gap between columns");
        }
        // Outside the padded interior: None.
        assert_eq!(history_cell_at_x(&rects, -1), None);

        // A fully collapsed column never claims its neighbor's pixels.
        let collapsed = vec![
            RECT {
                left: 0,
                top: 0,
                right: 50,
                bottom: 10,
            },
            RECT {
                left: 54,
                top: 0,
                right: 54,
                bottom: 10,
            },
            RECT {
                left: 58,
                top: 0,
                right: 100,
                bottom: 10,
            },
        ];
        assert_eq!(history_cell_at_x(&collapsed, 52), None, "collapsed cell is skipped");
        assert_eq!(history_cell_at_x(&collapsed, 60), Some(2));
    }

    #[test]
    fn settings_layout_is_a_pure_function_of_geometry_and_banner() {
        // The memoized `settings_items` wrapper keys on every input, so the
        // pure builder must depend only on (geometry, scroll, banner status):
        // identical inputs yield identical layouts, scroll shifts every rect
        // by exactly the offset without touching the extent, and the banner
        // is the only config-dependent item.
        fn first_row_top(layout: &SettingsLayout) -> i32 {
            layout
                .items
                .iter()
                .find_map(|item| match item {
                    SettingsItem::Row { rect, .. } => Some(rect.top),
                    _ => None,
                })
                .expect("the layout has rows")
        }
        let base = MainWindowState::build_settings_layout(100, 800, 16, 1.0, 0, None);
        let same = MainWindowState::build_settings_layout(100, 800, 16, 1.0, 0, None);
        let scrolled = MainWindowState::build_settings_layout(100, 800, 16, 1.0, 30, None);
        let banner = MainWindowState::build_settings_layout(100, 800, 16, 1.0, 0, Some(ConfigStatus::Conflict));
        assert_eq!(base.items.len(), same.items.len());
        assert_eq!(base.content_extent, same.content_extent);
        assert_eq!(
            first_row_top(&scrolled),
            first_row_top(&base) - 30,
            "scroll must shift every rect up by the offset"
        );
        assert_eq!(
            base.content_extent, scrolled.content_extent,
            "scroll must not affect the extent"
        );
        assert_eq!(
            banner.items.len(),
            base.items.len() + 1,
            "the banner is the only config-dependent item"
        );
        assert!(banner.content_extent > base.content_extent);
    }

    #[test]
    fn setting_runtime_ids_are_unique_stable_and_nonzero() {
        // Every (row, sub) pair a focus target can have maps to the same
        // non-zero id on every call, and distinct pairs never collide — UIA
        // clients key elements by runtime id across provider rebuilds.
        let subs = [
            SettingSub::None,
            SettingSub::Reset,
            SettingSub::Adjust,
            SettingSub::Open,
            SettingSub::Copy,
            SettingSub::OpenConfig,
            SettingSub::ReloadConfig,
            SettingSub::Seg(0),
            SettingSub::Seg(1),
            SettingSub::Seg(4),
            SettingSub::Anchor(0),
            SettingSub::Anchor(5),
            SettingSub::Anchor(8),
        ];
        let mut seen = std::collections::HashSet::new();
        for row in 0usize..32 {
            for sub in &subs {
                let id = setting_runtime_id(row, *sub);
                assert_ne!(id, 0, "runtime id must never be zero");
                assert_eq!(id, setting_runtime_id(row, *sub), "runtime id must be stable");
                assert!(seen.insert(id), "duplicate runtime id {id} for row {row}");
            }
        }
    }

    #[test]
    fn clamp_settings_scroll_stays_within_the_reachable_range() {
        // Content shorter than the viewport: no scrolling is possible.
        assert_eq!(clamp_settings_scroll(0, 400, 900), 0);
        assert_eq!(clamp_settings_scroll(500, 400, 900), 0);
        assert_eq!(clamp_settings_scroll(-200, 400, 900), 0);
        // Content taller than the viewport: offset is clamped to the bottom
        // (document bottom flush with viewport bottom) and never negative.
        assert_eq!(clamp_settings_scroll(0, 1200, 900), 0);
        assert_eq!(clamp_settings_scroll(100, 1200, 900), 100);
        assert_eq!(clamp_settings_scroll(5000, 1200, 900), 300);
        assert_eq!(clamp_settings_scroll(-50, 1200, 900), 0);
    }

    #[test]
    fn settings_layout_offsets_every_rect_by_the_scroll_and_reports_extent() {
        let state = MainWindowState::new(
            Arc::new(RwLock::new(Config::default())),
            EventQueue::default(),
            HWND::default(),
            HINSTANCE::default(),
            {
                let (tx, _rx) = std::sync::mpsc::sync_channel(1);
                tx
            },
            Arc::new(Mutex::new(ControlMailbox::default())),
        );
        let scale = 1.0;
        let client_w = 1000;
        let pad = (PAD * scale) as i32;
        let sidebar_w = (SIDEBAR_W * scale) as i32;
        let none = state.settings_items(sidebar_w, client_w, pad, scale, 0);
        let scrolled = state.settings_items(sidebar_w, client_w, pad, scale, 120);
        assert!(none.content_extent > 0);
        // Every row shifts up by exactly the scroll offset; geometry otherwise
        // is identical.
        let rows_none: Vec<_> = none
            .items
            .iter()
            .filter_map(|i| match i {
                SettingsItem::Row { rect, .. } => Some(rect.top),
                _ => None,
            })
            .collect();
        let rows_scrolled: Vec<_> = scrolled
            .items
            .iter()
            .filter_map(|i| match i {
                SettingsItem::Row { rect, .. } => Some(rect.top),
                _ => None,
            })
            .collect();
        assert_eq!(rows_none.len(), rows_scrolled.len());
        for (a, b) in rows_none.iter().zip(&rows_scrolled) {
            assert_eq!(*b, *a - 120);
        }
    }

    #[test]
    fn every_settings_focus_target_can_scroll_into_view() {
        // At every accepted DPI scale and the small/large client heights in the
        // tested viewport grid (768/900/1080 tall at 100/150/200% scale),
        // recentering on a focus target and clamping keeps that target inside
        // the visible band — so keyboard navigation can always bring a control
        // on screen.
        let state = MainWindowState::new(
            Arc::new(RwLock::new(Config::default())),
            EventQueue::default(),
            HWND::default(),
            HINSTANCE::default(),
            {
                let (tx, _rx) = std::sync::mpsc::sync_channel(1);
                tx
            },
            Arc::new(Mutex::new(ControlMailbox::default())),
        );
        let client_w = 1000;
        for scale in [1.0f32, 1.5, 2.0] {
            let pad = (PAD * scale) as i32;
            let sidebar_w = (SIDEBAR_W * scale).round() as i32;
            let extent = state.settings_content_extent(sidebar_w, client_w, pad, scale);
            let targets = state.settings_focus_targets(sidebar_w, client_w, pad, scale);
            assert!(!targets.is_empty(), "focus targets must exist at scale {scale}");
            for client_h in [768i32, 900, 1080] {
                for t in &targets {
                    let scroll = clamp_settings_scroll(t.cy - client_h / 2, extent, client_h);
                    let on_screen = t.cy - scroll;
                    assert!(
                        on_screen >= 0 && on_screen < client_h,
                        "target at cy={} not reachable at scale {scale}, client_h {client_h} (extent {extent})",
                        t.cy
                    );
                }
            }
        }
    }

    #[test]
    fn settings_focus_rects_are_exact_non_overlapping_and_lockstep_with_hit_testing() {
        // The UIA bounds are built from the focus rects, so these are the
        // Acceptance: at every DPI scale and narrow/wide client
        // widths, every focus rect is the exact clickable target (its center
        // hit-tests back to itself), no two rects overlap (UIA hit-testing
        // can never resolve to the wrong control), and a point just outside a
        // sub-control's edge never resolves to that control.
        let state = MainWindowState::new(
            Arc::new(RwLock::new(Config::default())),
            EventQueue::default(),
            HWND::default(),
            HINSTANCE::default(),
            {
                let (tx, _rx) = std::sync::mpsc::sync_channel(1);
                tx
            },
            Arc::new(Mutex::new(ControlMailbox::default())),
        );
        let overlap = |a: &RECT, b: &RECT| a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom;
        for scale in [1.0f32, 1.5, 2.0] {
            for client_w in [800i32, 1600] {
                let pad = (PAD * scale) as i32;
                let sidebar_w = (SIDEBAR_W * scale).round() as i32;
                let targets = state.settings_focus_targets(sidebar_w, client_w, pad, scale);
                assert!(!targets.is_empty(), "focus targets must exist at scale {scale}");
                for t in &targets {
                    assert!(
                        t.rect.right > t.rect.left && t.rect.bottom > t.rect.top,
                        "degenerate focus rect {:?} at scale {scale}, width {client_w}",
                        t.rect
                    );
                    assert_eq!(
                        (t.cx, t.cy),
                        ((t.rect.left + t.rect.right) / 2, (t.rect.top + t.rect.bottom) / 2),
                        "the click point must be the exact rect's center"
                    );
                    assert_eq!(
                        state.settings_hover_at(t.cx, t.cy, sidebar_w, client_w, pad, scale),
                        Some((t.row_index, t.sub)),
                        "the rect's center must hit-test back to the same control"
                    );
                }
                for (i, a) in targets.iter().enumerate() {
                    for b in targets.iter().skip(i + 1) {
                        assert!(
                            !overlap(&a.rect, &b.rect),
                            "overlapping focus rects at scale {scale}, width {client_w}: {:?} vs {:?}",
                            a.rect,
                            b.rect
                        );
                    }
                }
                // A point just outside a sub-control's right edge must never
                // resolve back to that control (hit-testing uses x < right,
                // so the rects are half-open — the painted edge belongs to
                // the control, the next pixel does not). Whole-row controls
                // are excluded: their rect is the row's control band, and a
                // point outside it is still inside the row, which
                // `settings_hover_at` reports as the same (row, None).
                for t in targets.iter().filter(|t| t.sub != SettingSub::None) {
                    let outside = (t.rect.right, (t.rect.top + t.rect.bottom) / 2);
                    let hit = state.settings_hover_at(outside.0, outside.1, sidebar_w, client_w, pad, scale);
                    assert_ne!(
                        hit,
                        Some((t.row_index, t.sub)),
                        "a point just outside {:?} must not hit it",
                        t.rect
                    );
                }
            }
        }
    }

    #[test]
    fn the_real_window_proc_survives_a_benign_message_without_a_window() {
        // Drive the actual ABI entry point with a no-op message on a
        // null window — the state pointer is null (guarded), so the body
        // falls through to DefWindowProcW. This pins the wrapper/body split:
        // the extern fn must stay the thin guarded shim.
        let result = unsafe { window_proc(HWND::default(), WM_NULL, WPARAM(0), LPARAM(0)) };
        assert_eq!(result.0, 0);
    }

    #[test]
    fn settings_state_text_reaches_the_aa_floor_and_the_focus_outline_reaches_3_to_1() {
        // The raw faint gray managed only ~4.0:1 against the surface;
        // the effective color set lifts it through the shared contrast
        // helper to the 4.5:1 AA floor, and the dedicated focus outline
        // clears the 3:1 non-text benchmark — both against the surface AND
        // the hover fill the outline can sit on.
        let colors = settings_colors_for(&crate::winutil::SystemPreferences::DEFAULT);
        let ratio = |a: [u8; 4], b: [u8; 4]| crate::overlay::contrast_ratio([a[0], a[1], a[2]], [b[0], b[1], b[2]]);
        assert!(
            ratio(colors.faint, colors.surface) >= 4.5,
            "faint {} vs surface",
            ratio(colors.faint, colors.surface)
        );
        assert!(
            ratio(colors.muted, colors.surface) >= 4.5,
            "muted {} vs surface",
            ratio(colors.muted, colors.surface)
        );
        assert!(
            ratio(colors.warn, colors.surface) >= 4.5,
            "warn {} vs surface",
            ratio(colors.warn, colors.surface)
        );
        assert!(ratio(colors.focus, colors.surface) >= 3.0);
        assert!(ratio(colors.focus, colors.hover) >= 3.0);
        // The raw constant documents why the lift exists.
        assert!(ratio(SETTINGS_FAINT, SETTINGS_SURFACE) < 4.5);
    }

    #[test]
    fn high_contrast_preferences_switch_the_settings_colors_to_system_values() {
        // A high-contrast preference replaces the fixed dark theme
        // with the live system window surface and re-derives every checked
        // color against it (the ratios still hold by construction).
        let mut prefs = crate::winutil::SystemPreferences::DEFAULT;
        prefs.high_contrast = true;
        let colors = settings_colors_for(&prefs);
        assert_eq!(colors.surface, crate::winutil::system_window_color());
        assert_ne!(colors.surface, SETTINGS_SURFACE);
        let ratio = |a: [u8; 4], b: [u8; 4]| crate::overlay::contrast_ratio([a[0], a[1], a[2]], [b[0], b[1], b[2]]);
        assert!(ratio(colors.faint, colors.surface) >= 4.5);
        assert!(ratio(colors.muted, colors.surface) >= 4.5);
        assert!(ratio(colors.focus, colors.surface) >= 3.0);
    }

    #[test]
    fn setting_labels_are_unique_and_values_non_empty() {
        // The UIA provider derives element names from label + value; a
        // duplicate or empty name would make controls indistinguishable to
        // Narrator.
        let cfg = Config::default();
        let ids = [
            SettingId::Notifications,
            SettingId::Duration,
            SettingId::StartOnLogin,
            SettingId::CloseToTray,
            SettingId::AllowedApps,
            SettingId::MetrolistCoverFallback,
            SettingId::Layout,
            SettingId::Position,
            SettingId::SeparateCompact,
            SettingId::CompactPosition,
            SettingId::DismissOnHover,
            SettingId::ExpandCompactOnHover,
            SettingId::HideForAutoCompactSources,
            SettingId::FadePersistentPill,
            SettingId::ExcludeFromCapture,
            SettingId::ClickThrough,
            SettingId::GlassEffect,
            SettingId::GlassBlur,
            SettingId::GlassOpacity,
            SettingId::GlassGuide,
            SettingId::PinnedSource,
            SettingId::Monitor,
            SettingId::ShowSample,
            SettingId::CopyLogs,
            SettingId::OpenConfig,
            SettingId::AutoCompactApps,
        ];
        let mut labels = std::collections::HashSet::new();
        for id in ids {
            assert!(!setting_label(id).is_empty());
            assert!(
                labels.insert(setting_label(id)),
                "duplicate label {}",
                setting_label(id)
            );
            // The Layout row (segmented control) and the Preview button
            // intentionally carry no painted value text — the UIA name is
            // the label alone, mirroring the paint.
            if !matches!(id, SettingId::Layout | SettingId::ShowSample) {
                assert!(
                    !setting_value(id, &cfg).is_empty(),
                    "empty value for {}",
                    setting_label(id)
                );
            }
        }
    }

    #[test]
    fn history_keeps_cap_and_order() {
        let mut history = History::new(3);
        for index in 0..5 {
            let track = track(&format!("Track {index}"));
            history.push(HistoryEntry {
                id: 0,
                at: local_now(),
                at_label: String::new(),
                cells: history_cell_texts(&track, "", PlaybackState::Playing),
                track,
                state: PlaybackState::Playing,
                disposition: HistoryDisposition::Shown,
            });
        }
        assert_eq!(history.len(), 3);
        // Newest first: the last pushed entry is at the front.
        let titles: Vec<_> = history.iter().map(|entry| entry.track.title.as_str()).collect();
        assert_eq!(titles, ["Track 4", "Track 3", "Track 2"]);
    }

    #[test]
    fn resolve_track_state_prefers_snapshot_then_source_cache() {
        // A new activity derives its state from the authoritative snapshot,
        // never by defaulting to Playing (which would mask a pause/stop that
        // rode the TrackChanged because the worker suppressed its paired state
        // event in the same batch).
        let spotify = SourceIdentity::for_test("spotify");
        let mk = |state: Option<PlaybackState>| TrackInfo {
            source_app: spotify.clone(),
            playback_state: state,
            ..TrackInfo::default()
        };
        let mut cache: HashMap<SourceIdentity, PlaybackState> = HashMap::new();
        cache.insert(spotify.clone(), PlaybackState::Paused);
        // Snapshot wins over the remembered source state.
        assert_eq!(
            MainWindowState::resolve_track_state(&mk(Some(PlaybackState::Stopped)), &cache),
            PlaybackState::Stopped
        );
        // A None snapshot falls through to the source cache.
        assert_eq!(
            MainWindowState::resolve_track_state(&mk(None), &cache),
            PlaybackState::Paused
        );
        // A None snapshot with no cache falls back to Playing.
        let empty: HashMap<SourceIdentity, PlaybackState> = HashMap::new();
        assert_eq!(
            MainWindowState::resolve_track_state(&mk(None), &empty),
            PlaybackState::Playing
        );
    }

    #[test]
    fn accent_from_art_uses_the_album_palette_and_falls_back() {
        let fallback = [240, 110, 155, 255];
        // No artwork, no worker palette: the configured accent stands in for
        // both.
        assert_eq!(accent_from_art(None, None, fallback), (fallback, fallback));
        // Truncated/garbage bytes (not pixel-aligned): same fallback.
        assert_eq!(
            accent_from_art(Some(&[0, 0, 255]), None, fallback),
            (fallback, fallback)
        );
        // A solid white cover (premultiplied BGRA) yields a palette: the
        // primary and secondary leave the pink fallback behind, and the
        // monochrome palette keeps both equal.
        let white: Vec<u8> = vec![255u8; 8 * 8 * 4];
        let (primary, secondary) = accent_from_art(Some(&white), None, fallback);
        assert_ne!(primary, fallback, "a cover must recolor the accent");
        assert_ne!(secondary, fallback, "a cover must recolor the secondary");
        assert_eq!(primary, secondary, "monochrome art keeps primary == secondary");
        // The worker's identity-stable palette wins over a re-derivation: the
        // primary still passes through the contrast guard against the
        // settings surface, the secondary passes untouched.
        let explicit = crate::palette::Palette {
            primary: [0x12, 0x34, 0x56, 0xFF],
            secondary: [0x65, 0x43, 0x21, 0xFF],
        };
        assert_eq!(
            accent_from_art(None, Some(explicit), fallback),
            (
                crate::overlay::ensure_contrast(explicit.primary, SETTINGS_SURFACE, crate::overlay::TEXT_CONTRAST_AA),
                explicit.secondary,
            )
        );
    }

    #[test]
    fn update_accent_follows_a_palette_only_change() {
        let mut state = MainWindowState::new(
            Arc::new(RwLock::new(Config::default())),
            EventQueue::default(),
            HWND::default(),
            HINSTANCE::default(),
            {
                let (tx, _rx) = std::sync::mpsc::sync_channel(1);
                tx
            },
            Arc::new(Mutex::new(ControlMailbox::default())),
        );
        let fallback = state.cfg().appearance.accent_color;
        let first = crate::palette::Palette {
            primary: [0x12, 0x34, 0x56, 0xFF],
            secondary: [0x65, 0x43, 0x21, 0xFF],
        };
        let second = crate::palette::Palette {
            primary: [0xAA, 0x11, 0x22, 0xFF],
            secondary: [0x33, 0xBB, 0x44, 0xFF],
        };
        let mut current = activity("Song", "Artist", PlaybackState::Playing);
        current.track.palette = Some(first);
        state.current = Some(current);
        state.update_accent();
        assert_eq!(
            (state.accent_color, state.accent_secondary),
            accent_from_art(None, Some(first), fallback),
            "the carried palette must colour the settings chrome"
        );

        // Art stays None while the effective palette changes: the gate must
        // not treat unchanged artwork as an unchanged accent.
        state.current.as_mut().unwrap().track.palette = Some(second);
        state.update_accent();
        assert_eq!(
            (state.accent_color, state.accent_secondary),
            accent_from_art(None, Some(second), fallback)
        );

        // The idle reset arrives as the same art=None with no palette: the
        // chrome must return to the configured accent.
        state.current.as_mut().unwrap().track.palette = None;
        state.update_accent();
        assert_eq!((state.accent_color, state.accent_secondary), (fallback, fallback));
    }

    #[test]
    fn history_keeps_disposition_with_newest_first() {
        let mut history = History::new(3);
        let track_a = track("Track A");
        history.push(HistoryEntry {
            id: 0,
            at: local_now(),
            at_label: String::new(),
            cells: history_cell_texts(&track_a, "", PlaybackState::Playing),
            track: track_a,
            state: PlaybackState::Playing,
            disposition: HistoryDisposition::Shown,
        });
        let track_b = track("Track B");
        history.push(HistoryEntry {
            id: 0,
            at: local_now(),
            at_label: String::new(),
            cells: history_cell_texts(&track_b, "", PlaybackState::Paused),
            track: track_b,
            state: PlaybackState::Paused,
            disposition: HistoryDisposition::Rejected,
        });
        let entries: Vec<_> = history.iter().collect();
        // Newest first, and the explicit disposition travels with its entry.
        assert_eq!(entries[0].track.title, "Track B");
        assert_eq!(entries[0].disposition, HistoryDisposition::Rejected);
        assert_eq!(entries[1].track.title, "Track A");
        assert_eq!(entries[1].disposition, HistoryDisposition::Shown);
    }

    #[test]
    fn redundant_state_rows_mirror_the_overlay_suppression() {
        // The predicate decides row highlighting: a state that repeats what
        // the activity already displays is exactly what the overlay
        // suppresses, so it records grey; any real flip reaches the pill and
        // highlights.
        let (playing, paused, stopped) = (PlaybackState::Playing, PlaybackState::Paused, PlaybackState::Stopped);
        assert!(redundant_state_row(playing, playing));
        assert!(redundant_state_row(paused, paused));
        assert!(redundant_state_row(stopped, stopped));
        assert!(!redundant_state_row(paused, playing));
        assert!(!redundant_state_row(playing, paused));
        assert!(!redundant_state_row(stopped, playing));
    }

    #[test]
    fn row_omits_artist_when_blank() {
        let mut blank = track("Song");
        blank.artist = "   ".into();
        let row = history_row(&blank, local_now(), PlaybackState::Playing);
        assert!(row.contains("Song"));
        assert!(!row.contains("Unknown"));

        let titled = track("Song");
        let row = history_row(&titled, local_now(), PlaybackState::Paused);
        assert!(row.contains("The Artist"));
    }

    #[test]
    fn history_top_after_insert_follows_new_rows_at_top_and_holds_position() {
        // At the top (header or first data row) the newest row stays in view.
        assert_eq!(MainWindowState::history_top_after_insert(0, 10), 0);
        assert_eq!(MainWindowState::history_top_after_insert(1, 10), 1);
        // Reading lower down: the row under the cursor shifts down by one, not
        // to the newest row.
        assert_eq!(MainWindowState::history_top_after_insert(2, 10), 3);
        assert_eq!(MainWindowState::history_top_after_insert(5, 10), 6);
        // A reader at the very bottom clamps to the post-insert last index.
        assert_eq!(MainWindowState::history_top_after_insert(9, 10), 10);
        // An empty listbox (no rows yet) keeps the top at 0.
        assert_eq!(MainWindowState::history_top_after_insert(0, 0), 0);
    }

    #[test]
    fn tooltip_text_buffer_holds_the_full_string_and_is_nul_terminated() {
        let mut buffer = Vec::new();
        // A 256-char details string must not be truncated by the built-in
        // szText (bounded at 80 u16) — the window-owned buffer keeps it whole.
        let long = "x".repeat(256);
        let ptr = MainWindowState::tooltip_text_buffer(&mut buffer, &long);
        assert!(!ptr.is_null());
        assert_eq!(buffer.len(), 257, "256 chars plus the trailing NUL");
        assert_eq!(buffer[256], 0);
        assert_eq!(String::from_utf16_lossy(&buffer[..256]), long);
        // A later, shorter request reuses the same buffer in place.
        let short = "y".repeat(40);
        let _ = MainWindowState::tooltip_text_buffer(&mut buffer, &short);
        assert_eq!(buffer.len(), 41);
        assert_eq!(String::from_utf16_lossy(&buffer[..40]), short);
    }

    #[test]
    fn tooltip_fallback_estimator_wraps_long_and_multiline_text() {
        let single = estimate_tooltip_size("A single line", 1.0);
        let three = estimate_tooltip_size("One\nTwo\nThree", 1.0);
        assert!(single.0 > 0 && single.1 > 0);
        assert!(three.1 >= single.1 + 30, "each explicit newline adds a line");
        let long = "x".repeat(500);
        let wrapped = estimate_tooltip_size(&long, 1.0);
        assert!(wrapped.0 <= TOOLTIP_MAX_TIP_WIDTH);
        assert!(wrapped.1 > single.1, "a long line must wrap to multiple lines");
        let longer = estimate_tooltip_size(&"x".repeat(1000), 1.0);
        assert!(longer.1 > wrapped.1, "more wrapped lines need more height");
        let scaled = estimate_tooltip_size("A single line", 2.0);
        assert!(
            scaled.0 >= single.0 && scaled.1 > single.1,
            "DPI scaling must grow the estimate"
        );
        for text in ["", "Playing", "One\nTwo", &long] {
            let (w, h) = estimate_tooltip_size(text, 1.5);
            assert!(w > 0 && h > 0);
        }
    }

    #[test]
    fn tooltip_origin_clamps_against_all_work_area_edges() {
        let work = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
        };
        let detail = "A long history detail line that wraps after several words\nSecond line\nThird line";
        let (width, height) = estimate_tooltip_size(detail, 1.5);
        assert!(width > 0 && height > 0);
        for cursor in [
            POINT { x: -1920, y: 0 },
            POINT { x: -1, y: 0 },
            POINT { x: -1920, y: 1039 },
            POINT { x: -1, y: 1039 },
            POINT { x: -1, y: 1040 },
            POINT { x: -960, y: 500 },
        ] {
            let origin = clamp_tooltip_origin(cursor, width, height, work);
            assert!(
                origin.x >= work.left + TOOLTIP_EDGE_MARGIN,
                "left edge violated for cursor {cursor:?}: {origin:?}"
            );
            assert!(
                origin.y >= work.top + TOOLTIP_EDGE_MARGIN,
                "top edge violated for cursor {cursor:?}: {origin:?}"
            );
            assert!(
                origin.x + width <= work.right - TOOLTIP_EDGE_MARGIN,
                "right edge violated for cursor {cursor:?}: {origin:?}"
            );
            assert!(
                origin.y + height <= work.bottom - TOOLTIP_EDGE_MARGIN,
                "bottom edge violated for cursor {cursor:?}: {origin:?}"
            );
        }
    }

    #[test]
    fn activity_position_rect_and_hit_test_agree_at_fractional_dpi_scales() {
        let client_w = 1200;
        for scale in [1.0f32, 1.1, 1.25, 1.3, 1.5, 2.0] {
            let pad = (PAD * scale) as i32;
            let sidebar_w = (SIDEBAR_W * scale).round() as i32;
            let rect = activity_position_rect(sidebar_w, client_w, scale, pad);
            assert_eq!(rect.left, sidebar_w + pad);
            assert_eq!(rect.right, client_w - pad);
            assert_eq!(rect.bottom - rect.top, (16.0 * scale) as i32);
            // Top matches the paint/hover chain (per-term DPI scaling) rather
            // than a single rounded sum of all constants.
            let expected_top = (ART_Y * scale) as i32
                + (ART_SIZE * scale).round() as i32
                + (SEP_GAP * scale) as i32
                + ((HIST_GAP + HIST_H) * scale) as i32
                + (4.0 * scale) as i32;
            assert_eq!(rect.top, expected_top, "scale {scale}");

            let mid_y = (rect.top + rect.bottom) / 2;
            assert!(activity_position_hit(&rect, rect.left, rect.top));
            assert!(activity_position_hit(&rect, rect.right - 1, rect.bottom));
            assert!(!activity_position_hit(&rect, rect.left - 1, mid_y));
            assert!(
                !activity_position_hit(&rect, rect.right, mid_y),
                "x outside the row must never hit, even at matching y"
            );
            assert!(!activity_position_hit(&rect, rect.left + 1, rect.top - 1));
            assert!(!activity_position_hit(&rect, rect.left + 1, rect.bottom + 1));
        }
    }

    #[test]
    fn settings_focus_scroll_uses_client_coordinates_from_nonzero_offsets() {
        let current = 300;
        let client_h = 600;
        let row_h = 34;

        // A target already inside the viewport must not move merely because
        // the document itself is scrolled. The old comparison added `current`
        // to the client-space bounds and incorrectly moved this target.
        assert_eq!(settings_focus_scroll_y(current, 280, client_h, row_h), current);

        // Offscreen-near-top and offscreen-near-bottom targets recenter around
        // their document position by applying a delta to the existing scroll.
        assert_eq!(settings_focus_scroll_y(current, 8, client_h, row_h), 8);
        assert_eq!(settings_focus_scroll_y(current, 592, client_h, row_h), 592);
    }

    fn headless_main_window_state() -> MainWindowState {
        MainWindowState::new(
            Arc::new(RwLock::new(Config::default())),
            EventQueue::default(),
            HWND::default(),
            HINSTANCE::default(),
            {
                let (tx, _rx) = std::sync::mpsc::sync_channel(1);
                tx
            },
            Arc::new(Mutex::new(ControlMailbox::default())),
        )
    }

    #[test]
    fn tooltip_hide_transition_clears_state_and_deactivates_once() {
        let mut state = headless_main_window_state();
        state.tooltip_hover = Some((2, 1));
        state.tooltip_hover_since = Some(Instant::now());
        state.tooltip_shown = true;
        let mut deactivations = 0;
        assert!(
            state.hide_track_tooltip_transition_with(|| deactivations += 1),
            "a shown tooltip must be deactivated"
        );
        assert!(!state.tooltip_shown, "the transition must mark the tooltip hidden");
        assert_eq!(state.tooltip_hover, None, "hover cell must be cleared");
        assert!(state.tooltip_hover_since.is_none(), "hover timestamp must be cleared");
        assert_eq!(deactivations, 1, "the control is deactivated exactly once");

        // A second transition while already hidden must neither deactivate
        // again nor resurrect stale state.
        assert!(
            !state.hide_track_tooltip_transition_with(|| deactivations += 1),
            "already-hidden tooltip must not deactivate again"
        );
        assert!(!state.tooltip_shown);
        assert_eq!(deactivations, 1);
        assert_eq!(state.tooltip_hover, None);
        assert!(state.tooltip_hover_since.is_none());

        // The production entry point is safe with no tooltip control created.
        state.tooltip_shown = true;
        state.tooltip_hover = Some((0, 0));
        assert!(state.hide_track_tooltip_transition());
        assert!(!state.tooltip_shown);
        assert_eq!(state.tooltip_hover, None);
        assert!(!state.hide_track_tooltip_transition());
    }

    #[test]
    fn settings_body_focus_uses_client_coordinate_scroll_delta() {
        let mut state = headless_main_window_state();
        let client_w = 1000;
        let client_h = 600;
        let scale = 1.0f32;
        state.settings_scroll_y = 300;

        // Already inside the visible band: motion must not move the scroll,
        // even though the document itself is scrolled.
        state.apply_settings_focus(HWND::default(), client_w, client_h, scale, 2, SettingSub::None, 280);
        assert_eq!(state.settings_keyboard_focus, Some((2, SettingSub::None)));
        assert_eq!(
            state.settings_pointer_hover, None,
            "keyboard focus must not impersonate pointer hover"
        );
        assert_eq!(state.settings_scroll_y, 300);

        // Near the top edge: recenter by a delta from the current scroll,
        // never by assigning `target.cy - client_h / 2` directly.
        state.apply_settings_focus(HWND::default(), client_w, client_h, scale, 3, SettingSub::None, 8);
        assert_eq!(state.settings_keyboard_focus, Some((3, SettingSub::None)));
        assert_eq!(state.settings_scroll_y, 8);

        // Near the bottom edge: recenter downward from the current scroll.
        state.settings_scroll_y = 300;
        state.apply_settings_focus(HWND::default(), client_w, client_h, scale, 4, SettingSub::None, 592);
        assert_eq!(state.settings_keyboard_focus, Some((4, SettingSub::None)));
        assert_eq!(state.settings_scroll_y, 592);
    }

    #[test]
    fn keyboard_settings_entry_recenters_first_target_from_nonzero_scroll() {
        let mut state = headless_main_window_state();
        state.active_pane = Pane::Activity;
        let client_w = 1000;
        let client_h = 600;
        let scale = 1.0f32;
        let sidebar_w = (SIDEBAR_W * scale).round() as i32;
        let pad = (PAD * scale) as i32;
        state.settings_scroll_y = 300;

        // Simulate leaving Settings scrolled down and re-entering it from the
        // keyboard: the first control's client y is above the viewport at the
        // preserved offset, so focus must clamp back to the top of the pane.
        let scrolled_first = state
            .settings_focus_targets(sidebar_w, client_w, pad, scale)
            .first()
            .copied()
            .expect("settings has focusable controls");
        assert!(scrolled_first.cy < 0, "setup must put the first control offscreen");
        focus_first_settings_target(HWND::default(), &mut state, sidebar_w, client_w, client_h, pad, scale);
        assert_eq!(
            state.settings_keyboard_focus,
            Some((scrolled_first.row_index, scrolled_first.sub))
        );
        assert_eq!(state.settings_scroll_y, 0);
        let focused = state
            .settings_focus_targets(sidebar_w, client_w, pad, scale)
            .into_iter()
            .find(|t| t.row_index == scrolled_first.row_index && t.sub == scrolled_first.sub)
            .expect("focused control still laid out");
        assert!(
            focused.cy >= 0 && focused.cy < client_h,
            "focused first control must be on screen after entry, cy={}",
            focused.cy
        );
    }

    fn first_settings_row_rect(state: &MainWindowState, client_w: i32) -> (usize, RECT) {
        let scale = 1.0f32;
        let sidebar_w = (SIDEBAR_W * scale).round() as i32;
        let pad = (PAD * scale) as i32;
        state
            .settings_items(sidebar_w, client_w, pad, scale, state.settings_scroll_y)
            .items
            .iter()
            .find_map(|item| match item {
                SettingsItem::Row { rect, .. } => Some((0, *rect)),
                _ => None,
            })
            .expect("settings layout has rows")
    }

    #[test]
    fn keyboard_focus_survives_pointer_hover_and_pointer_leave() {
        let mut state = headless_main_window_state();
        state.active_pane = Pane::Settings;
        let client_w = 1000;
        let client_h = 600;
        let scale = 1.0f32;
        let sidebar_w = (SIDEBAR_W * scale).round() as i32;

        state.apply_settings_focus(HWND::default(), client_w, client_h, scale, 1, SettingSub::None, 100);
        let keyboard_focus = state.settings_keyboard_focus;
        assert_eq!(keyboard_focus, Some((1, SettingSub::None)));

        // The headless window has a zero client width, so use its row bounds
        // and a point to the right of the sidebar; the first row is a
        // whole-row control and reports (row, None) for any x inside it.
        let (_, row) = first_settings_row_rect(&state, 0);
        let y = (row.top + row.bottom) / 2;
        let x = sidebar_w + 120;
        let lp = LPARAM(x as isize | (y as isize) << 16);
        unsafe {
            update_settings_pointer_hover(HWND::default(), &mut state, lp);
        }
        assert_eq!(
            state.settings_pointer_hover,
            Some((0, SettingSub::None)),
            "pointer movement must update only pointer hover"
        );
        assert_eq!(
            state.settings_keyboard_focus, keyboard_focus,
            "pointer movement must not overwrite keyboard focus"
        );

        handle_main_mouse_leave(&mut state);
        assert_eq!(state.settings_pointer_hover, None, "pointer leave clears pointer hover");
        assert_eq!(
            state.settings_keyboard_focus, keyboard_focus,
            "pointer leave must preserve the keyboard focus cursor"
        );
    }

    #[test]
    fn pointer_hover_never_sets_keyboard_focus() {
        let mut state = headless_main_window_state();
        state.active_pane = Pane::Settings;
        let scale = 1.0f32;
        let sidebar_w = (SIDEBAR_W * scale).round() as i32;

        let (row_index, row) = first_settings_row_rect(&state, 0);
        let y = (row.top + row.bottom) / 2;
        let x = sidebar_w + 120;
        let lp = LPARAM(x as isize | (y as isize) << 16);
        unsafe {
            update_settings_pointer_hover(HWND::default(), &mut state, lp);
        }
        assert_eq!(state.settings_pointer_hover, Some((row_index, SettingSub::None)));
        assert_eq!(
            state.settings_keyboard_focus, None,
            "pointer hover must never become keyboard focus or UIA HasKeyboardFocus"
        );
    }

    #[test]
    fn tab_advances_from_keyboard_focus_not_pointer_hover() {
        let mut state = headless_main_window_state();
        state.active_pane = Pane::Settings;
        let scale = 1.0f32;
        let sidebar_w = (SIDEBAR_W * scale).round() as i32;
        let pad = (PAD * scale) as i32;
        let targets = state.settings_focus_targets(sidebar_w, 0, pad, scale);
        assert!(targets.len() >= 3, "settings needs multiple focus targets");
        let pointer = targets[0];
        let focused = targets[1];
        let expected_next = targets[2];
        state.settings_pointer_hover = Some((pointer.row_index, pointer.sub));
        state.settings_keyboard_focus = Some((focused.row_index, focused.sub));

        unsafe {
            navigate_settings_keyboard(HWND::default(), &mut state, VK_TAB, false);
        }
        assert_eq!(
            state.settings_keyboard_focus,
            Some((expected_next.row_index, expected_next.sub)),
            "Tab must advance from the keyboard focus cursor"
        );
        assert_eq!(
            state.settings_pointer_hover,
            Some((pointer.row_index, pointer.sub)),
            "keyboard navigation must not rewrite pointer hover"
        );
    }

    #[test]
    fn leaving_settings_clears_keyboard_focus_explicitly() {
        let mut state = headless_main_window_state();
        state.active_pane = Pane::Settings;
        state.settings_pointer_hover = Some((0, SettingSub::None));
        state.settings_keyboard_focus = Some((1, SettingSub::None));
        leave_settings_from_keyboard(HWND::default(), &mut state, 1000);
        assert_eq!(state.active_pane, Pane::Activity);
        assert_eq!(state.settings_keyboard_focus, None);
        assert_eq!(state.settings_pointer_hover, None);
    }

    #[test]
    fn copy_logs_failures_map_to_distinct_truthful_notes() {
        let read = logs_copy_failure_note(&LogsCopyError::LogRead("missing file".into()));
        let large = logs_copy_failure_note(&LogsCopyError::TooLarge {
            bytes: LOGS_COPY_MAX_BYTES + 1,
            limit: LOGS_COPY_MAX_BYTES,
        });
        let busy = logs_copy_failure_note(&LogsCopyError::ClipboardBusy("access denied".into()));
        let write = logs_copy_failure_note(&LogsCopyError::ClipboardWriteFailed("no memory".into()));
        let spawn = logs_copy_failure_note(&LogsCopyError::WorkerUnavailable("thread limit".into()));

        let notes = [&read, &large, &busy, &write, &spawn];
        for (i, a) in notes.iter().enumerate() {
            for (j, b) in notes.iter().enumerate() {
                if i != j {
                    assert_ne!(a, b, "each failure cause must have its own tray note");
                }
            }
        }
        assert!(
            read.contains("could not be read") && read.contains("logs folder"),
            "a read failure must point at the logs folder, not the clipboard: {read}"
        );
        assert!(
            !read.to_lowercase().contains("busy"),
            "a read failure must not blame a busy clipboard"
        );
        assert!(
            large.contains("64 MiB") && large.contains("limit"),
            "an oversize snapshot must state the copy limit: {large}"
        );
        assert!(
            busy.to_lowercase().contains("clipboard") && busy.to_lowercase().contains("busy"),
            "the busy clipboard note is reserved for OpenClipboard failure: {busy}"
        );
        assert!(
            write.contains("could not be written") && !write.to_lowercase().contains("busy"),
            "a clipboard write failure must not claim the clipboard is busy: {write}"
        );
        assert!(
            spawn.contains("background copy") && !spawn.to_lowercase().contains("busy"),
            "a worker start failure must name the background copy, not the clipboard: {spawn}"
        );
    }

    #[test]
    fn logs_copy_snapshot_is_bounded_validated_and_cancellable() {
        let guard = TempDir::new("copy-logs-snapshot");
        let path = guard.dir.join("log-Live.log");
        let cancel = AtomicBool::new(false);

        // Missing file: LogRead with the path detail.
        match read_log_snapshot(&path, LOGS_COPY_MAX_BYTES, &cancel) {
            Err(LogsCopyError::LogRead(detail)) => {
                assert!(detail.contains("log-Live.log"), "detail names the path: {detail}");
            }
            _ => panic!("a missing log must be a LogRead error"),
        }

        std::fs::write(&path, b"hello").unwrap();
        assert_eq!(
            read_log_snapshot(&path, 5, &cancel).unwrap(),
            Some(b"hello".to_vec()),
            "a log exactly at the limit must succeed"
        );
        match read_log_snapshot(&path, 4, &cancel) {
            Err(LogsCopyError::TooLarge { bytes, limit }) => {
                assert_eq!(bytes, 5);
                assert_eq!(limit, 4);
            }
            _ => panic!("a log above the snapshot limit must be rejected as TooLarge"),
        }

        // Cancellation before the read completes returns no snapshot, not an error.
        cancel.store(true, Ordering::Relaxed);
        assert_eq!(read_log_snapshot(&path, 5, &cancel).unwrap(), None);
        cancel.store(false, Ordering::Relaxed);

        // Non-UTF-8 content is a read-side error, not a clipboard failure.
        std::fs::write(&path, [0xff, 0xfe, 0x00]).unwrap();
        match prepare_logs_clipboard(&path, LOGS_COPY_MAX_BYTES, &cancel) {
            Err(LogsCopyError::LogRead(detail)) => {
                assert!(
                    detail.contains("UTF-8"),
                    "detail explains the encoding failure: {detail}"
                );
            }
            _ => panic!("invalid UTF-8 must be a LogRead error"),
        }
    }

    #[test]
    fn logs_copy_clipboard_block_matches_wide_semantics() {
        // Interior NULs become U+FFFD, the terminator stays a single NUL, and
        // non-BMP text is encoded as a UTF-16 surrogate pair like `wide`.
        let block = prepare_clipboard_block("ab\0cd \u{1F600}").expect("clipboard block allocates");
        assert_eq!(
            block.decode_for_test(),
            [
                b'a' as u16,
                b'b' as u16,
                0xFFFD,
                b'c' as u16,
                b'd' as u16,
                b' ' as u16,
                0xD83D,
                0xDE00
            ]
        );
        // Dropping the unconsumed block frees the HGLOBAL without touching
        // the clipboard.
    }

    #[test]
    fn logs_copy_generation_ignores_stale_completions_and_cancel_flags_request() {
        let mut state = headless_main_window_state();
        let cancel = Arc::new(AtomicBool::new(false));
        state.logs_copy_request = Some(PendingLogsCopy {
            generation: 2,
            cancel: Arc::clone(&cancel),
        });

        let stale =
            state.accept_logs_copy_completion(1, LogsCopyOutcome::Failed(LogsCopyError::LogRead("stale".into())));
        assert!(stale.is_none(), "a stale completion must be discarded");
        assert_eq!(
            state.logs_copy_request.as_ref().map(|request| request.generation),
            Some(2),
            "a stale completion must not clear the newer pending request"
        );

        let current =
            state.accept_logs_copy_completion(2, LogsCopyOutcome::Failed(LogsCopyError::LogRead("current".into())));
        assert!(current.is_some(), "the active request's completion must apply");
        assert!(state.logs_copy_request.is_none(), "applying clears the pending request");

        // Teardown cancellation flags the in-flight worker and clears pending.
        state.logs_copy_request = Some(PendingLogsCopy {
            generation: 3,
            cancel: Arc::clone(&cancel),
        });
        state.cancel_logs_copy();
        assert!(cancel.load(Ordering::Relaxed), "cancel signals the worker token");
        assert!(state.logs_copy_request.is_none());
    }

    #[test]
    fn logs_copy_new_request_supersedes_pending_and_clears_copied_feedback() {
        let mut state = headless_main_window_state();
        let cancel = Arc::new(AtomicBool::new(false));
        state.logs_copy_generation = 1;
        state.logs_copy_request = Some(PendingLogsCopy {
            generation: 1,
            cancel: Arc::clone(&cancel),
        });
        state.logs_copied_at = Some(Instant::now());

        assert_eq!(state.begin_logs_copy_request(), 2);
        assert!(
            cancel.load(Ordering::Relaxed),
            "the superseded request must be cancelled"
        );
        assert!(
            state.logs_copy_request.is_none(),
            "the old request must no longer be pending"
        );
        assert!(
            state.logs_copied_at.is_none(),
            "a new attempt clears the previous Copied label"
        );
    }

    #[test]
    fn logs_copy_result_slot_keeps_newest_generation() {
        let slot = Mutex::new(None);
        assert!(store_logs_copy_result(
            &slot,
            2,
            LogsCopyOutcome::Failed(LogsCopyError::LogRead("new".into()))
        ));
        assert!(
            !store_logs_copy_result(&slot, 1, LogsCopyOutcome::Failed(LogsCopyError::LogRead("old".into()))),
            "an older worker must not overwrite the newer result"
        );
        let guard = slot.lock().unwrap();
        match guard.as_ref() {
            Some((generation, LogsCopyOutcome::Failed(LogsCopyError::LogRead(detail)))) => {
                assert_eq!(*generation, 2);
                assert_eq!(detail, "new");
            }
            _ => panic!("newest result must remain in the slot"),
        }
    }

    #[test]
    fn logs_copy_button_label_shows_pending_before_copied() {
        assert_eq!(logs_copy_button_label(true, false), "Copying…");
        assert_eq!(logs_copy_button_label(true, true), "Copying…");
        assert_eq!(logs_copy_button_label(false, true), "Copied");
        assert_eq!(logs_copy_button_label(false, false), "Copy logs");
    }

    #[test]
    fn stale_copied_timer_rearms_for_newer_feedback() {
        assert_eq!(logs_copied_feedback_remaining(Duration::from_millis(500)), Some(1500));
        assert_eq!(logs_copied_feedback_remaining(Duration::from_millis(1999)), Some(1));
        assert_eq!(logs_copied_feedback_remaining(Duration::from_millis(2000)), None);
        assert_eq!(logs_copied_feedback_remaining(Duration::from_secs(5)), None);
    }

    #[test]
    fn art_square_source_center_crops_the_contained_decode() {
        // A square cover fills the buffer: the blit reads all of it, so the
        // now-playing tile is byte-identical to the old square decode.
        assert_eq!(art_square_source(256, Some((256, 256))), (0, 0, 256, 256));
        // A missing size falls back to the whole buffer.
        assert_eq!(art_square_source(256, None), (0, 0, 256, 256));
        // A 16:9 cover (256x144, centered with a 56 px bar top and bottom)
        // crops the centered 144 px square, skipping the bars.
        assert_eq!(art_square_source(256, Some((256, 144))), (56, 56, 144, 144));
        // A portrait cover (210x256, 23 px bars left and right) crops the
        // centered 210 px square.
        assert_eq!(art_square_source(256, Some((210, 256))), (23, 23, 210, 210));
        // A size larger than the buffer is impossible from the decode; the
        // helper still fails closed to the whole buffer instead of reading
        // outside it.
        assert_eq!(art_square_source(256, Some((512, 512))), (0, 0, 256, 256));
    }
}
