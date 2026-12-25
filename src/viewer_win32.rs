//! Native Windows window for the viewer: a plain Win32 window that blits the
//! software-rendered viewport into its client area.
//!
//! Controls:
//!   mouse wheel / PageUp / PageDown / Home / End   scroll
//!   left click on a link                           follow it
//!   Backspace / Alt+Left                           back
//!   Alt+Right                                      forward
//!   F5                                             reload
//!   printable keys / arrows / Enter / Tab / Delete / Escape   page input
//!   resize the window                              re-layout at the new size
//!   ~60 Hz timer                                   advance page timers/animations

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicPtr, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, InvalidateRect, SetDIBitsToDevice, UpdateWindow, BITMAPINFO,
    BITMAPINFOHEADER, DIB_RGB_COLORS, PAINTSTRUCT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, KillTimer,
    LoadCursorW, PostQuitMessage, RegisterClassExW, SetTimer, SetWindowTextW, ShowWindow,
    TranslateMessage, CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, IDC_ARROW, MSG,
    SIZE_MINIMIZED, SW_SHOW, WM_CHAR, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_MOUSEWHEEL, WM_NCCREATE, WM_PAINT, WM_SIZE, WM_SYSKEYDOWN, WM_TIMER, WNDCLASSEXW,
    WS_OVERLAPPEDWINDOW,
};

use crate::viewer::ViewerModel;

/// The model lives on the stack of [`run`] for the whole message loop; the
/// window procedure reaches it through this pointer (set on WM_NCCREATE).
static STATE: AtomicPtr<ViewerModel> = AtomicPtr::new(null_mut());

const TIMER_ID: usize = 1;
const FRAME_TIMER_MS: u32 = 16;

const VK_BACK: u32 = 0x08;
const VK_TAB: u32 = 0x09;
const VK_RETURN: u32 = 0x0D;
const VK_ESCAPE: u32 = 0x1B;
const VK_PRIOR: u32 = 0x21;
const VK_NEXT: u32 = 0x22;
const VK_END: u32 = 0x23;
const VK_HOME: u32 = 0x24;
const VK_LEFT: u32 = 0x25;
const VK_UP: u32 = 0x26;
const VK_RIGHT: u32 = 0x27;
const VK_DOWN: u32 = 0x28;
const VK_DELETE: u32 = 0x2E;
const VK_F5: u32 = 0x74;

fn to_wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn bitmap_info(width: u32, height: u32) -> BITMAPINFO {
    let mut bmi: BITMAPINFO = unsafe { zeroed() };
    bmi.bmiHeader = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: width as i32,
        // Negative height selects a top-down DIB, matching the canvas row order.
        biHeight: -(height as i32),
        biPlanes: 1,
        biBitCount: 32,
        biCompression: 0, // BI_RGB
        biSizeImage: 0,
        biXPelsPerMeter: 0,
        biYPelsPerMeter: 0,
        biClrUsed: 0,
        biClrImportant: 0,
    };
    bmi
}

