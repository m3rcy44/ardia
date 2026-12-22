use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::NSString;

use ardia_ui::window::lost_screen::{Sighting, WindowSight};

use crate::coordinator::AppCoordinator;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGMainDisplayID() -> u32;
    fn CGDisplayIsAsleep(display: u32) -> u32;
    fn CGSessionCopyCurrentDictionary() -> *mut AnyObject;
}

fn screen_locked() -> bool {
    unsafe {
        let Some(session) = Retained::from_raw(CGSessionCopyCurrentDictionary()) else {
            return true;
        };
        let key = NSString::from_str("CGSSessionScreenIsLocked");
        let locked: *mut AnyObject = msg_send![&*session, objectForKey: &*key];
        !locked.is_null() && msg_send![locked, boolValue]
    }
}

pub(crate) fn of(app: &AppCoordinator, window: &gpui::Window) -> Sighting {
    crate::full_screen_menu_bar::watch(app);
    Sighting {
        sight: sight(app, window),
        space_switches: crate::full_screen_menu_bar::space_switches(),
    }
}

fn sight(app: &AppCoordinator, window: &gpui::Window) -> WindowSight {
    if app.is_shutting_down() || app.quit_attempt.lock().is_some() {
        return WindowSight::Unsure;
    }
    let Some(ns_window) = crate::host_window::backend::ns_window_ptr(window) else {
        return WindowSight::Unsure;
    };
    unsafe {
        let visible: bool = msg_send![ns_window, isVisible];
        let miniaturized: bool = msg_send![ns_window, isMiniaturized];
        let application: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let hidden: bool = msg_send![application, isHidden];
        if !visible || miniaturized || hidden {
            return WindowSight::Unsure;
        }
        let on_active_space: bool = msg_send![ns_window, isOnActiveSpace];
        if on_active_space {
            return WindowSight::Shown;
        }
        if CGDisplayIsAsleep(CGMainDisplayID()) != 0 || screen_locked() {
            return WindowSight::Unsure;
        }
    }
    WindowSight::Hidden
}
