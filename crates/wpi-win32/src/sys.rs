//! The calls into Windows, behind small safe functions and types.
//!
//! This is the only module of the crate that may use `unsafe`. Every block
//! says why it holds. Three arguments come back again and again:
//!
//! - **Handles.** Window, GDI and theme handles are checked by Windows on
//!   every call: a stale or wrong handle makes the call fail, it does not
//!   touch memory. So a function that only passes handles and numbers is
//!   safe whatever handle it gets.
//! - **Buffers.** A pointer that a call reads or writes points into a local
//!   value or vector that lives until the call returns, and its size is the
//!   size given.
//! - **Messages.** `SendMessageW` is only called with messages whose
//!   parameters are numbers, or with a pointer built right there for that
//!   message. There is no general "send any message" function.
//!
//! The window procedure is here too, because it is where Windows calls into
//! Rust: it decodes the messages into [`Event`]s, and it catches a panic of
//! the code it calls, which must never unwind into Windows.

#![allow(unsafe_code)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::marker::PhantomData;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    COLORREF, GlobalFree, HANDLE, HGLOBAL, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE,
    WPARAM,
};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, CreateCompatibleBitmap,
    CreateCompatibleDC, CreateDIBSection, CreateFontIndirectW, CreatePen, CreateSolidBrush,
    DIB_RGB_COLORS, DT_CALCRECT, DT_CENTER, DT_EDITCONTROL, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX,
    DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect,
    FrameRect, GetDC, GetSysColor, GetTextFaceW, GetTextMetricsW, HBRUSH, HDC, HFONT, HGDIOBJ,
    InvalidateRect, LOGFONTW, PAINTSTRUCT, PS_SOLID, RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME,
    RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow, ReleaseDC, RoundRect, SRCCOPY, SYS_COLOR_INDEX,
    SelectObject, SetBkColor, SetBkMode, SetTextColor, TEXTMETRICW, TRANSPARENT, UpdateWindow,
};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PW_CLIENTONLY, PrintWindow};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, LoadLibraryW};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::Controls::RichEdit::{
    CFE_BOLD, CFE_EFFECTS, CFE_ITALIC, CFE_LINK, CFM_BOLD, CFM_COLOR, CFM_FACE, CFM_ITALIC,
    CFM_LINK, CFM_SIZE, CHARFORMAT2W, CHARRANGE, EM_EXSETSEL, EM_REQUESTRESIZE, EM_SETBKGNDCOLOR,
    EM_SETCHARFORMAT, EM_SETEVENTMASK, EM_SETPARAFORMAT, EN_LINK, EN_REQUESTRESIZE, ENLINK,
    ENM_LINK, ENM_REQUESTRESIZE, MSFTEDIT_CLASS, PARAFORMAT2, PFM_NUMBERING, PFM_NUMBERINGSTART,
    PFM_NUMBERINGSTYLE, PFM_NUMBERINGTAB, PFM_OFFSET, PFM_SPACEAFTER, PFM_SPACEBEFORE,
    PFM_STARTINDENT, PFN_ARABIC, PFN_BULLET, PFNS_PERIOD, REQRESIZE, SCF_SELECTION,
};
use windows::Win32::UI::Controls::{
    BP_CHECKBOX, BP_PUSHBUTTON, BP_RADIOBUTTON, BST_CHECKED, CDDS_PREPAINT, CDIS_DISABLED,
    CDIS_FOCUS, CDIS_HOT, CDIS_SELECTED, CloseThemeData, DrawThemeBackground,
    EM_GETFIRSTVISIBLELINE, EM_GETSEL, EM_LIMITTEXT, EM_LINESCROLL, EM_REPLACESEL, EM_SETCUEBANNER,
    EM_SETMARGINS, EM_SETSEL, GetThemePartSize, ICC_BAR_CLASSES, ICC_PROGRESS_CLASS,
    ICC_STANDARD_CLASSES, ICC_TREEVIEW_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx,
    NM_CUSTOMDRAW, NMCUSTOMDRAW, NMHDR, NMTREEVIEWW, OpenThemeData, PBM_SETMARQUEE, PBM_SETPOS,
    PBM_SETRANGE32, PBS_MARQUEE, SetScrollInfo, SetWindowTheme, TASKDIALOG_BUTTON,
    TASKDIALOGCONFIG, TD_WARNING_ICON, TDF_ALLOW_DIALOG_CANCELLATION,
    TDF_POSITION_RELATIVE_TO_WINDOW, TOOLTIPS_CLASSW, TS_TRUE, TTF_IDISHWND, TTF_SUBCLASS,
    TTM_ADDTOOLW, TTM_DELTOOLW, TTM_NEWTOOLRECTW, TTM_SETMAXTIPWIDTH, TTM_UPDATETIPTEXTW,
    TTS_ALWAYSTIP, TTS_NOPREFIX, TTTOOLINFOW, TVE_EXPAND, TVGN_CARET, TVI_LAST, TVI_ROOT,
    TVIF_PARAM, TVIF_STATE, TVIF_TEXT, TVINSERTSTRUCTW, TVIS_BOLD, TVITEMW, TVM_DELETEITEM,
    TVM_EXPAND, TVM_INSERTITEMW, TVM_SELECTITEM, TVM_SETBKCOLOR, TVM_SETEXTENDEDSTYLE,
    TVM_SETITEMHEIGHT, TVM_SETITEMW, TVM_SETTEXTCOLOR, TVN_SELCHANGEDW, TVN_SELCHANGINGW,
    TVS_EX_DOUBLEBUFFER, TVS_FULLROWSELECT, TVS_SHOWSELALWAYS, TaskDialogIndirect,
};
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, DPI_AWARENESS_CONTEXT_UNAWARE, GetDpiForWindow,
    SetThreadDpiAwarenessContext, SystemParametersInfoForDpi,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetFocus, IsWindowEnabled, SetFocus, VK_NEXT, VK_PRIOR,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PICKFOLDERS, FileOpenDialog, FileSaveDialog,
    IFileDialog, IFileOpenDialog, IFileSaveDialog, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP,
    NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIN_BALLOONUSERCLICK, NOTIFYICONDATAW,
    SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SIGDN_FILESYSPATH, Shell_NotifyIconW, ShellExecuteExW,
    ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BM_GETCHECK, BM_SETCHECK, BM_SETSTYLE, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_MULTILINE,
    BS_PUSHBUTTON, BS_PUSHLIKE, BS_RADIOBUTTON, CB_ADDSTRING, CB_GETCURSEL, CB_RESETCONTENT,
    CB_SETCURSEL, CBS_DROPDOWNLIST, CS_DBLCLKS, CW_USEDEFAULT, CreateWindowExW, DC_HASDEFID,
    DM_GETDEFID, DefWindowProcW, DestroyWindow, DispatchMessageW, ES_AUTOHSCROLL, ES_AUTOVSCROLL,
    ES_MULTILINE, ES_READONLY, FLASHW_ALL, FLASHW_STOP, FLASHW_TIMERNOFG, FLASHWINFO,
    FlashWindowEx, GA_ROOT, GW_CHILD, GW_HWNDNEXT, GWL_EXSTYLE, GWL_STYLE, GetAncestor,
    GetClassNameW, GetClientRect, GetDlgCtrlID, GetMessageW, GetParent, GetScrollInfo,
    GetSystemMetrics, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW,
    GetWindowTextW, HICON, HMENU, HWND_TOP, IDC_ARROW, IDI_APPLICATION, IsDialogMessageW, IsIconic,
    IsWindow, IsWindowVisible, KillTimer, LoadCursorW, LoadIconW, MB_ICONERROR, MB_OK, MINMAXINFO,
    MSG, MessageBoxW, NONCLIENTMETRICSW, PM_REMOVE, PeekMessageW, PostMessageW, PostQuitMessage,
    RegisterClassExW, SB_VERT, SCROLLINFO, SIF_ALL, SIF_PAGE, SIF_POS, SIF_RANGE, SIF_TRACKPOS,
    SM_CXSCREEN, SM_CYSCREEN, SPI_GETHIGHCONTRAST, SPI_GETNONCLIENTMETRICS, SW_HIDE, SW_RESTORE,
    SW_SHOW, SW_SHOWNA, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOZORDER,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
    SetWindowPos, SetWindowTextW, ShowWindow, SystemParametersInfoW, TranslateMessage,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_ACTIVATE, WM_APP, WM_CLOSE, WM_COMMAND, WM_CTLCOLORBTN,
    WM_CTLCOLOREDIT, WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC, WM_DESTROY, WM_DPICHANGED,
    WM_ERASEBKGND, WM_GETFONT, WM_GETMINMAXINFO, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEWHEEL,
    WM_NCCREATE, WM_NCDESTROY, WM_NOTIFY, WM_PAINT, WM_PRINTCLIENT, WM_SETFONT, WM_SETREDRAW,
    WM_SETTINGCHANGE, WM_SIZE, WM_SYSCOLORCHANGE, WM_THEMECHANGED, WM_TIMER, WM_VSCROLL,
    WNDCLASSEXW, WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_CLIENTEDGE,
    WS_EX_CONTROLPARENT, WS_EX_DLGMODALFRAME, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_GROUP, WS_OVERLAPPEDWINDOW, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};
use windows::core::{Interface, PCWSTR, PWSTR, w};

use crate::geom::{Rect, Rgb, Size};

// ----------------------------------------------------------------------
// Handles and strings
// ----------------------------------------------------------------------

/// A window, as the number Windows knows it by. It is only a name: it can
/// go to other threads (the wake-up does that), and a window that is gone
/// makes the calls with it fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Hwnd(isize);

impl Hwnd {
    /// No window.
    pub const NONE: Hwnd = Hwnd(0);

    fn new(raw: HWND) -> Self {
        Hwnd(raw.0 as isize)
    }

    fn raw(self) -> HWND {
        HWND(self.0 as *mut c_void)
    }

    /// Whether this names no window.
    pub fn is_none(self) -> bool {
        self.0 == 0
    }

    /// The number, for messages and tests.
    pub fn number(self) -> isize {
        self.0
    }
}

// Styles of static controls, which the bindings keep in a module that this
// crate does not otherwise need.
const SS_LEFT: u32 = 0;
const SS_NOPREFIX: u32 = 0x80;
const SS_EDITCONTROL: u32 = 0x2000;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn from_wide(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

fn rect_of(rect: RECT) -> Rect {
    Rect::new(
        rect.left,
        rect.top,
        rect.right - rect.left,
        rect.bottom - rect.top,
    )
}

fn win_rect(rect: Rect) -> RECT {
    RECT {
        left: rect.x,
        top: rect.y,
        right: rect.right(),
        bottom: rect.bottom(),
    }
}

fn colorref(colour: Rgb) -> COLORREF {
    COLORREF(colour.colorref())
}

fn instance() -> HINSTANCE {
    // SAFETY: asks for the module of the running exe; no pointer is passed.
    let module = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
    HINSTANCE(module.0)
}

/// The icon of the program, which the build puts into the exe as number 1.
/// An exe without it, such as a test, gets the icon that Windows has for
/// programs.
fn app_icon() -> HICON {
    // SAFETY: the name is the number of the resource, not a pointer that is
    // read. The icon is shared and never freed.
    let own = unsafe { LoadIconW(Some(instance()), PCWSTR(1 as *const u16)) };
    // SAFETY: an icon of the system, which is shared and never freed.
    own.or_else(|_| unsafe { LoadIconW(None, IDI_APPLICATION) })
        .unwrap_or_default()
}

/// Sends a message whose parameters are plain numbers.
fn send(window: Hwnd, message: u32, wparam: usize, lparam: isize) -> isize {
    // SAFETY: every caller in this module passes a message whose parameters
    // are numbers (or handles) for that message, so the receiver does not
    // read memory through them.
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::SendMessageW(
            window.raw(),
            message,
            Some(WPARAM(wparam)),
            Some(LPARAM(lparam)),
        )
    }
    .0
}

/// Sends a message whose `lparam` points at `value`, which lives until the
/// message returns.
fn send_ptr<T>(window: Hwnd, message: u32, wparam: usize, value: &mut T) -> isize {
    // SAFETY: `value` is a valid, writable `T` for the whole call, and every
    // caller passes the type that the message expects.
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::SendMessageW(
            window.raw(),
            message,
            Some(WPARAM(wparam)),
            Some(LPARAM(value as *mut T as isize)),
        )
    }
    .0
}

// ----------------------------------------------------------------------
// Start
// ----------------------------------------------------------------------

/// The window classes of this program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// The main window.
    Main,
    /// A modal window of an overlay, owned by the main window.
    Popup,
    /// A panel that draws its own background and holds controls.
    Surface,
    /// A panel with a vertical scroll bar that holds one surface.
    Viewport,
}

impl Class {
    fn name(self) -> PCWSTR {
        match self {
            Class::Main => w!("WpiMain"),
            Class::Popup => w!("WpiPopup"),
            Class::Surface => w!("WpiSurface"),
            Class::Viewport => w!("WpiViewport"),
        }
    }
}

