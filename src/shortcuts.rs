//! Local toggles handled before ordinary Enter or native text input.
use crate::app::{Action, Panel};
use windows_sys::Win32::UI::{
    Input::KeyboardAndMouse::{VK_DIVIDE, VK_F11, VK_OEM_2, VK_RETURN},
    WindowsAndMessaging::{WM_KEYDOWN, WM_SYSKEYDOWN},
};

const ALT_CONTEXT: isize = 1 << 29;
pub const WAS_DOWN: isize = 1 << 30;

// None leaves a key to its usual handler. Some(Action::None) consumes a
// repeat or blocked combination without toggling or typing a character.
pub fn toggle(
    message: u32,
    key: u16,
    flags: isize,
    ctrl: bool,
    shift: bool,
    panel: Panel,
) -> Option<Action> {
    let action = match (message, key, ctrl, shift) {
        (WM_SYSKEYDOWN, VK_RETURN, false, false) if flags & ALT_CONTEXT != 0 => Action::Full,
        (WM_KEYDOWN, VK_F11, false, false) => Action::Full,
        (WM_KEYDOWN, VK_OEM_2 | VK_DIVIDE, true, false) => Action::Help,
        _ => return None,
    };
    if flags & WAS_DOWN != 0
        || panel == Panel::Clear
        || (panel == Panel::Help && action != Action::Help)
    {
        return Some(Action::None);
    }
    Some(action)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_F1, VK_F4};

    #[test]
    fn alt_enter_and_f11_share_fullscreen_and_ignore_repeats() {
        for panel in [
            Panel::None,
            Panel::Search,
            Panel::Page,
            Panel::Password,
            Panel::Help,
            Panel::Clear,
        ] {
            let expected = if matches!(panel, Panel::Clear | Panel::Help) {
                Action::None
            } else {
                Action::Full
            };
            for (msg, key, flags) in [
                (WM_KEYDOWN, VK_F11, 0),
                (WM_SYSKEYDOWN, VK_RETURN, ALT_CONTEXT),
                (WM_SYSKEYDOWN, VK_RETURN, ALT_CONTEXT | (1 << 24)), // Numpad Enter
            ] {
                assert_eq!(toggle(msg, key, flags, false, false, panel), Some(expected));
                assert_eq!(
                    toggle(msg, key, flags | WAS_DOWN, false, false, panel),
                    Some(Action::None)
                );
            }
        }
    }

    #[test]
    fn plain_enter_f1_and_other_system_keys_pass_through() {
        for (msg, key, flags, ctrl, shift) in [
            (WM_KEYDOWN, VK_RETURN, 0, false, false),
            (WM_KEYDOWN, VK_RETURN, 0, false, true),
            (WM_SYSKEYDOWN, VK_RETURN, 0, false, false),
            (WM_SYSKEYDOWN, VK_RETURN, ALT_CONTEXT, true, false),
            (WM_SYSKEYDOWN, VK_RETURN, ALT_CONTEXT, false, true),
            (WM_SYSKEYDOWN, VK_F4, ALT_CONTEXT, false, false),
            (WM_KEYDOWN, VK_F1, 0, false, false),
            (WM_KEYDOWN, VK_OEM_2, 0, false, false),
            (WM_KEYDOWN, VK_OEM_2, 0, true, true),
        ] {
            assert_eq!(toggle(msg, key, flags, ctrl, shift, Panel::Search), None);
        }
    }

    #[test]
    fn ctrl_slash_toggles_help_on_both_keyboards() {
        for slash in [VK_OEM_2, VK_DIVIDE] {
            let press = |panel, flags| toggle(WM_KEYDOWN, slash, flags, true, false, panel);
            assert_eq!(press(Panel::None, 0), Some(Action::Help));
            assert_eq!(press(Panel::Help, 0), Some(Action::Help));
            assert_eq!(press(Panel::Help, WAS_DOWN), Some(Action::None));
            assert_eq!(press(Panel::Clear, 0), Some(Action::None));
        }
    }
}