/// Update the window title and request a repaint.
unsafe fn refresh(hwnd: HWND, model: &ViewerModel) {
    let title = to_wide(&format!("{} - Lean Engine", model.title));
    SetWindowTextW(hwnd, title.as_ptr());
    InvalidateRect(hwnd, null(), 0);
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = lparam as *const CREATESTRUCTW;
        if !cs.is_null() {
            STATE.store((*cs).lpCreateParams as *mut ViewerModel, Ordering::SeqCst);
        }
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    let ptr = STATE.load(Ordering::SeqCst);
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let model = &mut *ptr;

    match msg {
        WM_SIZE => {
            if wparam as u32 != SIZE_MINIMIZED {
                let width = (lparam & 0xffff) as u32;
                let height = ((lparam >> 16) & 0xffff) as u32;
                if width > 0 && height > 0 && model.resize(width, height) {
                    refresh(hwnd, model);
                }
            }
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !model.bgra.is_empty() && model.width > 0 && model.height > 0 {
                let bmi = bitmap_info(model.width, model.height);
                let _ = SetDIBitsToDevice(
                    hdc,
                    0,
                    0,
                    model.width,
                    model.height,
                    0,
                    0,
                    0,
                    model.height,
                    model.bgra.as_ptr() as *const c_void,
                    &bmi,
                    DIB_RGB_COLORS,
                );
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_TIMER => {
            if model.advance_time(u64::from(FRAME_TIMER_MS)) {
                refresh(hwnd, model);
            }
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam >> 16) & 0xffff) as u16 as i16;
            if delta != 0 && model.scroll_by(-(delta as f32 / 120.0) * 72.0) {
                refresh(hwnd, model);
            }
            0
        }
        WM_LBUTTONDOWN => {
            let x = (lparam & 0xffff) as u16 as i16 as f32;
            let y = ((lparam >> 16) & 0xffff) as u16 as i16 as f32;
            if model.click(x, y) {
                refresh(hwnd, model);
            }
            0
        }
        WM_KEYDOWN => {
            let page = model.height as f32 * 0.9;
            let changed = match wparam as u32 {
                VK_PRIOR => model.scroll_by(-page),
                VK_NEXT => model.scroll_by(page),
                VK_HOME => model.scroll_to(0.0),
                VK_END => model.scroll_to(f32::MAX),
                VK_F5 => model.reload(),
                VK_BACK => model.go_back(),
                VK_LEFT => model.key_down("ArrowLeft"),
                VK_RIGHT => model.key_down("ArrowRight"),
                VK_UP => model.key_down("ArrowUp"),
                VK_DOWN => model.key_down("ArrowDown"),
                VK_RETURN => model.key_down("Enter"),
                VK_TAB => model.key_down("Tab"),
                VK_DELETE => model.key_down("Delete"),
                VK_ESCAPE => model.key_down("Escape"),
                _ => false,
            };
            if changed {
                refresh(hwnd, model);
            }
            0
        }
        WM_SYSKEYDOWN => {
            // Alt+Left / Alt+Right are the browser back/forward shortcuts.
            let changed = match wparam as u32 {
                VK_LEFT => model.go_back(),
                VK_RIGHT => model.go_forward(),
                _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
            };
            if changed {
                refresh(hwnd, model);
            }
            0
        }
        WM_CHAR => {
            // Printable BMP characters go to the focused editable. Control
            // characters (Backspace/Tab/Enter/Escape) are handled on keydown,
            // and lone UTF-16 surrogate halves are ignored.
            if let Some(ch) = char::from_u32(wparam as u32) {
                if !ch.is_control() {
                    let mut buf = [0u8; 4];
                    let text: &str = ch.encode_utf8(&mut buf);
                    if model.input_text(text) {
                        refresh(hwnd, model);
                    }
                }
            }
            0
        }
        WM_ERASEBKGND => 1,
        WM_DESTROY => {
            KillTimer(hwnd, TIMER_ID);
            STATE.store(null_mut(), Ordering::SeqCst);
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn run(target: &str, width: u32, height: u32) -> Result<(), String> {
    let mut model = Box::new(ViewerModel::open(target, width, height));
    let class_name = to_wide("LeanEngineViewer");

    unsafe {
        let hinstance = GetModuleHandleW(null());
        if hinstance.is_null() {
            return Err(format!(
                "could not get the module handle: {}",
                std::io::Error::last_os_error()
            ));
        }

        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: null_mut(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: null_mut(),
        };
        if RegisterClassExW(&wc) == 0 {
            return Err(format!(
                "could not register the viewer window class: {}",
                std::io::Error::last_os_error()
            ));
        }

        let style = WS_OVERLAPPEDWINDOW;
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: model.width as i32,
            bottom: model.height as i32,
        };
        AdjustWindowRectEx(&mut rect, style, 0, 0);

        let title = to_wide(&format!("{} - Lean Engine", model.title));
        let model_ptr: *mut ViewerModel = &mut *model;
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            rect.right - rect.left,
            rect.bottom - rect.top,
            null_mut(),
            null_mut(),
            hinstance,
            model_ptr as *const c_void,
        );
        if hwnd.is_null() {
            STATE.store(null_mut(), Ordering::SeqCst);
            return Err(format!(
                "could not create the viewer window: {}",
                std::io::Error::last_os_error()
            ));
        }

        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);

        // Drive page timers/animations at ~60 Hz; WM_DESTROY kills the timer.
        let _ = SetTimer(hwnd, TIMER_ID, FRAME_TIMER_MS, None);

        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}