thread_local! {
    static STARTED: RefCell<bool> = const { RefCell::new(false) };
}

/// Prepares this thread for windows: the common controls, the rich edit
/// control, COM for the file dialogs, and the window classes. Safe to call
/// more than once.
pub fn init() {
    if STARTED.with(|started| started.replace(true)) {
        return;
    }
    let controls = INITCOMMONCONTROLSEX {
        dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_STANDARD_CLASSES | ICC_PROGRESS_CLASS | ICC_TREEVIEW_CLASSES | ICC_BAR_CLASSES,
    };
    // SAFETY: points at a local struct of the size it says.
    let _ = unsafe { InitCommonControlsEx(&controls) };
    // SAFETY: loads a system library by name; the string is a constant.
    let _ = unsafe { LoadLibraryW(w!("Msftedit.dll")) };
    // SAFETY: no pointer is passed. A second call on the thread fails
    // harmlessly.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    // SAFETY: asks for a system cursor; no pointer is passed.
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
    let icon = app_icon();
    for class in [Class::Main, Class::Popup, Class::Surface, Class::Viewport] {
        let description = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(window_proc),
            hInstance: instance(),
            hIcon: icon,
            hCursor: cursor,
            lpszClassName: class.name(),
            ..Default::default()
        };
        // SAFETY: points at a local struct; the class name is a static
        // string and the window procedure lives as long as the program.
        unsafe { RegisterClassExW(&description) };
    }
}

/// Makes this thread's windows think in 96 DPI, whatever the screen has.
/// For tests, whose pictures are meant to be at 96 DPI.
pub fn use_96_dpi_on_this_thread() {
    // SAFETY: the context is a constant that Windows defines.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_UNAWARE) };
}

// ----------------------------------------------------------------------
// The window procedure, events and the panic boundary
// ----------------------------------------------------------------------

/// What a window of this program does with an event.
pub type Handler = Rc<dyn Fn(Hwnd, &mut Event<'_>) -> Reply>;

/// The answer to an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    /// What Windows does by itself.
    Default,
    /// This value.
    Value(isize),
}

thread_local! {
    static HANDLERS: RefCell<HashMap<isize, Handler>> = RefCell::new(HashMap::new());
    static PENDING: RefCell<Option<Handler>> = const { RefCell::new(None) };
    static PANIC: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// The message of the first panic that a window procedure caught, if any.
/// From then on the windows of this thread only do what Windows does by
/// itself.
pub fn panicked() -> Option<String> {
    PANIC.with(|panic| panic.borrow().clone())
}

/// Forgets a caught panic. For tests that provoke one and go on.
pub fn forget_panic() {
    PANIC.with(|panic| *panic.borrow_mut() = None);
}

/// Keeps the message of a panic that was caught, unless an earlier one is
/// kept already. From then on the windows of this thread handle nothing.
pub fn record_panic(payload: Box<dyn std::any::Any + Send>) {
    let message = if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_owned()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "an unknown error".to_owned()
    };
    PANIC.with(|panic| {
        let mut panic = panic.borrow_mut();
        if panic.is_none() {
            *panic = Some(message);
        }
    });
}

/// How a scroll bar is asked to move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scroll {
    /// A line up.
    LineUp,
    /// A line down.
    LineDown,
    /// A page up.
    PageUp,
    /// A page down.
    PageDown,
    /// The thumb is dragged to this place.
    Track(i32),
    /// To the top.
    Top,
    /// To the bottom.
    Bottom,
    /// Something else, such as the end of a drag.
    Other,
}

/// What the parts of a control look like while it is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ItemState {
    /// The mouse is over it.
    pub hot: bool,
    /// It is pressed.
    pub pressed: bool,
    /// It has the keyboard focus.
    pub focused: bool,
    /// It cannot be used.
    pub disabled: bool,
}

/// A control that asks how to draw itself.
pub struct CustomDraw<'a> {
    /// Whether this is the start of the drawing, the only stage handled.
    pub prepaint: bool,
    /// The rectangle of the control.
    pub rect: Rect,
    /// Its state.
    pub state: ItemState,
    /// Where to draw.
    pub canvas: Canvas<'a>,
}

/// A device context for the colours of a control.
pub struct ColorDc<'a> {
    dc: HDC,
    _life: PhantomData<&'a ()>,
}

impl ColorDc<'_> {
    /// The colour of the text.
    pub fn text(&self, colour: Rgb) {
        // SAFETY: the DC is the one the message came with.
        unsafe { SetTextColor(self.dc, colorref(colour)) };
    }

    /// The colour behind the text.
    pub fn back(&self, colour: Rgb) {
        // SAFETY: the DC is the one the message came with.
        unsafe { SetBkColor(self.dc, colorref(colour)) };
    }
}

/// What happened to a window, decoded from its message.
pub enum Event<'a> {
    /// A control sent a command, or a key gave one (Enter, Escape).
    Command {
        /// The id of the control.
        id: u16,
        /// The notification code.
        code: u16,
        /// The control, if a control sent it. With the command of Enter
        /// comes the default button, when the window has it.
        control: Hwnd,
    },
    /// The selection of a tree view changes or changed.
    TreeSelect {
        /// The tree.
        from: Hwnd,
        /// The value kept with the newly selected item.
        param: isize,
        /// Whether it is about to change (and may be stopped by
        /// `Reply::Value(1)`), or changed.
        changing: bool,
    },
    /// A link in a rich edit control was clicked.
    Link {
        /// The control.
        from: Hwnd,
        /// The character the link starts at.
        position: i32,
    },
    /// A rich edit control says how high its content is.
    RequestResize {
        /// The control.
        from: Hwnd,
        /// The height.
        height: i32,
    },
    /// A control asks how to draw itself.
    CustomDraw {
        /// The control.
        from: Hwnd,
        /// How.
        draw: CustomDraw<'a>,
    },
    /// Any other notification.
    Notify {
        /// The control.
        from: Hwnd,
        /// The code.
        code: u32,
    },
    /// The window draws itself.
    Paint(Canvas<'a>),
    /// A control asks for its colours. Answer with the handle of a brush.
    CtlColor {
        /// The control.
        control: Hwnd,
        /// The colours of its text.
        dc: ColorDc<'a>,
    },
    /// The size of the inside changed.
    Size(Size),
    /// The vertical scroll bar of the window.
    VScroll(Scroll),
    /// The mouse wheel turned.
    Wheel(i32),
    /// A timer.
    Timer(usize),
    /// A background thread has something new.
    Wake,
    /// A message the window posted to itself.
    Posted(usize),
    /// The user clicked the notification of [`tell_user`], or its icon.
    NotificationClicked,
    /// The user asks to close the window.
    Close,
    /// Windows asks whether the user may log off or shut down now, which
    /// ends the process without waiting for anything. `Reply::Value(0)`
    /// says no; Windows then shows the user which program holds it up.
    QueryEndSession,
    /// The window is being destroyed.
    Destroy,
    /// The window moved to a screen with another DPI.
    DpiChanged {
        /// The new DPI.
        dpi: u32,
        /// Where Windows suggests the window goes.
        suggested: Rect,
    },
    /// A setting of the system changed.
    SettingChange(Option<String>),
    /// The theme or the colours of the system changed.
    ThemeChanged,
    /// The smallest size the window may get; change it.
    MinSize(&'a mut Size),
    /// `IsDialogMessage` asks for the default button (Enter). Answer with
    /// [`default_id_reply`].
    DefaultId,
    /// The window was activated or deactivated.
    Activate(bool),
}

/// The answer to [`Event::CustomDraw`] after the handler drew the control
/// itself.
pub const SKIP_DEFAULT: Reply = Reply::Value(4);

/// The answer to [`Event::DefaultId`] that names the button with `id`.
pub fn default_id_reply(id: u16) -> Reply {
    Reply::Value(((DC_HASDEFID as isize) << 16) | id as isize)
}

const WM_WAKE: u32 = WM_APP + 1;
const WM_POSTED: u32 = WM_APP + 2;
const WM_NOTIFICATION: u32 = WM_APP + 3;

extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let hwnd = Hwnd::new(window);
    let default = || {
        // SAFETY: passes on the message exactly as Windows gave it.
        unsafe { DefWindowProcW(window, message, wparam, lparam) }
    };
    if message == WM_NCCREATE {
        PENDING.with(|pending| {
            if let Some(handler) = pending.borrow_mut().take() {
                HANDLERS.with(|handlers| handlers.borrow_mut().insert(hwnd.0, handler));
            }
        });
        return default();
    }
    if message == WM_NCDESTROY {
        HANDLERS.with(|handlers| handlers.borrow_mut().remove(&hwnd.0));
        return default();
    }
    if message == WM_ERASEBKGND {
        // Every window of this program paints all of itself.
        return LRESULT(1);
    }
    if panicked().is_some() {
        return default();
    }
    let handler = HANDLERS.with(|handlers| handlers.borrow().get(&hwnd.0).cloned());
    let Some(handler) = handler else {
        return default();
    };
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        dispatch(&handler, hwnd, message, wparam, lparam)
    }));
    match outcome {
        Ok(Some(value)) => LRESULT(value),
        Ok(None) => default(),
        Err(payload) => {
            record_panic(payload);
            default()
        }
    }
}

fn reply(handler: &Handler, hwnd: Hwnd, event: &mut Event<'_>) -> Option<isize> {
    match handler(hwnd, event) {
        Reply::Default => None,
        Reply::Value(value) => Some(value),
    }
}

