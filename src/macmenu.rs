//! macOS menu bar: "Settings…" (⌘,) in the pmux app menu winit builds, plus an Edit menu.
//!
//! Edit items are the app's own ⌘ shortcuts, so what they do depends on focus (⌘C copies from an
//! editor or a terminal). Typed, the menu catches the key first and hands the event on to the window,
//! which sends it down the normal key path. Clicked, there is no key event: the item makes one.
use crate::app::{Ev, Tx};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, Sel};
use objc2::{define_class, msg_send, sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSApplication, NSEvent, NSEventModifierFlags, NSEventType, NSMenu, NSMenuItem};
use objc2_foundation::{NSPoint, NSString};
use std::sync::OnceLock;

static PROXY: OnceLock<Tx> = OnceLock::new();

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and Target doesn't implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PmuxMenuTarget"]
    struct Target;

    impl Target {
        #[unsafe(method(openSettings:))]
        fn open_settings(&self, _sender: *mut AnyObject) {
            if let Some(p) = PROXY.get() {
                let _ = p.send_event(Ev::OpenSettings);
            }
        }

        #[unsafe(method(shortcut:))]
        fn shortcut(&self, sender: &NSMenuItem) {
            press(self.mtm(), sender);
        }
    }
);

/// Edit menu: title, key, Shift, and the key's virtual key code (ANSI layout; kept as the item's
/// tag). `None` is a separator.
const EDIT: &[Option<(&str, &str, bool, u16)>] = &[
    Some(("Undo", "z", false, 6)),
    Some(("Redo", "z", true, 6)),
    None,
    Some(("Cut", "x", false, 7)),
    Some(("Copy", "c", false, 8)),
    Some(("Paste", "v", false, 9)),
    None,
    Some(("Find", "f", false, 3)),
    Some(("Find in Project", "f", true, 3)),
];

/// Run menu item `it`'s ⌘ shortcut through the window, as a key press.
fn press(mtm: MainThreadMarker, it: &NSMenuItem) {
    let app = NSApplication::sharedApplication(mtm);
    let Some(win) = app.keyWindow() else { return };
    // Typed: the key event is already there.
    if let Some(ev) = app.currentEvent() {
        if ev.r#type() == NSEventType::KeyDown {
            return win.sendEvent(&ev);
        }
    }
    // Clicked: press and release the key with the item's modifiers. The release carries the
    // modifiers actually held, so the app's modifier state is right again afterwards.
    let key = it.keyEquivalent();
    let mods = it.keyEquivalentModifierMask();
    let code = it.tag() as u16;
    let chars = if mods.contains(NSEventModifierFlags::Shift) {
        NSString::from_str(&key.to_string().to_uppercase())
    } else {
        key.clone()
    };
    let held = NSEvent::modifierFlags_class();
    for (ty, flags) in [(NSEventType::KeyDown, mods), (NSEventType::KeyUp, held)] {
        let ev = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                ty,
                NSPoint::new(0.0, 0.0),
                flags,
                0.0,
                win.windowNumber(),
                None,
                &chars,
                &key,
                false,
                code,
            );
        if let Some(ev) = ev {
            win.sendEvent(&ev);
        }
    }
}

fn item(
    mtm: MainThreadMarker,
    title: &str,
    action: Sel,
    key: &str,
    shift: bool,
    target: &Target,
) -> Retained<NSMenuItem> {
    let it = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            mtm.alloc(),
            &NSString::from_str(title),
            Some(action),
            &NSString::from_str(key),
        )
    };
    if shift {
        it.setKeyEquivalentModifierMask(NSEventModifierFlags::Command | NSEventModifierFlags::Shift);
    }
    unsafe { it.setTarget(Some(target)) };
    it
}

/// Add the items and menus to the menu bar. Call once the app has launched (winit's menu exists then).
pub fn install(proxy: Tx) {
    if PROXY.set(proxy).is_err() {
        return;
    }
    let Some(mtm) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(mtm);
    let Some(bar) = app.mainMenu() else { return };
    let Some(app_menu) = bar.itemAtIndex(0).and_then(|i| i.submenu()) else { return };
    let target: Retained<Target> = unsafe { msg_send![Target::alloc(mtm), init] };

    // After "About pmux" and its separator: About, —, Settings…, —, Services, …
    let at = app_menu.numberOfItems().min(2);
    app_menu.insertItem_atIndex(&NSMenuItem::separatorItem(mtm), at);
    app_menu.insertItem_atIndex(&item(mtm, "Settings…", sel!(openSettings:), ",", false, &target), at);

    let title = NSString::from_str("Edit");
    let edit = NSMenu::initWithTitle(mtm.alloc(), &title);
    for e in EDIT {
        match e {
            Some((t, key, shift, code)) => {
                let it = item(mtm, t, sel!(shortcut:), key, *shift, &target);
                it.setTag(*code as isize);
                edit.addItem(&it);
            }
            None => edit.addItem(&NSMenuItem::separatorItem(mtm)),
        }
    }
    let top = NSMenuItem::new(mtm);
    top.setTitle(&title);
    top.setSubmenu(Some(&edit));
    bar.addItem(&top);

    // Menu items hold their target weakly.
    std::mem::forget(target);
}