fn dispatch(
    handler: &Handler,
    hwnd: Hwnd,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<isize> {
    let low = |value: usize| (value & 0xffff) as u16;
    let high = |value: usize| ((value >> 16) & 0xffff) as u16;
    match message {
        WM_COMMAND => reply(
            handler,
            hwnd,
            &mut Event::Command {
                id: low(wparam.0),
                code: high(wparam.0),
                control: Hwnd(lparam.0),
            },
        ),
        WM_NOTIFY => notify(handler, hwnd, lparam),
        WM_PAINT => {
            paint(handler, hwnd);
            Some(0)
        }
        WM_PRINTCLIENT => {
            let dc = HDC(wparam.0 as *mut c_void);
            let size = client_rect(hwnd);
            let canvas = Canvas {
                dc,
                size: Size::new(size.w, size.h),
                _life: PhantomData,
            };
            handler(hwnd, &mut Event::Paint(canvas));
            Some(0)
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORBTN | WM_CTLCOLORLISTBOX => reply(
            handler,
            hwnd,
            &mut Event::CtlColor {
                control: Hwnd(lparam.0),
                dc: ColorDc {
                    dc: HDC(wparam.0 as *mut c_void),
                    _life: PhantomData,
                },
            },
        ),
        WM_SIZE => reply(
            handler,
            hwnd,
            &mut Event::Size(Size::new(
                i32::from(low(lparam.0 as usize)),
                i32::from(high(lparam.0 as usize)),
            )),
        ),
        WM_VSCROLL if lparam.0 == 0 => {
            let scroll = match low(wparam.0) as i32 {
                0 => Scroll::LineUp,
                1 => Scroll::LineDown,
                2 => Scroll::PageUp,
                3 => Scroll::PageDown,
                4 | 5 => Scroll::Track(scroll_track(hwnd)),
                6 => Scroll::Top,
                7 => Scroll::Bottom,
                _ => Scroll::Other,
            };
            reply(handler, hwnd, &mut Event::VScroll(scroll))
        }
        WM_MOUSEWHEEL => reply(
            handler,
            hwnd,
            &mut Event::Wheel(i32::from(high(wparam.0) as i16)),
        ),
        WM_TIMER => reply(handler, hwnd, &mut Event::Timer(wparam.0)),
        WM_WAKE => reply(handler, hwnd, &mut Event::Wake),
        WM_POSTED => reply(handler, hwnd, &mut Event::Posted(wparam.0)),
        WM_NOTIFICATION if matches!(lparam.0 as u32, NIN_BALLOONUSERCLICK | WM_LBUTTONUP) => {
            reply(handler, hwnd, &mut Event::NotificationClicked)
        }
        WM_CLOSE => reply(handler, hwnd, &mut Event::Close),
        windows::Win32::UI::WindowsAndMessaging::WM_QUERYENDSESSION => {
            reply(handler, hwnd, &mut Event::QueryEndSession)
        }
        WM_DESTROY => reply(handler, hwnd, &mut Event::Destroy),
        WM_DPICHANGED => {
            // SAFETY: for this message `lparam` points at a RECT that lives
            // while the message is handled.
            let suggested = unsafe { *(lparam.0 as *const RECT) };
            reply(
                handler,
                hwnd,
                &mut Event::DpiChanged {
                    dpi: u32::from(low(wparam.0)),
                    suggested: rect_of(suggested),
                },
            )
        }
        WM_SETTINGCHANGE => {
            let area = if lparam.0 == 0 {
                None
            } else {
                // SAFETY: for this message a non-null `lparam` points at a
                // NUL-terminated wide string.
                unsafe { PCWSTR(lparam.0 as *const u16).to_string() }.ok()
            };
            reply(handler, hwnd, &mut Event::SettingChange(area))
        }
        WM_THEMECHANGED | WM_SYSCOLORCHANGE => reply(handler, hwnd, &mut Event::ThemeChanged),
        WM_GETMINMAXINFO => {
            let mut size = Size::default();
            handler(hwnd, &mut Event::MinSize(&mut size));
            if size.w > 0 || size.h > 0 {
                // SAFETY: for this message `lparam` points at a MINMAXINFO
                // that Windows reads after the message.
                let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
                info.ptMinTrackSize = POINT {
                    x: size.w,
                    y: size.h,
                };
                return Some(0);
            }
            None
        }
        DM_GETDEFID => reply(handler, hwnd, &mut Event::DefaultId),
        WM_ACTIVATE => reply(handler, hwnd, &mut Event::Activate(low(wparam.0) != 0)),
        _ => None,
    }
}

fn notify(handler: &Handler, hwnd: Hwnd, lparam: LPARAM) -> Option<isize> {
    if lparam.0 == 0 {
        return None;
    }
    // SAFETY: for WM_NOTIFY `lparam` points at an NMHDR, the head of a
    // larger struct that depends on the code.
    let header = unsafe { *(lparam.0 as *const NMHDR) };
    let from = Hwnd::new(header.hwndFrom);
    match header.code {
        NM_CUSTOMDRAW => {
            // SAFETY: for NM_CUSTOMDRAW the struct is an NMCUSTOMDRAW (or
            // starts with one), which lives while the message is handled.
            let draw = unsafe { &*(lparam.0 as *const NMCUSTOMDRAW) };
            let state = draw.uItemState;
            let canvas = Canvas {
                dc: draw.hdc,
                size: Size::new(draw.rc.right - draw.rc.left, draw.rc.bottom - draw.rc.top),
                _life: PhantomData,
            };
            reply(
                handler,
                hwnd,
                &mut Event::CustomDraw {
                    from,
                    draw: CustomDraw {
                        prepaint: draw.dwDrawStage == CDDS_PREPAINT,
                        rect: rect_of(draw.rc),
                        state: ItemState {
                            hot: state.contains(CDIS_HOT),
                            pressed: state.contains(CDIS_SELECTED),
                            focused: state.contains(CDIS_FOCUS),
                            disabled: state.contains(CDIS_DISABLED),
                        },
                        canvas,
                    },
                },
            )
        }
        TVN_SELCHANGINGW | TVN_SELCHANGEDW => {
            // SAFETY: for these codes the struct is an NMTREEVIEWW.
            let tree = unsafe { &*(lparam.0 as *const NMTREEVIEWW) };
            reply(
                handler,
                hwnd,
                &mut Event::TreeSelect {
                    from,
                    param: tree.itemNew.lParam.0,
                    changing: header.code == TVN_SELCHANGINGW,
                },
            )
        }
        EN_LINK => {
            // SAFETY: for EN_LINK the struct is an ENLINK.
            let link = unsafe { std::ptr::read_unaligned(lparam.0 as *const ENLINK) };
            if link.msg != WM_LBUTTONUP {
                return None;
            }
            reply(
                handler,
                hwnd,
                &mut Event::Link {
                    from,
                    position: link.chrg.cpMin,
                },
            )
        }
        EN_REQUESTRESIZE => {
            // SAFETY: for EN_REQUESTRESIZE the struct is a REQRESIZE.
            let resize = unsafe { std::ptr::read_unaligned(lparam.0 as *const REQRESIZE) };
            reply(
                handler,
                hwnd,
                &mut Event::RequestResize {
                    from,
                    height: resize.rc.bottom - resize.rc.top,
                },
            )
        }
        code => reply(handler, hwnd, &mut Event::Notify { from, code }),
    }
}

/// Paints with a buffer, so that nothing flickers: the handler draws into a
/// bitmap that is copied to the window at once.
fn paint(handler: &Handler, hwnd: Hwnd) {
    let mut paint = PAINTSTRUCT::default();
    // SAFETY: `paint` is a local struct that BeginPaint fills.
    let dc = unsafe { BeginPaint(hwnd.raw(), &mut paint) };
    let size = client_rect(hwnd);
    if size.w > 0 && size.h > 0 && !dc.is_invalid() {
        // SAFETY: the DCs and the bitmap are made, used and deleted here.
        unsafe {
            let memory = CreateCompatibleDC(Some(dc));
            let bitmap = CreateCompatibleBitmap(dc, size.w, size.h);
            let old = SelectObject(memory, HGDIOBJ(bitmap.0));
            let canvas = Canvas {
                dc: memory,
                size: Size::new(size.w, size.h),
                _life: PhantomData,
            };
            handler(hwnd, &mut Event::Paint(canvas));
            let _ = BitBlt(dc, 0, 0, size.w, size.h, Some(memory), 0, 0, SRCCOPY);
            SelectObject(memory, old);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(memory);
        }
    }
    // SAFETY: ends the paint that began above.
    let _ = unsafe { EndPaint(hwnd.raw(), &paint) };
}

// ----------------------------------------------------------------------
// Drawing
// ----------------------------------------------------------------------

/// How a text is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextStyle {
    /// Centred, left and right.
    pub center: bool,
    /// Centred, top and bottom, on one line.
    pub middle: bool,
    /// Wrapped at words.
    pub wrap: bool,
    /// Cut with "..." when it does not fit.
    pub ellipsis: bool,
}

/// Where a window draws itself while it paints.
pub struct Canvas<'a> {
    dc: HDC,
    size: Size,
    _life: PhantomData<&'a ()>,
}

impl Canvas<'_> {
    /// The size of the area.
    pub fn size(&self) -> Size {
        self.size
    }

    /// Fills a rectangle.
    pub fn fill(&mut self, rect: Rect, colour: Rgb) {
        let area = win_rect(rect);
        // SAFETY: the brush is made, used and deleted here; the rect is local.
        unsafe {
            let brush = CreateSolidBrush(colorref(colour));
            FillRect(self.dc, &area, brush);
            let _ = DeleteObject(HGDIOBJ(brush.0));
        }
    }

    /// Draws a line of one pixel around a rectangle.
    pub fn frame(&mut self, rect: Rect, colour: Rgb) {
        let area = win_rect(rect);
        // SAFETY: the brush is made, used and deleted here; the rect is local.
        unsafe {
            let brush = CreateSolidBrush(colorref(colour));
            FrameRect(self.dc, &area, brush);
            let _ = DeleteObject(HGDIOBJ(brush.0));
        }
    }

    /// Fills a rectangle with round corners and draws its border.
    pub fn round(&mut self, rect: Rect, radius: i32, fill: Rgb, border: Rgb) {
        // SAFETY: the pen and the brush are made, selected, used, put back
        // and deleted here.
        unsafe {
            let brush = CreateSolidBrush(colorref(fill));
            let pen = CreatePen(PS_SOLID, 1, colorref(border));
            let old_brush = SelectObject(self.dc, HGDIOBJ(brush.0));
            let old_pen = SelectObject(self.dc, HGDIOBJ(pen.0));
            let _ = RoundRect(
                self.dc,
                rect.x,
                rect.y,
                rect.right(),
                rect.bottom(),
                radius * 2,
                radius * 2,
            );
            SelectObject(self.dc, old_brush);
            SelectObject(self.dc, old_pen);
            let _ = DeleteObject(HGDIOBJ(brush.0));
            let _ = DeleteObject(HGDIOBJ(pen.0));
        }
    }

    /// Draws a text in a rectangle.
    pub fn text(&mut self, rect: Rect, text: &str, font: &Font, colour: Rgb, style: TextStyle) {
        let mut buffer: Vec<u16> = text.encode_utf16().collect();
        if buffer.is_empty() {
            return;
        }
        let mut area = win_rect(rect);
        let mut format = DT_NOPREFIX;
        if style.center {
            format |= DT_CENTER;
        }
        if style.middle {
            format |= DT_VCENTER | DT_SINGLELINE;
        }
        if style.wrap {
            format |= DT_WORDBREAK | DT_EDITCONTROL;
        }
        if style.ellipsis {
            format |= DT_END_ELLIPSIS | DT_SINGLELINE;
        }
        // SAFETY: the font is selected and put back here; the buffer and
        // the rect are local.
        unsafe {
            let old = SelectObject(self.dc, HGDIOBJ(font.0.0));
            SetBkMode(self.dc, TRANSPARENT);
            SetTextColor(self.dc, colorref(colour));
            DrawTextW(self.dc, &mut buffer, &mut area, format);
            SelectObject(self.dc, old);
        }
    }

    /// Draws the dotted frame of the keyboard focus.
    pub fn focus_rect(&mut self, rect: Rect) {
        let area = win_rect(rect);
        // SAFETY: the rect is local.
        let _ = unsafe { windows::Win32::Graphics::Gdi::DrawFocusRect(self.dc, &area) };
    }

    /// Draws a part of the theme of buttons, as a button of `window`
    /// would. `false` when there is no theme to draw with.
    pub fn button_part(&mut self, window: Hwnd, part: ButtonPart, state: i32, rect: Rect) -> bool {
        // SAFETY: the theme is opened, used and closed here; the rect is
        // local.
        unsafe {
            let theme = OpenThemeData(Some(window.raw()), w!("Button"));
            if theme.is_invalid() {
                return false;
            }
            let area = win_rect(rect);
            let drawn = DrawThemeBackground(theme, self.dc, part.id(), state, &area, None).is_ok();
            let _ = CloseThemeData(theme);
            drawn
        }
    }
}

/// A part of the theme of buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonPart {
    /// A push button.
    Push,
    /// The box of a check box.
    Check,
    /// The circle of a radio button.
    Radio,
}

impl ButtonPart {
    fn id(self) -> i32 {
        match self {
            ButtonPart::Push => BP_PUSHBUTTON.0,
            ButtonPart::Check => BP_CHECKBOX.0,
            ButtonPart::Radio => BP_RADIOBUTTON.0,
        }
    }
}

/// The size of the box of a check box in the theme of `window`.
pub fn check_box_size(window: Hwnd) -> Size {
    // SAFETY: the theme is opened, asked and closed here.
    unsafe {
        let theme = OpenThemeData(Some(window.raw()), w!("Button"));
        if theme.is_invalid() {
            return Size::new(13, 13);
        }
        let size = GetThemePartSize(theme, None, BP_CHECKBOX.0, 1, None, TS_TRUE)
            .unwrap_or(SIZE { cx: 13, cy: 13 });
        let _ = CloseThemeData(theme);
        Size::new(size.cx, size.cy)
    }
}

/// A brush of one colour, for the backgrounds of controls.
#[derive(Debug)]
pub struct Brush(HBRUSH);

impl Brush {
    /// A brush of this colour.
    pub fn new(colour: Rgb) -> Self {
        // SAFETY: no pointer is passed.
        Brush(unsafe { CreateSolidBrush(colorref(colour)) })
    }

    /// The handle, as the answer to [`Event::CtlColor`].
    pub fn reply(&self) -> Reply {
        Reply::Value(self.0.0 as isize)
    }
}

impl Drop for Brush {
    fn drop(&mut self) {
        // SAFETY: the brush belongs to this value.
        let _ = unsafe { DeleteObject(HGDIOBJ(self.0.0)) };
    }
}

// ----------------------------------------------------------------------
// Fonts and measuring
// ----------------------------------------------------------------------

/// What a font is made of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontSpec {
    /// The name of the family.
    pub face: String,
    /// The height in pixels; negative for the height of the characters.
    pub height: i32,
    /// 400 is regular, 600 semibold, 700 bold.
    pub weight: i32,
    /// Italic.
    pub italic: bool,
    /// Underlined.
    pub underline: bool,
}

/// A font. It is deleted when the value goes; keep it while a control
/// uses it.
#[derive(Debug)]
pub struct Font(HFONT);

impl Font {
    /// Makes a font.
    pub fn new(spec: &FontSpec) -> Self {
        let mut face = [0u16; 32];
        for (slot, unit) in face.iter_mut().zip(spec.face.encode_utf16().take(31)) {
            *slot = unit;
        }
        let description = LOGFONTW {
            lfHeight: spec.height,
            lfWeight: spec.weight,
            lfItalic: u8::from(spec.italic),
            lfUnderline: u8::from(spec.underline),
            lfQuality: windows::Win32::Graphics::Gdi::CLEARTYPE_QUALITY,
            lfFaceName: face,
            ..Default::default()
        };
        // SAFETY: points at a local struct.
        Font(unsafe { CreateFontIndirectW(&description) })
    }

    /// The face the system really took for this font.
    pub fn face(&self) -> String {
        let mut name = [0u16; 64];
        // SAFETY: the DC is made and deleted here; the buffer is local.
        unsafe {
            let dc = CreateCompatibleDC(None);
            let old = SelectObject(dc, HGDIOBJ(self.0.0));
            GetTextFaceW(dc, Some(&mut name));
            SelectObject(dc, old);
            let _ = DeleteDC(dc);
        }
        from_wide(&name)
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        // SAFETY: the font belongs to this value.
        let _ = unsafe { DeleteObject(HGDIOBJ(self.0.0)) };
    }
}

/// The font that the user has for messages, at this DPI.
pub fn message_font(dpi: u32) -> FontSpec {
    let mut metrics = NONCLIENTMETRICSW {
        cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32,
        ..Default::default()
    };
    // SAFETY: points at a local struct of the size it says.
    let found = unsafe {
        SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS.0,
            metrics.cbSize,
            Some(&mut metrics as *mut _ as *mut c_void),
            0,
            dpi,
        )
    }
    .is_ok();
    if !found {
        return FontSpec {
            face: "Segoe UI".to_owned(),
            height: -crate::geom::scale(12, dpi),
            weight: 400,
            italic: false,
            underline: false,
        };
    }
    let font = metrics.lfMessageFont;
    FontSpec {
        face: from_wide(&font.lfFaceName),
        height: font.lfHeight,
        weight: font.lfWeight.max(400),
        italic: false,
        underline: false,
    }
}

/// Measures texts in fonts, without a window.
pub struct Measurer(HDC);

impl Measurer {
    /// A measurer.
    pub fn new() -> Self {
        // SAFETY: makes a memory DC that this value deletes.
        Measurer(unsafe { CreateCompatibleDC(None) })
    }

    fn calc(&self, font: &Font, text: &str, width: Option<i32>) -> Size {
        let mut buffer: Vec<u16> = text.encode_utf16().collect();
        if buffer.is_empty() {
            buffer.push(u16::from(b' '));
        }
        let mut area = RECT {
            left: 0,
            top: 0,
            right: width.unwrap_or(0).max(1),
            bottom: 0,
        };
        let mut format = DT_CALCRECT | DT_NOPREFIX | DT_LEFT;
        format |= match width {
            Some(_) => DT_WORDBREAK | DT_EDITCONTROL,
            None => DT_SINGLELINE,
        };
        // SAFETY: the font is selected and put back; buffer and rect are
        // local.
        unsafe {
            let old = SelectObject(self.0, HGDIOBJ(font.0.0));
            DrawTextW(self.0, &mut buffer, &mut area, format);
            SelectObject(self.0, old);
        }
        Size::new(area.right - area.left, area.bottom - area.top)
    }

    /// The size of a text on one line.
    pub fn line(&self, font: &Font, text: &str) -> Size {
        self.calc(font, text, None)
    }

    /// The size of a text wrapped at `width`: the widest line and the
    /// height.
    pub fn wrapped(&self, font: &Font, text: &str, width: i32) -> Size {
        self.calc(font, text, Some(width))
    }

    /// The height of a line of a font, with the space between lines.
    pub fn line_height(&self, font: &Font) -> i32 {
        let mut metrics = TEXTMETRICW::default();
        // SAFETY: the font is selected and put back; the struct is local.
        unsafe {
            let old = SelectObject(self.0, HGDIOBJ(font.0.0));
            let _ = GetTextMetricsW(self.0, &mut metrics);
            SelectObject(self.0, old);
        }
        metrics.tmHeight + metrics.tmExternalLeading
    }
}

impl Default for Measurer {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Measurer {
    fn drop(&mut self) {
        // SAFETY: the DC belongs to this value.
        let _ = unsafe { DeleteDC(self.0) };
    }
}

// ----------------------------------------------------------------------
// Windows
// ----------------------------------------------------------------------

/// Makes a window of one of the classes of this program. `handler` gets
/// its events from the first one on.
pub fn create_window(
    class: Class,
    parent: Option<Hwnd>,
    title: &str,
    rect: Rect,
    handler: Handler,
) -> Hwnd {
    let (style, ex_style) = match class {
        Class::Main => (WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN, WINDOW_EX_STYLE(0)),
        Class::Popup => (
            WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN,
            WS_EX_DLGMODALFRAME | WS_EX_CONTROLPARENT,
        ),
        Class::Surface => (
            WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
            WS_EX_CONTROLPARENT,
        ),
        Class::Viewport => (
            WS_CHILD | WS_VISIBLE | WS_VSCROLL | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
            WS_EX_CONTROLPARENT,
        ),
    };
    let (x, y) = if class == Class::Main && rect.x == i32::MIN {
        (CW_USEDEFAULT, CW_USEDEFAULT)
    } else {
        (rect.x, rect.y)
    };
    let title = wide(title);
    PENDING.with(|pending| *pending.borrow_mut() = Some(handler));
    // SAFETY: the class is registered by `init`, the strings are local and
    // NUL-terminated, the parent is a window handle or none.
    let made = unsafe {
        CreateWindowExW(
            ex_style,
            class.name(),
            PCWSTR(title.as_ptr()),
            style,
            x,
            y,
            rect.w,
            rect.h,
            parent.map(Hwnd::raw),
            None,
            Some(instance()),
            None,
        )
    };
    PENDING.with(|pending| pending.borrow_mut().take());
    made.map(Hwnd::new).unwrap_or(Hwnd::NONE)
}

/// The kinds of controls that this program makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ControlKind {
    /// A static text that wraps.
    Label,
    /// A push button whose text may wrap.
    Push,
    /// A check box.
    Check,
    /// A radio button; `group` for the first of its group.
    Radio {
        /// The first of its group.
        group: bool,
    },
    /// A button that stays down: a check box drawn as a button.
    Toggle,
    /// A radio button drawn as a button.
    ToggleRadio {
        /// The first of its group.
        group: bool,
    },
    /// A line of text to type.
    Edit,
    /// A text that can be selected and copied, not changed.
    Value,
    /// A drop-down list.
    Combo,
    /// A progress bar; `marquee` when it has no end.
    Bar {
        /// Without an end.
        marquee: bool,
    },
    /// A rich edit control that only shows.
    Rich,
    /// A tree view.
    Tree,
    /// A text of many lines with a scroll bar, that only shows.
    Log,
}

/// Makes a control as a child of `parent`.
pub fn create_control(parent: Hwnd, kind: ControlKind, id: u16, text: &str) -> Hwnd {
    let child = WS_CHILD | WS_VISIBLE;
    let style = |bits: i32| WINDOW_STYLE(bits as u32);
    let (class, style, ex) = match kind {
        ControlKind::Label => (
            w!("Static"),
            child | WINDOW_STYLE(SS_LEFT | SS_NOPREFIX | SS_EDITCONTROL),
            WINDOW_EX_STYLE(0),
        ),
        ControlKind::Push => (
            w!("Button"),
            child | WS_TABSTOP | style(BS_PUSHBUTTON | BS_MULTILINE),
            WINDOW_EX_STYLE(0),
        ),
        ControlKind::Check => (
            w!("Button"),
            child | WS_TABSTOP | style(BS_AUTOCHECKBOX | BS_MULTILINE),
            WINDOW_EX_STYLE(0),
        ),
        ControlKind::Radio { group } => (
            w!("Button"),
            child
                | WS_TABSTOP
                | style(BS_RADIOBUTTON | BS_MULTILINE)
                | if group { WS_GROUP } else { WINDOW_STYLE(0) },
            WINDOW_EX_STYLE(0),
        ),
        ControlKind::Toggle => (
            w!("Button"),
            child | WS_TABSTOP | style(BS_AUTOCHECKBOX | BS_PUSHLIKE),
            WINDOW_EX_STYLE(0),
        ),
        ControlKind::ToggleRadio { group } => (
            w!("Button"),
            child
                | WS_TABSTOP
                | style(BS_RADIOBUTTON | BS_PUSHLIKE)
                | if group { WS_GROUP } else { WINDOW_STYLE(0) },
            WINDOW_EX_STYLE(0),
        ),
        ControlKind::Edit => (
            w!("Edit"),
            child | WS_TABSTOP | style(ES_AUTOHSCROLL),
            WS_EX_CLIENTEDGE,
        ),
        ControlKind::Value => (
            w!("Edit"),
            child | style(ES_MULTILINE | ES_READONLY),
            WINDOW_EX_STYLE(0),
        ),
        ControlKind::Combo => (
            w!("ComboBox"),
            child | WS_TABSTOP | WS_VSCROLL | style(CBS_DROPDOWNLIST),
            WINDOW_EX_STYLE(0),
        ),
        ControlKind::Bar { marquee } => (
            w!("msctls_progress32"),
            child | WINDOW_STYLE(if marquee { PBS_MARQUEE } else { 0 }),
            WINDOW_EX_STYLE(0),
        ),
        ControlKind::Rich => (
            MSFTEDIT_CLASS,
            child | style(ES_MULTILINE | ES_READONLY),
            WINDOW_EX_STYLE(0),
        ),
        ControlKind::Tree => (
            w!("SysTreeView32"),
            child | WS_TABSTOP | WINDOW_STYLE(TVS_FULLROWSELECT | TVS_SHOWSELALWAYS),
            WINDOW_EX_STYLE(0),
        ),
        ControlKind::Log => (
            w!("Edit"),
            child | WS_TABSTOP | WS_VSCROLL | style(ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL),
            WINDOW_EX_STYLE(0),
        ),
    };
    let text = wide(text);
    // SAFETY: system classes, local NUL-terminated strings, a parent handle
    // and the id of the control in place of a menu.
    let made = unsafe {
        CreateWindowExW(
            ex,
            class,
            PCWSTR(text.as_ptr()),
            style,
            0,
            0,
            0,
            0,
            Some(parent.raw()),
            Some(HMENU(usize::from(id) as *mut c_void)),
            Some(instance()),
            None,
        )
    };
    let made = made.map(Hwnd::new).unwrap_or(Hwnd::NONE);
    match kind {
        ControlKind::Rich => {
            send(
                made,
                EM_SETEVENTMASK,
                0,
                (ENM_REQUESTRESIZE | ENM_LINK) as isize,
            );
        }
        ControlKind::Tree => {
            let double = TVS_EX_DOUBLEBUFFER as isize;
            send(made, TVM_SETEXTENDEDSTYLE, double as usize, double);
        }
        ControlKind::Log => {
            send(made, EM_LIMITTEXT, 0x7fff_fffe, 0);
        }
        ControlKind::Value => {
            send(made, EM_SETMARGINS, 3, 0);
        }
        _ => {}
    }
    made
}

/// Destroys a window and its children.
pub fn destroy(window: Hwnd) {
    // SAFETY: a handle only.
    let _ = unsafe { DestroyWindow(window.raw()) };
}

/// Whether the handle names a window that exists.
pub fn exists(window: Hwnd) -> bool {
    // SAFETY: a handle only.
    unsafe { IsWindow(Some(window.raw())) }.as_bool()
}

/// The text of a window.
pub fn text(window: Hwnd) -> String {
    // SAFETY: a handle only.
    let length = unsafe { GetWindowTextLengthW(window.raw()) }.max(0) as usize;
    let mut buffer = vec![0u16; length + 1];
    // SAFETY: the buffer is local and as long as it says.
    let copied = unsafe { GetWindowTextW(window.raw(), &mut buffer) }.max(0) as usize;
    String::from_utf16_lossy(&buffer[..copied.min(length)])
}

/// The space left and right of the text of an edit control.
pub fn set_margins(window: Hwnd, pixels: i32) {
    let pixels = (pixels.clamp(0, 0xffff)) as isize;
    // EC_LEFTMARGIN | EC_RIGHTMARGIN, both widths in one number.
    send(window, EM_SETMARGINS, 3, pixels | (pixels << 16));
}

/// The length of the text of a window, in UTF-16 units.
pub fn text_length(window: Hwnd) -> u32 {
    // SAFETY: a handle only.
    unsafe { GetWindowTextLengthW(window.raw()) }.max(0) as u32
}

/// Sets the text of a window.
pub fn set_text(window: Hwnd, text: &str) {
    let text = wide(text);
    // SAFETY: the string is local and NUL-terminated.
    let _ = unsafe { SetWindowTextW(window.raw(), PCWSTR(text.as_ptr())) };
}

/// The class of a window, such as `Button`.
pub fn class_name(window: Hwnd) -> String {
    let mut buffer = [0u16; 64];
    // SAFETY: the buffer is local.
    unsafe { GetClassNameW(window.raw(), &mut buffer) };
    from_wide(&buffer)
}

/// The children of a window, in their z-order (the order of the keyboard).
pub fn children(window: Hwnd) -> Vec<Hwnd> {
    let mut out = Vec::new();
    // SAFETY: handles only.
    let mut child = unsafe { GetWindow(window.raw(), GW_CHILD) }.ok();
    while let Some(current) = child {
        if current.is_invalid() {
            break;
        }
        out.push(Hwnd::new(current));
        // SAFETY: handles only.
        child = unsafe { GetWindow(current, GW_HWNDNEXT) }.ok();
    }
    out
}

/// The parent of a window.
pub fn parent(window: Hwnd) -> Hwnd {
    // SAFETY: a handle only.
    unsafe { GetParent(window.raw()) }
        .map(Hwnd::new)
        .unwrap_or(Hwnd::NONE)
}

/// The top-level window that a window is in.
pub fn root(window: Hwnd) -> Hwnd {
    // SAFETY: a handle only.
    Hwnd::new(unsafe { GetAncestor(window.raw(), GA_ROOT) })
}

/// The id of a control.
pub fn control_id(window: Hwnd) -> u16 {
    // SAFETY: a handle only.
    (unsafe { GetDlgCtrlID(window.raw()) } & 0xffff) as u16
}

/// The inside of a window, from 0.
pub fn client_rect(window: Hwnd) -> Rect {
    let mut area = RECT::default();
    // SAFETY: the rect is local.
    let _ = unsafe { GetClientRect(window.raw(), &mut area) };
    rect_of(area)
}

/// The outside of a window, on the screen.
pub fn window_rect(window: Hwnd) -> Rect {
    let mut area = RECT::default();
    // SAFETY: the rect is local.
    let _ = unsafe { GetWindowRect(window.raw(), &mut area) };
    rect_of(area)
}

/// Where a child window is, in the inside of its parent.
pub fn rect_in_parent(window: Hwnd) -> Rect {
    let outer = window_rect(window);
    let mut corner = POINT {
        x: outer.x,
        y: outer.y,
    };
    let owner = parent(window);
    // SAFETY: the point is local.
    let _ = unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(owner.raw(), &mut corner) };
    Rect::new(corner.x, corner.y, outer.w, outer.h)
}

/// Whether a window and all its parents are shown.
pub fn is_visible(window: Hwnd) -> bool {
    // SAFETY: a handle only.
    unsafe { IsWindowVisible(window.raw()) }.as_bool()
}

/// Shows or hides a child window, or shows a top-level window without
/// activating it.
pub fn show(window: Hwnd, shown: bool) {
    // SAFETY: a handle only.
    let _ = unsafe { ShowWindow(window.raw(), if shown { SW_SHOWNA } else { SW_HIDE }) };
}

/// Shows a top-level window and lets it take the focus, as a program does
/// when it starts.
pub fn show_and_activate(window: Hwnd) {
    // SAFETY: a handle only.
    unsafe {
        let _ = ShowWindow(window.raw(), SW_SHOWNORMAL);
        let _ = UpdateWindow(window.raw());
    }
}

/// Shows a top-level window as `SW_SHOW` does, for a modal popup.
pub fn show_popup(window: Hwnd) {
    // SAFETY: a handle only.
    let _ = unsafe { ShowWindow(window.raw(), SW_SHOW) };
}

/// Enables or disables a window.
pub fn enable(window: Hwnd, enabled: bool) {
    // SAFETY: a handle only.
    let _ = unsafe { EnableWindow(window.raw(), enabled) };
}

/// Whether a window can be used.
pub fn is_enabled(window: Hwnd) -> bool {
    // SAFETY: a handle only.
    unsafe { IsWindowEnabled(window.raw()) }.as_bool()
}

/// Sets the font of a control. The font must outlive the control or be
/// replaced before it goes.
pub fn set_font(window: Hwnd, font: &Font) {
    send(window, WM_SETFONT, font.0.0 as usize, 1);
}

/// Stops or starts the drawing of a window, around large changes.
pub fn set_redraw(window: Hwnd, on: bool) {
    send(window, WM_SETREDRAW, usize::from(on), 0);
}

/// Draws a window and all its children again.
pub fn redraw_all(window: Hwnd) {
    // SAFETY: a handle only.
    let _ = unsafe {
        RedrawWindow(
            Some(window.raw()),
            None,
            None,
            RDW_ERASE | RDW_FRAME | RDW_INVALIDATE | RDW_ALLCHILDREN,
        )
    };
}

/// Marks a window to be painted again.
pub fn invalidate(window: Hwnd) {
    // SAFETY: a handle only.
    let _ = unsafe { InvalidateRect(Some(window.raw()), None, false) };
}

/// Moves and sizes child windows at once. With `order`, they also take this
/// order among their siblings (the order of the keyboard), after the
/// window `after`, or at the top.
pub fn place(windows: &[(Hwnd, Rect)], order: bool) {
    if windows.is_empty() {
        return;
    }
    let flags = SWP_NOACTIVATE
        | SWP_NOOWNERZORDER
        | if order {
            Default::default()
        } else {
            SWP_NOZORDER
        };
    // SAFETY: handles and numbers only.
    let started = unsafe {
        windows::Win32::UI::WindowsAndMessaging::BeginDeferWindowPos(windows.len() as i32)
    };
    let Ok(mut batch) = started else {
        return;
    };
    let mut previous: Option<HWND> = None;
    for (window, rect) in windows {
        let after = if order {
            Some(previous.unwrap_or(HWND_TOP))
        } else {
            None
        };
        // SAFETY: handles and numbers only.
        match unsafe {
            windows::Win32::UI::WindowsAndMessaging::DeferWindowPos(
                batch,
                window.raw(),
                after,
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                flags,
            )
        } {
            Ok(next) => batch = next,
            Err(_) => return,
        }
        previous = Some(window.raw());
    }
    // SAFETY: ends the batch begun above.
    let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::EndDeferWindowPos(batch) };
}

/// Moves and sizes one window, without changing its order or activating it.
pub fn set_rect(window: Hwnd, rect: Rect) {
    // SAFETY: numbers only.
    let _ = unsafe {
        SetWindowPos(
            window.raw(),
            None,
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        )
    };
}

/// The outer size of a window whose inside is `inside` at `dpi`.
pub fn outer_size(class: Class, inside: Size, dpi: u32) -> Size {
    let (style, ex) = match class {
        Class::Popup => (
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            WS_EX_DLGMODALFRAME | WS_EX_CONTROLPARENT,
        ),
        _ => (WS_OVERLAPPEDWINDOW, WINDOW_EX_STYLE(0)),
    };
    let mut area = RECT {
        left: 0,
        top: 0,
        right: inside.w,
        bottom: inside.h,
    };
    // SAFETY: the rect is local.
    let _ = unsafe { AdjustWindowRectExForDpi(&mut area, style, false, ex, dpi) };
    Size::new(area.right - area.left, area.bottom - area.top)
}

/// The size of the primary screen.
pub fn screen_size() -> Size {
    // SAFETY: numbers only.
    unsafe { Size::new(GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) }
}

/// The DPI of a window.
pub fn dpi_of(window: Hwnd) -> u32 {
    // SAFETY: a handle only.
    let dpi = unsafe { GetDpiForWindow(window.raw()) };
    if dpi == 0 { 96 } else { dpi }
}

/// Adds or removes bits of the style of a window.
pub fn set_style_bit(window: Hwnd, bit: StyleBit, on: bool) {
    let mask = match bit {
        StyleBit::Group => WS_GROUP.0,
        StyleBit::TabStop => WS_TABSTOP.0,
    } as isize;
    // SAFETY: a handle and numbers only.
    unsafe {
        let style = GetWindowLongPtrW(window.raw(), GWL_STYLE);
        let wanted = if on { style | mask } else { style & !mask };
        if wanted != style {
            SetWindowLongPtrW(window.raw(), GWL_STYLE, wanted);
        }
    }
}

/// Whether a window has a bit of style.
pub fn has_style_bit(window: Hwnd, bit: StyleBit) -> bool {
    let mask = match bit {
        StyleBit::Group => WS_GROUP.0,
        StyleBit::TabStop => WS_TABSTOP.0,
    } as isize;
    // SAFETY: a handle only.
    unsafe { GetWindowLongPtrW(window.raw(), GWL_STYLE) & mask != 0 }
}

/// Bits of the style of a window that change after it was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StyleBit {
    /// The first of a group of radio buttons.
    Group,
    /// A stop of the Tab key.
    TabStop,
}

/// The window with the keyboard focus on this thread.
pub fn focus() -> Hwnd {
    // SAFETY: no arguments.
    Hwnd::new(unsafe { GetFocus() })
}

/// Gives the keyboard focus to a window of this thread.
pub fn set_focus(window: Hwnd) {
    // SAFETY: a handle only.
    let _ = unsafe { SetFocus(Some(window.raw())) };
}

/// Sets the title of a top-level window.
pub fn set_title(window: Hwnd, title: &str) {
    set_text(window, title);
}

/// Dark or light title bar.
pub fn set_dark_title(window: Hwnd, dark: bool) {
    let value: i32 = i32::from(dark);
    // SAFETY: points at a local value of the size it says.
    let _ = unsafe {
        DwmSetWindowAttribute(
            window.raw(),
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &value as *const i32 as *const c_void,
            4,
        )
    };
}

/// Which variant of the system theme a control draws with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Theme {
    /// The usual one.
    Light,
    /// The dark one of Explorer (buttons, scroll bars, tree views).
    DarkExplorer,
    /// The dark one of the file dialogs (edits, combo boxes).
    DarkCfd,
}

/// Sets the theme variant of a control.
pub fn set_theme(window: Hwnd, theme: Theme) {
    let name = match theme {
        Theme::Light => w!("Explorer"),
        Theme::DarkExplorer => w!("DarkMode_Explorer"),
        Theme::DarkCfd => w!("DarkMode_CFD"),
    };
    // SAFETY: constant strings.
    let _ = unsafe { SetWindowTheme(window.raw(), name, PCWSTR::null()) };
}

// ----------------------------------------------------------------------
// Controls
// ----------------------------------------------------------------------

/// Whether a check box or radio button is ticked.
pub fn is_checked(window: Hwnd) -> bool {
    send(window, BM_GETCHECK, 0, 0) == BST_CHECKED.0 as isize
}

/// Ticks a check box or radio button, or not.
pub fn set_checked(window: Hwnd, checked: bool) {
    send(window, BM_SETCHECK, usize::from(checked), 0);
}

/// Draws a push button as the default button, or not.
pub fn set_default_button(window: Hwnd, default: bool) {
    let style = if default {
        BS_DEFPUSHBUTTON
    } else {
        BS_PUSHBUTTON
    } | BS_MULTILINE;
    send(window, BM_SETSTYLE, style as usize, 1);
}

/// Puts the shield of the administrator on a button.
pub fn set_shield(window: Hwnd) {
    send(window, windows::Win32::UI::Controls::BCM_SETSHIELD, 0, 1);
}

/// The grey example text of an empty edit control.
pub fn set_cue(window: Hwnd, text: &str) {
    let text = wide(text);
    // SAFETY: the string is local and NUL-terminated.
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::SendMessageW(
            window.raw(),
            EM_SETCUEBANNER,
            Some(WPARAM(0)),
            Some(LPARAM(text.as_ptr() as isize)),
        )
    };
}

/// The selection of an edit control: where it starts and ends.
pub fn selection(window: Hwnd) -> (u32, u32) {
    let mut start = 0u32;
    let mut end = 0u32;
    // SAFETY: both point at local values.
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::SendMessageW(
            window.raw(),
            EM_GETSEL,
            Some(WPARAM(&mut start as *mut u32 as usize)),
            Some(LPARAM(&mut end as *mut u32 as isize)),
        )
    };
    (start, end)
}

/// Selects a part of the text of an edit control.
pub fn select(window: Hwnd, start: u32, end: u32) {
    send(window, EM_SETSEL, start as usize, end as isize);
}

/// Replaces the selection of an edit control with a text.
pub fn replace_selection(window: Hwnd, text: &str) {
    let text = wide(text);
    // SAFETY: the string is local and NUL-terminated.
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::SendMessageW(
            window.raw(),
            EM_REPLACESEL,
            Some(WPARAM(0)),
            Some(LPARAM(text.as_ptr() as isize)),
        )
    };
}

/// The first line that a multi-line edit control shows.
pub fn first_visible_line(window: Hwnd) -> i32 {
    send(window, EM_GETFIRSTVISIBLELINE, 0, 0) as i32
}

/// Scrolls a multi-line edit control by lines.
pub fn scroll_lines(window: Hwnd, lines: i32) {
    send(window, EM_LINESCROLL, 0, lines as isize);
}

/// Empties a drop-down list.
pub fn combo_clear(window: Hwnd) {
    send(window, CB_RESETCONTENT, 0, 0);
}

/// Adds an entry to a drop-down list.
pub fn combo_add(window: Hwnd, text: &str) {
    let text = wide(text);
    // SAFETY: the string is local and NUL-terminated; the list copies it.
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::SendMessageW(
            window.raw(),
            CB_ADDSTRING,
            Some(WPARAM(0)),
            Some(LPARAM(text.as_ptr() as isize)),
        )
    };
}

/// Chooses an entry of a drop-down list, or none.
pub fn combo_select(window: Hwnd, index: Option<usize>) {
    send(window, CB_SETCURSEL, index.unwrap_or(usize::MAX), 0);
}

/// The chosen entry of a drop-down list.
pub fn combo_selected(window: Hwnd) -> Option<usize> {
    usize::try_from(send(window, CB_GETCURSEL, 0, 0)).ok()
}

/// Sets how far a progress bar is, in thousandths.
pub fn set_progress(window: Hwnd, permille: i32) {
    send(window, PBM_SETRANGE32, 0, 1000);
    send(window, PBM_SETPOS, permille.clamp(0, 1000) as usize, 0);
}

/// Starts or stops the animation of a progress bar without an end.
pub fn set_marquee(window: Hwnd, on: bool) {
    send(window, PBM_SETMARQUEE, usize::from(on), 30);
}

/// How a part of the text of a rich edit control is written.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CharStyle {
    /// Bold.
    pub bold: bool,
    /// Italic.
    pub italic: bool,
    /// A link: shown as one and reported when clicked.
    pub link: bool,
    /// Another face, such as a fixed-width one.
    pub face: Option<String>,
    /// The height in twentieths of a point, when not the default.
    pub twips: Option<i32>,
    /// The colour.
    pub colour: Option<Rgb>,
}

/// Sets the text of a rich edit control. Paragraphs end in `\r`.
pub fn rich_set_text(window: Hwnd, text: &str) {
    set_text(window, text);
}

fn rich_select(window: Hwnd, start: i32, end: i32) {
    let mut range = CHARRANGE {
        cpMin: start,
        cpMax: end,
    };
    send_ptr(window, EM_EXSETSEL, 0, &mut range);
}

/// Writes the characters from `start` to `end` of a rich edit control in a
/// style.
pub fn rich_style(window: Hwnd, start: i32, end: i32, style: &CharStyle) {
    rich_select(window, start, end);
    let mut format = CHARFORMAT2W::default();
    format.Base.cbSize = std::mem::size_of::<CHARFORMAT2W>() as u32;
    let mut mask = CFM_BOLD | CFM_ITALIC | CFM_LINK;
    let mut effects = CFE_EFFECTS(0);
    if style.bold {
        effects |= CFE_BOLD;
    }
    if style.italic {
        effects |= CFE_ITALIC;
    }
    if style.link {
        effects |= CFE_LINK;
    }
    if let Some(face) = &style.face {
        mask |= CFM_FACE;
        for (slot, unit) in format
            .Base
            .szFaceName
            .iter_mut()
            .zip(face.encode_utf16().take(31))
        {
            *slot = unit;
        }
    }
    if let Some(twips) = style.twips {
        mask |= CFM_SIZE;
        format.Base.yHeight = twips;
    }
    if let Some(colour) = style.colour {
        mask |= CFM_COLOR;
        format.Base.crTextColor = colorref(colour);
    }
    format.Base.dwMask = mask;
    format.Base.dwEffects = effects;
    send_ptr(
        window,
        EM_SETCHARFORMAT,
        SCF_SELECTION as usize,
        &mut format,
    );
}

/// How a paragraph of a rich edit control is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ParaStyle {
    /// A bullet in front.
    pub bullet: bool,
    /// A number in front, from this one.
    pub number: Option<u16>,
    /// The indent of the text, in twips.
    pub indent: i32,
    /// The space above, in twips.
    pub before: i32,
    /// The space below, in twips.
    pub after: i32,
}

/// Lays out the paragraphs from `start` to `end` of a rich edit control.
pub fn rich_para(window: Hwnd, start: i32, end: i32, style: ParaStyle) {
    rich_select(window, start, end);
    let mut format = PARAFORMAT2::default();
    format.Base.cbSize = std::mem::size_of::<PARAFORMAT2>() as u32;
    format.Base.dwMask = PFM_NUMBERING
        | PFM_STARTINDENT
        | PFM_OFFSET
        | PFM_SPACEBEFORE
        | PFM_SPACEAFTER
        | PFM_NUMBERINGSTART
        | PFM_NUMBERINGSTYLE
        | PFM_NUMBERINGTAB;
    if style.bullet {
        format.Base.wNumbering = PFN_BULLET;
    } else if let Some(number) = style.number {
        format.Base.wNumbering = PFN_ARABIC;
        format.wNumberingStart = number;
        format.wNumberingStyle = PFNS_PERIOD;
    }
    if style.bullet || style.number.is_some() {
        format.Base.dxStartIndent = style.indent;
        format.Base.dxOffset = 300;
        format.wNumberingTab = 300;
    } else {
        format.Base.dxStartIndent = style.indent;
    }
    format.dySpaceBefore = style.before;
    format.dySpaceAfter = style.after;
    send_ptr(window, EM_SETPARAFORMAT, 0, &mut format);
}

/// The background of a rich edit control.
pub fn rich_background(window: Hwnd, colour: Rgb) {
    send(window, EM_SETBKGNDCOLOR, 0, colour.colorref() as isize);
}

/// Asks a rich edit control for the height of its content, which comes
/// back as [`Event::RequestResize`] to its parent before this returns.
pub fn rich_request_height(window: Hwnd) {
    send(window, EM_REQUESTRESIZE, 0, 0);
}

/// Removes the selection of a rich edit control.
pub fn rich_unselect(window: Hwnd) {
    rich_select(window, 0, 0);
}

/// Empties a tree view.
pub fn tree_clear(window: Hwnd) {
    send(window, TVM_DELETEITEM, 0, TVI_ROOT.0);
}

/// Adds an item to a tree view, under `parent` or at the top, and returns
/// it.
pub fn tree_add(
    window: Hwnd,
    parent: Option<isize>,
    text: &str,
    param: isize,
    bold: bool,
) -> isize {
    let mut text = wide(text);
    let mut insert = TVINSERTSTRUCTW {
        hParent: windows::Win32::UI::Controls::HTREEITEM(parent.unwrap_or(TVI_ROOT.0)),
        hInsertAfter: TVI_LAST,
        ..Default::default()
    };
    insert.Anonymous.item = TVITEMW {
        mask: TVIF_TEXT | TVIF_PARAM | TVIF_STATE,
        state: if bold { TVIS_BOLD } else { Default::default() },
        stateMask: TVIS_BOLD,
        pszText: PWSTR(text.as_mut_ptr()),
        lParam: LPARAM(param),
        ..Default::default()
    };
    send_ptr(window, TVM_INSERTITEMW, 0, &mut insert)
}

/// Changes the text of an item of a tree view.
pub fn tree_set_text(window: Hwnd, item: isize, text: &str) {
    let mut text = wide(text);
    let mut change = TVITEMW {
        mask: TVIF_TEXT,
        hItem: windows::Win32::UI::Controls::HTREEITEM(item),
        pszText: PWSTR(text.as_mut_ptr()),
        ..Default::default()
    };
    send_ptr(window, TVM_SETITEMW, 0, &mut change);
}

/// Selects an item of a tree view.
pub fn tree_select(window: Hwnd, item: isize) {
    send(window, TVM_SELECTITEM, TVGN_CARET as usize, item);
}

/// Opens an item of a tree view.
pub fn tree_expand(window: Hwnd, item: isize) {
    send(window, TVM_EXPAND, TVE_EXPAND.0 as usize, item);
}

/// The texts of the items of a tree view, the children after their
/// parent.
pub fn tree_texts(window: Hwnd) -> Vec<String> {
    use windows::Win32::UI::Controls::{
        TVGN_CHILD, TVGN_NEXT, TVGN_ROOT, TVM_GETITEMW, TVM_GETNEXTITEM,
    };
    fn walk(window: Hwnd, first: isize, out: &mut Vec<String>) {
        let mut item = first;
        while item != 0 {
            let mut buffer = [0u16; 260];
            let mut query = TVITEMW {
                mask: TVIF_TEXT,
                hItem: windows::Win32::UI::Controls::HTREEITEM(item),
                pszText: PWSTR(buffer.as_mut_ptr()),
                cchTextMax: buffer.len() as i32,
                ..Default::default()
            };
            send_ptr(window, TVM_GETITEMW, 0, &mut query);
            out.push(from_wide(&buffer));
            let child = send(window, TVM_GETNEXTITEM, TVGN_CHILD as usize, item);
            walk(window, child, out);
            item = send(window, TVM_GETNEXTITEM, TVGN_NEXT as usize, item);
        }
    }
    let mut out = Vec::new();
    let root = send(window, TVM_GETNEXTITEM, TVGN_ROOT as usize, 0);
    walk(window, root, &mut out);
    out
}

/// Where the inside of a window starts on the screen.
pub fn client_origin(window: Hwnd) -> (i32, i32) {
    let mut point = POINT::default();
    // SAFETY: the point is local.
    let _ = unsafe { windows::Win32::Graphics::Gdi::ClientToScreen(window.raw(), &mut point) };
    (point.x, point.y)
}

/// The colours and the line height of a tree view.
pub fn tree_style(window: Hwnd, back: Rgb, text: Rgb, item_height: i32) {
    send(window, TVM_SETBKCOLOR, 0, back.colorref() as isize);
    send(window, TVM_SETTEXTCOLOR, 0, text.colorref() as isize);
    send(window, TVM_SETITEMHEIGHT, item_height as usize, 0);
}

// ----------------------------------------------------------------------
// Scroll bars and timers
// ----------------------------------------------------------------------

/// Sets the vertical scroll bar of a window: the height of the content,
/// the height that is shown, and the place. Returns the place it took.
pub fn set_vscroll(window: Hwnd, content: i32, page: i32, position: i32) -> i32 {
    let info = SCROLLINFO {
        cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
        // The bar stays when there is nothing to scroll, so that the width
        // of the inside does not change with the content.
        fMask: SIF_RANGE
            | SIF_PAGE
            | SIF_POS
            | windows::Win32::UI::WindowsAndMessaging::SIF_DISABLENOSCROLL,
        nMin: 0,
        nMax: (content - 1).max(0),
        nPage: page.max(0) as u32,
        nPos: position,
        nTrackPos: 0,
    };
    // SAFETY: points at a local struct.
    unsafe { SetScrollInfo(window.raw(), SB_VERT, &info, true) }
}

/// Whether the vertical scroll bar of a window is at its end, or has
/// nothing to scroll.
pub fn scrolled_to_end(window: Hwnd) -> bool {
    let mut info = SCROLLINFO {
        cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
        fMask: SIF_ALL,
        ..Default::default()
    };
    // SAFETY: points at a local struct.
    if unsafe { GetScrollInfo(window.raw(), SB_VERT, &mut info) }.is_err() {
        return true;
    }
    info.nPos + info.nPage.max(1) as i32 > info.nMax
}

fn scroll_track(window: Hwnd) -> i32 {
    let mut info = SCROLLINFO {
        cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
        fMask: SIF_ALL | SIF_TRACKPOS,
        ..Default::default()
    };
    // SAFETY: points at a local struct.
    let _ = unsafe { GetScrollInfo(window.raw(), SB_VERT, &mut info) };
    info.nTrackPos
}

/// Starts a timer that sends [`Event::Timer`] every `every`.
pub fn set_timer(window: Hwnd, id: usize, every: Duration) {
    // SAFETY: numbers only; no callback.
    unsafe { SetTimer(Some(window.raw()), id, every.as_millis() as u32, None) };
}

/// Stops a timer.
pub fn kill_timer(window: Hwnd, id: usize) {
    // SAFETY: numbers only.
    let _ = unsafe { KillTimer(Some(window.raw()), id) };
}

/// Posts [`Event::Posted`] with `code` to a window, to be handled after the
/// message that runs now.
pub fn post(window: Hwnd, code: usize) {
    // SAFETY: numbers only.
    let _ = unsafe { PostMessageW(Some(window.raw()), WM_POSTED, WPARAM(code), LPARAM(0)) };
}

/// Wakes a window from any thread with [`Event::Wake`]. Several wake-ups
/// before the window handled the first come as one.
#[derive(Debug, Clone)]
pub struct Waker {
    window: Hwnd,
    pending: Arc<AtomicBool>,
}

impl Waker {
    /// A waker for `window`.
    pub fn new(window: Hwnd) -> Self {
        Waker {
            window,
            pending: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Posts the wake-up unless one waits already.
    pub fn wake(&self) {
        if !self.pending.swap(true, Ordering::AcqRel) {
            // SAFETY: numbers only; PostMessage may be called from any
            // thread.
            let _ = unsafe { PostMessageW(Some(self.window.raw()), WM_WAKE, WPARAM(0), LPARAM(0)) };
        }
    }

    /// Called by the window when it handles the wake-up, before it looks
    /// for news, so that news after this point wake it again.
    pub fn woken(&self) {
        self.pending.store(false, Ordering::Release);
    }
}

// ----------------------------------------------------------------------
// Telling the user outside the window
// ----------------------------------------------------------------------

/// The one icon of a window in the notification area.
const NOTIFICATION_ICON: u32 = 1;

fn notification_icon(window: Hwnd) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window.raw(),
        uID: NOTIFICATION_ICON,
        ..Default::default()
    }
}

/// A text in a field of a fixed length: cut where it does not fit, never in
/// the middle of a character, and ended with a zero.
fn fixed<const N: usize>(text: &str) -> [u16; N] {
    let mut field = [0u16; N];
    let mut length = 0;
    for character in text.chars() {
        let mut units = [0u16; 2];
        let units = character.encode_utf16(&mut units);
        if length + units.len() >= N {
            break;
        }
        field[length..length + units.len()].copy_from_slice(units);
        length += units.len();
    }
    field
}

/// Shows a notification of Windows for a window: a heading and a text next
/// to the clock, with the sound of a notification, and an icon in the
/// notification area. A click on either comes back as
/// [`Event::NotificationClicked`]. The icon stays until [`tell_user_end`].
///
/// Windows shows at most 63 characters of the heading and 255 of the text.
/// Returns whether Windows took the notification.
pub fn tell_user(window: Hwnd, title: &str, text: &str) -> bool {
    let mut data = notification_icon(window);
    data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    data.uCallbackMessage = WM_NOTIFICATION;
    data.hIcon = app_icon();
    data.szTip = fixed(title);
    // SAFETY: points at a local struct of the size it says.
    // The icon may still be there from the request before: then adding it
    // fails, and it is only changed.
    let _ = unsafe { Shell_NotifyIconW(NIM_ADD, &data) };
    data.uFlags |= NIF_INFO;
    data.szInfoTitle = fixed(title);
    data.szInfo = fixed(text);
    data.dwInfoFlags = NIIF_WARNING;
    // SAFETY: as above.
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) }.as_bool()
}

/// Takes the notification of [`tell_user`] and its icon away. Nothing happens
/// when there is none.
pub fn tell_user_end(window: Hwnd) {
    let data = notification_icon(window);
    // SAFETY: points at a local struct of the size it says.
    let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
}

/// Lets the button of a window in the taskbar flash until the window comes
/// to the front, or stops that. A window in front does not flash.
pub fn flash(window: Hwnd, on: bool) {
    let info = FLASHWINFO {
        cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
        hwnd: window.raw(),
        dwFlags: if on {
            FLASHW_ALL | FLASHW_TIMERNOFG
        } else {
            FLASHW_STOP
        },
        uCount: 0,
        dwTimeout: 0,
    };
    // SAFETY: points at a local struct of the size it says.
    let _ = unsafe { FlashWindowEx(&info) };
}

/// Brings a window to the front, as the answer to a click of the user.
pub fn bring_to_front(window: Hwnd) {
    // SAFETY: a handle only.
    unsafe {
        if IsIconic(window.raw()).as_bool() {
            let _ = ShowWindow(window.raw(), SW_RESTORE);
        }
        let _ = SetForegroundWindow(window.raw());
    }
}

// ----------------------------------------------------------------------
// The message loop
// ----------------------------------------------------------------------

/// A message taken from the queue of this thread.
pub struct Message(MSG);

/// The keys the loop cares about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// Page Up.
    PageUp,
    /// Page Down.
    PageDown,
}

impl Message {
    /// The window it is for.
    pub fn window(&self) -> Hwnd {
        Hwnd::new(self.0.hwnd)
    }

    /// Whether the program is asked to end.
    pub fn is_quit(&self) -> bool {
        self.0.message == windows::Win32::UI::WindowsAndMessaging::WM_QUIT
    }

    /// Whether it comes from the keyboard.
    pub fn is_key(&self) -> bool {
        (WM_KEYDOWN..=windows::Win32::UI::WindowsAndMessaging::WM_SYSCHAR).contains(&self.0.message)
    }

    /// Whether it is the Escape key going down.
    pub fn is_escape(&self) -> bool {
        self.0.message == WM_KEYDOWN && self.0.wParam.0 == usize::from(KEY_ESCAPE)
    }

    /// The key, when it is a key going down that the loop cares about.
    pub fn key(&self) -> Option<Key> {
        if self.0.message != WM_KEYDOWN {
            return None;
        }
        match self.0.wParam.0 as u16 {
            code if code == VK_PRIOR.0 => Some(Key::PageUp),
            code if code == VK_NEXT.0 => Some(Key::PageDown),
            _ => None,
        }
    }

    /// The turn of the wheel, when it is a wheel message.
    pub fn wheel(&self) -> Option<i32> {
        (self.0.message == WM_MOUSEWHEEL)
            .then_some(((self.0.wParam.0 >> 16) & 0xffff) as u16 as i16 as i32)
    }
}

/// Waits for the next message. `None` when the program is asked to end.
pub fn next_message() -> Option<Message> {
    let mut message = MSG::default();
    // SAFETY: the struct is local.
    let result = unsafe { GetMessageW(&mut message, None, 0, 0) };
    (result.0 > 0).then_some(Message(message))
}

/// The next message, if there is one, without waiting.
pub fn peek_message() -> Option<Message> {
    let mut message = MSG::default();
    // SAFETY: the struct is local.
    let found = unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool();
    found.then_some(Message(message))
}

/// Handles a message: as a key of `dialog` (Tab, Enter, Escape) when it is
/// one, otherwise by its window.
pub fn dispatch_message(message: &Message, dialog: Option<Hwnd>) {
    if let Some(dialog) = dialog {
        // SAFETY: the message is one taken from the queue, or the key of
        // `Message::key_down`, whose parameters are plain numbers.
        if unsafe { IsDialogMessageW(dialog.raw(), &message.0) }.as_bool() {
            return;
        }
    }
    // SAFETY: as above.
    unsafe {
        let _ = TranslateMessage(&message.0);
        DispatchMessageW(&message.0);
    }
}

/// Asks the message loop of this thread to end.
pub fn quit() {
    // SAFETY: a number only.
    unsafe { PostQuitMessage(0) };
}

/// Handles the messages of this thread for a while, for tests.
pub fn pump(time: Duration) {
    let end = Instant::now() + time;
    loop {
        while let Some(message) = peek_message() {
            dispatch_message(&message, None);
        }
        if Instant::now() >= end {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

// ----------------------------------------------------------------------
// Tooltips
// ----------------------------------------------------------------------

/// Makes the tooltip window of `owner`.
pub fn tooltip_new(owner: Hwnd, max_width: i32) -> Hwnd {
    // SAFETY: a system class, constant strings and handles.
    let made = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST,
            TOOLTIPS_CLASSW,
            PCWSTR::null(),
            WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP | TTS_NOPREFIX),
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            Some(owner.raw()),
            None,
            Some(instance()),
            None,
        )
    };
    let tip = made.map(Hwnd::new).unwrap_or(Hwnd::NONE);
    send(tip, TTM_SETMAXTIPWIDTH, 0, max_width as isize);
    tip
}

fn tool(owner: Hwnd, id: usize, rect: Rect, text: &mut [u16]) -> TTTOOLINFOW {
    TTTOOLINFOW {
        cbSize: std::mem::size_of::<TTTOOLINFOW>() as u32,
        uFlags: TTF_SUBCLASS,
        hwnd: owner.raw(),
        uId: id,
        rect: win_rect(rect),
        lpszText: PWSTR(text.as_mut_ptr()),
        ..Default::default()
    }
}

/// Shows `text` when the mouse rests on `rect` of `owner`. A rectangle of
/// the owner is used, not the control, so that a disabled button tells why
/// it is disabled too.
pub fn tooltip_add(tip: Hwnd, owner: Hwnd, id: usize, rect: Rect, text: &str) {
    let mut text = wide(text);
    let mut info = tool(owner, id, rect, &mut text);
    send_ptr(tip, TTM_ADDTOOLW, 0, &mut info);
}

/// Changes the text and the place of a tool.
pub fn tooltip_update(tip: Hwnd, owner: Hwnd, id: usize, rect: Rect, text: &str) {
    let mut text = wide(text);
    let mut info = tool(owner, id, rect, &mut text);
    send_ptr(tip, TTM_NEWTOOLRECTW, 0, &mut info);
    send_ptr(tip, TTM_UPDATETIPTEXTW, 0, &mut info);
}

/// Shows `text` when the mouse rests on `control`, a child of `owner`, or
/// changes the text when it is there already (`added`).
pub fn tooltip_control(tip: Hwnd, owner: Hwnd, control: Hwnd, text: &str, added: bool) {
    let mut text = wide(text);
    let mut info = tool(owner, control.0 as usize, Rect::default(), &mut text);
    info.uFlags = TTF_IDISHWND | TTF_SUBCLASS;
    if added {
        send_ptr(tip, TTM_UPDATETIPTEXTW, 0, &mut info);
    } else {
        send_ptr(tip, TTM_ADDTOOLW, 0, &mut info);
    }
}

/// Removes the tool of a control.
pub fn tooltip_remove_control(tip: Hwnd, owner: Hwnd, control: Hwnd) {
    let mut nothing = [0u16; 1];
    let mut info = tool(owner, control.0 as usize, Rect::default(), &mut nothing);
    info.uFlags = TTF_IDISHWND;
    send_ptr(tip, TTM_DELTOOLW, 0, &mut info);
}

/// Removes a tool.
pub fn tooltip_remove(tip: Hwnd, owner: Hwnd, id: usize) {
    let mut nothing = [0u16; 1];
    let mut info = tool(owner, id, Rect::default(), &mut nothing);
    send_ptr(tip, TTM_DELTOOLW, 0, &mut info);
}

// ----------------------------------------------------------------------
// The system
// ----------------------------------------------------------------------

/// Whether apps are to be light, as the user set it. `None` when the
/// setting is not there (before Windows 10).
pub fn apps_use_light_theme() -> Option<bool> {
    let mut value = 0u32;
    let mut size = 4u32;
    // SAFETY: reads a value into a local of the size given; the key and
    // the name are constants.
    let error = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut c_void),
            Some(&mut size),
        )
    };
    error.is_ok().then_some(value != 0)
}

/// Whether the high contrast mode is on.
pub fn high_contrast() -> bool {
    let mut contrast = HIGHCONTRASTW {
        cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    // SAFETY: points at a local struct of the size it says.
    let found = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            Some(&mut contrast as *mut _ as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    found && contrast.dwFlags.contains(HCF_HIGHCONTRASTON)
}

/// The colours of the system, for the high contrast mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SysColor {
    /// The background of windows.
    Window,
    /// The text of windows.
    WindowText,
    /// The face of buttons.
    ButtonFace,
    /// The text of buttons.
    ButtonText,
    /// Text that is not available.
    GrayText,
    /// The background of a selection.
    Highlight,
    /// The text of a selection.
    HighlightText,
    /// Links.
    HotLight,
}

/// A colour of the system.
pub fn sys_color(which: SysColor) -> Rgb {
    let index = match which {
        SysColor::Window => 5,
        SysColor::WindowText => 8,
        SysColor::ButtonFace => 15,
        SysColor::ButtonText => 18,
        SysColor::GrayText => 17,
        SysColor::Highlight => 13,
        SysColor::HighlightText => 14,
        SysColor::HotLight => 26,
    };
    // SAFETY: a number only.
    Rgb::from_colorref(unsafe { GetSysColor(SYS_COLOR_INDEX(index)) })
}

/// Whether this process runs with the rights of an administrator.
pub fn is_elevated() -> bool {
    let mut token = HANDLE::default();
    // SAFETY: the handle is local and closed below.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.is_err() {
        return false;
    }
    let mut elevation = TOKEN_ELEVATION::default();
    let mut size = 0u32;
    // SAFETY: reads into a local struct of the size given.
    let found = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        )
    }
    .is_ok();
    // SAFETY: the handle was opened above.
    let _ = unsafe { windows::Win32::Foundation::CloseHandle(token) };
    found && elevation.TokenIsElevated != 0
}

/// Puts a text on the clipboard. `false` when the clipboard was busy.
pub fn copy_text(owner: Hwnd, text: &str) -> bool {
    let units = wide(text);
    let bytes = units.len() * 2;
    // SAFETY: the memory is allocated, filled within its size and given to
    // the clipboard, which owns it afterwards; on failure it is freed.
    unsafe {
        if OpenClipboard(Some(owner.raw())).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let done = match GlobalAlloc(GMEM_MOVEABLE, bytes) {
            Ok(memory) => {
                let target = GlobalLock(memory) as *mut u16;
                if target.is_null() {
                    let _ = GlobalFree(Some(memory));
                    false
                } else {
                    std::ptr::copy_nonoverlapping(units.as_ptr(), target, units.len());
                    let _ = GlobalUnlock(memory);
                    match SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(memory.0))) {
                        Ok(_) => true,
                        Err(_) => {
                            let _ = GlobalFree(Some(HGLOBAL(memory.0)));
                            false
                        }
                    }
                }
            }
            Err(_) => false,
        };
        let _ = CloseClipboard();
        done
    }
}

/// Opens an address in the browser of the user.
pub fn open_url(owner: Hwnd, url: &str) -> bool {
    let url = wide(url);
    // SAFETY: local NUL-terminated strings and a handle.
    let result = unsafe {
        ShellExecuteW(
            Some(owner.raw()),
            w!("open"),
            PCWSTR(url.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    result.0 as isize > 32
}

/// Why a program could not be started as administrator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    /// The user said no when Windows asked.
    Cancelled,
    /// Anything else, in the words of Windows.
    Failed(String),
}

/// Starts a program as administrator (Windows asks the user). `Ok` once
/// it has started.
pub fn run_as_administrator(owner: Hwnd, program: &str, arguments: &str) -> Result<(), RunError> {
    let program = wide(program);
    let arguments = wide(arguments);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        hwnd: owner.raw(),
        lpVerb: w!("runas"),
        lpFile: PCWSTR(program.as_ptr()),
        lpParameters: PCWSTR(arguments.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: points at a local struct whose strings live until it returns.
    unsafe { ShellExecuteExW(&mut info) }.map_err(|error| {
        // ERROR_CANCELLED as an HRESULT.
        if error.code().0 as u32 == 0x8007_04c7 {
            RunError::Cancelled
        } else {
            RunError::Failed(error.message())
        }
    })
}

/// Shows a message with an error sign and waits for OK.
pub fn message_box(owner: Option<Hwnd>, title: &str, text: &str) {
    let title = wide(title);
    let text = wide(text);
    // SAFETY: local NUL-terminated strings and a handle.
    unsafe {
        MessageBoxW(
            owner.map(Hwnd::raw),
            PCWSTR(text.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONERROR,
        )
    };
}

/// Shows a message with an information sign and waits for OK, without a
/// window of the program.
pub fn message_box_info(title: &str, text: &str) {
    let title = wide(title);
    let text = wide(text);
    // SAFETY: local NUL-terminated strings.
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | windows::Win32::UI::WindowsAndMessaging::MB_ICONINFORMATION,
        )
    };
}

/// Asks a question with own buttons and a warning sign. Returns the id of
/// the button chosen, or `None` when the dialog was closed.
pub fn task_dialog(
    owner: Hwnd,
    title: &str,
    instruction: &str,
    content: &str,
    buttons: &[(i32, &str)],
    default: i32,
) -> Option<i32> {
    let title = wide(title);
    let instruction = wide(instruction);
    let content = wide(content);
    let labels: Vec<Vec<u16>> = buttons.iter().map(|(_, label)| wide(label)).collect();
    let list: Vec<TASKDIALOG_BUTTON> = buttons
        .iter()
        .zip(&labels)
        .map(|((id, _), label)| TASKDIALOG_BUTTON {
            nButtonID: *id,
            pszButtonText: PCWSTR(label.as_ptr()),
        })
        .collect();
    let mut config = TASKDIALOGCONFIG {
        cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
        hwndParent: owner.raw(),
        hInstance: instance(),
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION | TDF_POSITION_RELATIVE_TO_WINDOW,
        pszWindowTitle: PCWSTR(title.as_ptr()),
        pszMainInstruction: PCWSTR(instruction.as_ptr()),
        pszContent: PCWSTR(content.as_ptr()),
        cButtons: list.len() as u32,
        pButtons: list.as_ptr(),
        nDefaultButton: default,
        ..Default::default()
    };
    config.Anonymous1.pszMainIcon = TD_WARNING_ICON;
    let mut chosen = 0i32;
    // SAFETY: the config and everything it points at are locals that live
    // until the dialog has returned.
    let shown = unsafe { TaskDialogIndirect(&config, Some(&mut chosen), None, None) };
    (shown.is_ok() && chosen != 2).then_some(chosen)
}

/// What a file dialog is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileDialogKind {
    /// An existing file.
    Open,
    /// A file to write.
    Save,
    /// A folder.
    Folder,
}

/// Shows the file dialog of the system. `filters` are names and patterns
/// such as `("FFU image", "*.ffu")`. `None` when the user gave up.
pub fn file_dialog(
    owner: Hwnd,
    kind: FileDialogKind,
    title: &str,
    filters: &[(String, String)],
    file_name: Option<&str>,
) -> Option<String> {
    // SAFETY: COM was started on this thread by `init`; the interfaces are
    // reference counted by the bindings; every string lives until the call
    // that takes it returns, and the dialog copies what it keeps.
    unsafe {
        let dialog: IFileDialog = match kind {
            FileDialogKind::Save => {
                CoCreateInstance::<_, IFileSaveDialog>(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)
                    .ok()?
                    .cast()
                    .ok()?
            }
            FileDialogKind::Open | FileDialogKind::Folder => {
                CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
                    .ok()?
                    .cast()
                    .ok()?
            }
        };
        let mut options = dialog.GetOptions().ok()? | FOS_FORCEFILESYSTEM;
        match kind {
            FileDialogKind::Folder => options |= FOS_PICKFOLDERS,
            FileDialogKind::Save => options |= FOS_OVERWRITEPROMPT,
            FileDialogKind::Open => {}
        }
        dialog.SetOptions(options).ok()?;
        let title = wide(title);
        let _ = dialog.SetTitle(PCWSTR(title.as_ptr()));
        let texts: Vec<(Vec<u16>, Vec<u16>)> = filters
            .iter()
            .map(|(name, spec)| (wide(name), wide(spec)))
            .collect();
        let specs: Vec<COMDLG_FILTERSPEC> = texts
            .iter()
            .map(|(name, spec)| COMDLG_FILTERSPEC {
                pszName: PCWSTR(name.as_ptr()),
                pszSpec: PCWSTR(spec.as_ptr()),
            })
            .collect();
        if !specs.is_empty() && kind != FileDialogKind::Folder {
            let _ = dialog.SetFileTypes(&specs);
            let _ = dialog.SetFileTypeIndex(1);
        }
        if let Some(name) = file_name {
            let name = wide(name);
            let _ = dialog.SetFileName(PCWSTR(name.as_ptr()));
        }
        dialog.Show(Some(owner.raw())).ok()?;
        let item = dialog.GetResult().ok()?;
        let path = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let text = path.to_string().ok();
        CoTaskMemFree(Some(path.0 as *const c_void));
        text
    }
}

// ----------------------------------------------------------------------
// Pictures
// ----------------------------------------------------------------------

/// A picture of a window, as rows of red, green, blue and alpha bytes.
#[derive(Debug, Clone)]
pub struct Picture {
    /// The width.
    pub width: u32,
    /// The height.
    pub height: u32,
    /// The pixels, row after row.
    pub rgba: Vec<u8>,
}

/// Draws the inside of a window into a picture, as the screen would show
/// it. The window must be shown, but it may lie far outside every screen
/// (see [`keep_in_background`]).
pub fn capture(window: Hwnd) -> Option<Picture> {
    capture_with(window, true)
}

/// Draws the inside of a window into a picture by asking the window and its
/// children to print themselves, without the compositor. Some themed parts
/// (the border of an edit control) are missing, but it works for windows
/// whose picture the compositor does not give.
pub fn capture_printed(window: Hwnd) -> Option<Picture> {
    capture_with(window, false)
}

fn capture_with(window: Hwnd, full: bool) -> Option<Picture> {
    // Everything is painted now, and the compositor has taken it, before
    // the picture is asked for: otherwise a window that was just shown
    // comes out empty.
    // SAFETY: a handle only.
    unsafe {
        let _ = RedrawWindow(
            Some(window.raw()),
            None,
            None,
            RDW_INVALIDATE | RDW_UPDATENOW | RDW_ALLCHILDREN,
        );
        let _ = windows::Win32::Graphics::Dwm::DwmFlush();
    }
    let inside = client_rect(window);
    if inside.w <= 0 || inside.h <= 0 {
        return None;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: inside.w,
            biHeight: -inside.h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: the DCs and the bitmap are made, used and deleted here; the
    // pixels are read within the size of the bitmap while it exists.
    unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let mut bits: *mut c_void = std::ptr::null_mut();
        let made = CreateDIBSection(Some(screen), &info, DIB_RGB_COLORS, &mut bits, None, 0);
        ReleaseDC(None, screen);
        let Ok(bitmap) = made else {
            let _ = DeleteDC(memory);
            return None;
        };
        let old = SelectObject(memory, HGDIOBJ(bitmap.0));
        // The inside only, with what the compositor draws (themes).
        let printed = PrintWindow(
            window.raw(),
            memory,
            PRINT_WINDOW_FLAGS(PW_CLIENTONLY.0 | if full { 2 } else { 0 }),
        )
        .as_bool();
        let mut rgba = Vec::new();
        if printed && !bits.is_null() {
            let count = (inside.w * inside.h * 4) as usize;
            let source = std::slice::from_raw_parts(bits as *const u8, count);
            rgba.reserve(count);
            for pixel in source.as_chunks::<4>().0 {
                rgba.extend_from_slice(&[pixel[2], pixel[1], pixel[0], 255]);
            }
        }
        SelectObject(memory, old);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(memory);
        (!rgba.is_empty()).then_some(Picture {
            width: inside.w as u32,
            height: inside.h as u32,
            rgba,
        })
    }
}

/// Keeps a top-level window out of the way of the user, for tests: it
/// never takes the focus when clicked or shown, and it has no button on the
/// task bar and no place in Alt+Tab.
pub fn keep_in_background(window: Hwnd) {
    // SAFETY: a handle and numbers only.
    unsafe {
        let ex = GetWindowLongPtrW(window.raw(), GWL_EXSTYLE);
        SetWindowLongPtrW(
            window.raw(),
            GWL_EXSTYLE,
            ex | (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) as isize,
        );
    }
}

/// The window that the user works with now, of any program.
pub fn foreground() -> Hwnd {
    // SAFETY: no arguments.
    Hwnd::new(unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() })
}

/// Sends a notification of a control to its parent as the control itself
/// does, such as `BN_CLICKED` (0) or `CBN_SELCHANGE` (1). Unlike `BM_CLICK`
/// this does not move the focus or activate the window, which tests must
/// not do.
pub fn report_command(control: Hwnd, code: u16) {
    let owner = parent(control);
    let id = control_id(control);
    send(
        owner,
        WM_COMMAND,
        usize::from(id) | (usize::from(code) << 16),
        control.0,
    );
}

/// Types characters into an edit control as the keyboard does, at its
/// caret, for tests.
pub fn type_text(edit: Hwnd, text: &str) {
    for unit in text.encode_utf16() {
        send(
            edit,
            windows::Win32::UI::WindowsAndMessaging::WM_CHAR,
            usize::from(unit),
            1,
        );
    }
}

/// Sends a command without a control, as `IsDialogMessage` does for Escape
/// (`2`).
pub fn send_command(window: Hwnd, id: u16) {
    send(window, WM_COMMAND, usize::from(id), 0);
}

/// The Enter key, for [`Message::key_down`].
pub const KEY_ENTER: u16 = 0x0D;

/// The Escape key, for [`Message::is_escape`] and [`Message::key_down`].
pub const KEY_ESCAPE: u16 = 0x1B;

impl Message {
    /// The message of a key that goes down in `window`, as the keyboard
    /// puts it in the queue, for tests. Enter and Escape move no focus;
    /// Tab and the arrows would, which tests must not do.
    pub fn key_down(window: Hwnd, key: u16) -> Message {
        Message(MSG {
            hwnd: window.raw(),
            message: WM_KEYDOWN,
            wParam: WPARAM(usize::from(key)),
            ..Default::default()
        })
    }
}

/// Asks a window to close, as a control inside it or its close box does,
/// for tests.
pub fn ask_to_close(window: Hwnd) {
    send(window, WM_CLOSE, 0, 0);
}

/// Asks a window what Windows asks before the user logs off or the
/// computer shuts down, for tests: whether that may happen now. Only
/// Windows itself ends anything after the answer.
pub fn may_end_session(window: Hwnd) -> bool {
    send(
        window,
        windows::Win32::UI::WindowsAndMessaging::WM_QUERYENDSESSION,
        0,
        0,
    ) != 0
}

extern "system" fn collect_window(window: HWND, list: LPARAM) -> windows::core::BOOL {
    // SAFETY: `list` is the vector that `thread_windows` passed, which lives
    // until EnumThreadWindows has returned.
    let list = unsafe { &mut *(list.0 as *mut Vec<Hwnd>) };
    list.push(Hwnd::new(window));
    true.into()
}

/// The top-level windows of this thread, such as those a test left.
pub fn thread_windows() -> Vec<Hwnd> {
    let mut list: Vec<Hwnd> = Vec::new();
    // SAFETY: the callback only pushes into the local vector, which outlives
    // the call.
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::EnumThreadWindows(
            windows::Win32::System::Threading::GetCurrentThreadId(),
            Some(collect_window),
            LPARAM(&mut list as *mut Vec<Hwnd> as isize),
        );
    }
    list
}

/// Whether the text of a static control fits its inside, wrapped as the
/// control wraps it, in the font the control really has.
pub fn text_fits(window: Hwnd) -> bool {
    let inside = client_rect(window);
    let font = send(window, WM_GETFONT, 0, 0);
    let mut buffer: Vec<u16> = text(window).encode_utf16().collect();
    if buffer.is_empty() {
        return true;
    }
    let mut area = RECT {
        left: 0,
        top: 0,
        right: inside.w,
        bottom: 0,
    };
    // SAFETY: the DC is made and deleted here; the font belongs to the
    // control and is only selected while measuring; buffer and rect are
    // local.
    unsafe {
        let dc = CreateCompatibleDC(None);
        let old = SelectObject(dc, HGDIOBJ(font as *mut c_void));
        DrawTextW(
            dc,
            &mut buffer,
            &mut area,
            DT_CALCRECT | DT_NOPREFIX | DT_WORDBREAK | DT_EDITCONTROL,
        );
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
    }
    area.bottom - area.top <= inside.h && area.right - area.left <= inside.w
}
