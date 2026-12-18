//! Push-to-Talk key mapping and Linux `evdev` / Windows `WH_KEYBOARD_LL` hold state machines.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;
use thiserror::Error;

/// Linux `input-event-codes.h` numeric codes for supported evdev PTT keys.
pub const EVDEV_KEY_RIGHTSHIFT: u16 = 54;
pub const EVDEV_KEY_F8: u16 = 66;
pub const EVDEV_KEY_RIGHTCTRL: u16 = 97;
pub const EVDEV_KEY_RIGHTALT: u16 = 100;
pub const EVDEV_KEY_PAUSE: u16 = 119;
pub const EVDEV_KEY_F13: u16 = 183;

/// Win32 Virtual-Key (`VK_*`) codes for Windows `WH_KEYBOARD_LL` single-key PTT.
pub const WIN_VK_PAUSE: u32 = 0x13;
pub const WIN_VK_F8: u32 = 0x77;
pub const WIN_VK_F13: u32 = 0x7C;
pub const WIN_VK_RSHIFT: u32 = 0xA1;
pub const WIN_VK_RCONTROL: u32 = 0xA3;
pub const WIN_VK_RMENU: u32 = 0xA5;

/// Evdev `EV_KEY` event values from the Linux kernel input subsystem.
pub const EVDEV_VALUE_RELEASE: i32 = 0;
pub const EVDEV_VALUE_PRESS: i32 = 1;
pub const EVDEV_VALUE_REPEAT: i32 = 2;

/// Error returned when parsing an unsupported PTT key identifier.
#[derive(Debug, Error, PartialEq, Eq)]
#[error("unsupported PTT key: {0}")]
pub struct ParsePttKeyError(pub String);

/// Supported Push-to-Talk trigger keys across Linux (`evdev` / portal), Windows, and macOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PttKey {
    #[serde(rename = "RightAlt")]
    RightAlt,
    #[serde(rename = "RightCtrl")]
    RightCtrl,
    #[serde(rename = "RightShift")]
    RightShift,
    #[serde(rename = "Pause")]
    Pause,
    #[serde(rename = "F13")]
    F13,
    #[serde(rename = "Ctrl+Shift+Space")]
    CtrlShiftSpace,
    #[serde(rename = "F8")]
    F8,
}

impl PttKey {
    /// Canonical string representation matching `web/src/lib/types.ts` (`PttKey`).
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::RightAlt => "RightAlt",
            Self::RightCtrl => "RightCtrl",
            Self::RightShift => "RightShift",
            Self::Pause => "Pause",
            Self::F13 => "F13",
            Self::CtrlShiftSpace => "Ctrl+Shift+Space",
            Self::F8 => "F8",
        }
    }

    /// Linux `evdev` `KEY_*` scancode for single-key push-to-talk keys.
    ///
    /// Returns `None` for multi-key chords like `Ctrl+Shift+Space`.
    pub const fn evdev_key_code(&self) -> Option<u16> {
        match self {
            Self::RightAlt => Some(EVDEV_KEY_RIGHTALT),
            Self::RightCtrl => Some(EVDEV_KEY_RIGHTCTRL),
            Self::RightShift => Some(EVDEV_KEY_RIGHTSHIFT),
            Self::Pause => Some(EVDEV_KEY_PAUSE),
            Self::F13 => Some(EVDEV_KEY_F13),
            Self::F8 => Some(EVDEV_KEY_F8),
            Self::CtrlShiftSpace => None,
        }
    }

    /// Win32 Virtual-Key (`VK_*`) code for Windows `WH_KEYBOARD_LL` single-key push-to-talk.
    ///
    /// Returns `None` for multi-key chords like `Ctrl+Shift+Space`, which use
    /// `tauri-plugin-global-shortcut` instead.
    pub const fn windows_vk_code(&self) -> Option<u32> {
        match self {
            Self::RightAlt => Some(WIN_VK_RMENU),
            Self::RightCtrl => Some(WIN_VK_RCONTROL),
            Self::RightShift => Some(WIN_VK_RSHIFT),
            Self::Pause => Some(WIN_VK_PAUSE),
            Self::F13 => Some(WIN_VK_F13),
            Self::F8 => Some(WIN_VK_F8),
            Self::CtrlShiftSpace => None,
        }
    }

    /// XDG Shortcuts specification preferred trigger string for `org.freedesktop.portal.GlobalShortcuts`.
    pub const fn portal_preferred_trigger(&self) -> &'static str {
        match self {
            Self::CtrlShiftSpace => "CTRL+SHIFT+space",
            Self::F13 => "F13",
            Self::F8 => "F8",
            Self::Pause => "Pause",
            Self::RightAlt => "Alt_R",
            Self::RightCtrl => "Control_R",
            Self::RightShift => "Shift_R",
        }
    }

    /// Shortcut string accepted by `tauri-plugin-global-shortcut` on Windows 10.
    ///
    /// Bare modifier keys (`RightAlt`, `RightCtrl`, `RightShift`) cannot be registered with Win32
    /// `RegisterHotKey`, so this returns `None` for them.
    pub const fn windows_shortcut(&self) -> Option<&'static str> {
        match self {
            Self::CtrlShiftSpace => Some("Ctrl+Shift+Space"),
            Self::F8 => Some("F8"),
            Self::F13 => Some("F13"),
            Self::Pause => Some("Pause"),
            Self::RightAlt | Self::RightCtrl | Self::RightShift => None,
        }
    }

    /// Effective Windows global shortcut, falling back to `Ctrl+Shift+Space` if a Linux-only
    /// bare modifier key was saved.
    pub const fn effective_windows_shortcut(&self) -> &'static str {
        match self.windows_shortcut() {
            Some(shortcut) => shortcut,
            None => "Ctrl+Shift+Space",
        }
    }

    /// Shortcut string accepted by `tauri-plugin-global-shortcut` on macOS.
    ///
    /// Bare modifier keys (`RightAlt`, `RightCtrl`, `RightShift`) and `Pause` cannot be
    /// registered via macOS global hotkeys, so this returns `None` for them.
    pub const fn macos_shortcut(&self) -> Option<&'static str> {
        match self {
            Self::CtrlShiftSpace => Some("CommandOrControl+Shift+Space"),
            Self::F8 => Some("F8"),
            Self::F13 => Some("F13"),
            Self::Pause | Self::RightAlt | Self::RightCtrl | Self::RightShift => None,
        }
    }

    /// Effective macOS global shortcut, falling back to `CommandOrControl+Shift+Space` if a
    /// Linux-only bare modifier key (or `Pause`) was saved.
    pub const fn effective_macos_shortcut(&self) -> &'static str {
        match self.macos_shortcut() {
            Some(shortcut) => shortcut,
            None => "CommandOrControl+Shift+Space",
        }
    }
}

impl fmt::Display for PttKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for PttKey {
    type Err = ParsePttKeyError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim() {
            "RightAlt" => Ok(Self::RightAlt),
            "RightCtrl" => Ok(Self::RightCtrl),
            "RightShift" => Ok(Self::RightShift),
            "Pause" => Ok(Self::Pause),
            "F13" => Ok(Self::F13),
            "Ctrl+Shift+Space" => Ok(Self::CtrlShiftSpace),
            "F8" => Ok(Self::F8),
            other => Err(ParsePttKeyError(other.to_string())),
        }
    }
}

/// Push-to-Talk state transition emitted by a hotkey backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PttTransition {
    Start,
    Stop,
}

/// Pure state machine filtering Linux `evdev` `EV_KEY` events into PTT transitions.
///
/// - Fires `PttTransition::Start` on `value == 1` (key press) for the target key.
/// - Ignores `value == 2` (kernel key autorepeat) completely.
/// - Fires `PttTransition::Stop` on `value == 0` (key release) when currently pressed.
/// - Deduplicates redundant presses/releases (e.g., across multiple attached keyboards).
#[derive(Debug, Clone)]
pub struct EvdevStateMachine {
    target_code: u16,
    pressed: bool,
}

impl EvdevStateMachine {
    pub const fn new(target_code: u16) -> Self {
        Self {
            target_code,
            pressed: false,
        }
    }

    pub const fn target_code(&self) -> u16 {
        self.target_code
    }

    pub const fn is_pressed(&self) -> bool {
        self.pressed
    }

    /// Feed a raw Linux `EV_KEY` `(code, value)` event into the state machine.
    pub fn process_key_event(&mut self, code: u16, value: i32) -> Option<PttTransition> {
        if code != self.target_code {
            return None;
        }

        match value {
            EVDEV_VALUE_PRESS => {
                if !self.pressed {
                    self.pressed = true;
                    Some(PttTransition::Start)
                } else {
                    None
                }
            }
            EVDEV_VALUE_RELEASE => {
                if self.pressed {
                    self.pressed = false;
                    Some(PttTransition::Stop)
                } else {
                    None
                }
            }
            // Kernel key repeat (`value == 2`) and any unknown values are ignored.
            EVDEV_VALUE_REPEAT | _ => None,
        }
    }

    /// Force-release if currently pressed (e.g., backend reload or keyboard disconnect).
    pub fn reset(&mut self) -> Option<PttTransition> {
        if self.pressed {
            self.pressed = false;
            Some(PttTransition::Stop)
        } else {
            None
        }
    }
}

/// Pure state machine filtering Win32 `WH_KEYBOARD_LL` key-down/key-up events into PTT transitions.
///
/// - Fires `PttTransition::Start` on the first `is_down == true` for the target Virtual-Key.
/// - Ignores repeated `is_down == true` while already held (Windows OS key autorepeat).
/// - Fires `PttTransition::Stop` on `is_down == false` when currently pressed.
/// - Ignores unrelated Virtual-Key codes and stray releases.
#[derive(Debug, Clone)]
pub struct WinHookStateMachine {
    target_vk: u32,
    pressed: bool,
}

impl WinHookStateMachine {
    pub const fn new(target_vk: u32) -> Self {
        Self {
            target_vk,
            pressed: false,
        }
    }

    pub const fn target_vk(&self) -> u32 {
        self.target_vk
    }

    pub const fn is_pressed(&self) -> bool {
        self.pressed
    }

    /// Feed a Win32 `WH_KEYBOARD_LL` `(vk_code, is_down)` event into the state machine.
    pub fn process_key_event(&mut self, vk_code: u32, is_down: bool) -> Option<PttTransition> {
        if vk_code != self.target_vk {
            return None;
        }

        if is_down {
            if !self.pressed {
                self.pressed = true;
                Some(PttTransition::Start)
            } else {
                None
            }
        } else if self.pressed {
            self.pressed = false;
            Some(PttTransition::Stop)
        } else {
            None
        }
    }

    /// Force-release if currently pressed (e.g., backend reload or hook teardown).
    pub fn reset(&mut self) -> Option<PttTransition> {
        if self.pressed {
            self.pressed = false;
            Some(PttTransition::Stop)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_all_supported_evdev_key_codes() {
        assert_eq!(PttKey::RightAlt.evdev_key_code(), Some(100));
        assert_eq!(PttKey::RightCtrl.evdev_key_code(), Some(97));
        assert_eq!(PttKey::RightShift.evdev_key_code(), Some(54));
        assert_eq!(PttKey::Pause.evdev_key_code(), Some(119));
        assert_eq!(PttKey::F13.evdev_key_code(), Some(183));
        assert_eq!(PttKey::F8.evdev_key_code(), Some(66));
        assert_eq!(PttKey::CtrlShiftSpace.evdev_key_code(), None);
    }

    #[test]
    fn maps_all_supported_windows_vk_codes() {
        assert_eq!(PttKey::RightAlt.windows_vk_code(), Some(WIN_VK_RMENU));
        assert_eq!(PttKey::RightCtrl.windows_vk_code(), Some(WIN_VK_RCONTROL));
        assert_eq!(PttKey::RightShift.windows_vk_code(), Some(WIN_VK_RSHIFT));
        assert_eq!(PttKey::Pause.windows_vk_code(), Some(WIN_VK_PAUSE));
        assert_eq!(PttKey::F13.windows_vk_code(), Some(WIN_VK_F13));
        assert_eq!(PttKey::F8.windows_vk_code(), Some(WIN_VK_F8));
        assert_eq!(PttKey::CtrlShiftSpace.windows_vk_code(), None);
    }

    #[test]
    fn maps_portal_windows_and_macos_shortcuts() {
        assert_eq!(
            PttKey::CtrlShiftSpace.portal_preferred_trigger(),
            "CTRL+SHIFT+space"
        );
        assert_eq!(
            PttKey::CtrlShiftSpace.windows_shortcut(),
            Some("Ctrl+Shift+Space")
        );
        assert_eq!(PttKey::F8.windows_shortcut(), Some("F8"));
        assert_eq!(PttKey::RightAlt.windows_shortcut(), None);
        assert_eq!(
            PttKey::RightAlt.effective_windows_shortcut(),
            "Ctrl+Shift+Space"
        );

        assert_eq!(
            PttKey::CtrlShiftSpace.macos_shortcut(),
            Some("CommandOrControl+Shift+Space")
        );
        assert_eq!(PttKey::F8.macos_shortcut(), Some("F8"));
        assert_eq!(PttKey::F13.macos_shortcut(), Some("F13"));
        assert_eq!(PttKey::RightAlt.macos_shortcut(), None);
        assert_eq!(PttKey::Pause.macos_shortcut(), None);
        assert_eq!(
            PttKey::RightAlt.effective_macos_shortcut(),
            "CommandOrControl+Shift+Space"
        );
    }

    #[test]
    fn evdev_state_machine_ignores_repeats_and_unrelated_keys() {
        let mut sm = EvdevStateMachine::new(EVDEV_KEY_RIGHTALT);

        // Release before press is ignored.
        assert_eq!(sm.process_key_event(EVDEV_KEY_RIGHTALT, 0), None);
        // Unrelated key press is ignored.
        assert_eq!(sm.process_key_event(EVDEV_KEY_RIGHTCTRL, 1), None);
        // Target key press starts PTT.
        assert_eq!(
            sm.process_key_event(EVDEV_KEY_RIGHTALT, 1),
            Some(PttTransition::Start)
        );
        assert!(sm.is_pressed());
        // Kernel autorepeat events (`value == 2`) MUST be ignored.
        assert_eq!(sm.process_key_event(EVDEV_KEY_RIGHTALT, 2), None);
        assert_eq!(sm.process_key_event(EVDEV_KEY_RIGHTALT, 2), None);
        // Duplicate press while already held is ignored.
        assert_eq!(sm.process_key_event(EVDEV_KEY_RIGHTALT, 1), None);
        // Target key release stops PTT.
        assert_eq!(
            sm.process_key_event(EVDEV_KEY_RIGHTALT, 0),
            Some(PttTransition::Stop)
        );
        assert!(!sm.is_pressed());
        // Duplicate release is ignored.
        assert_eq!(sm.process_key_event(EVDEV_KEY_RIGHTALT, 0), None);
    }

    #[test]
    fn evdev_state_machine_reset_releases_active_hold() {
        let mut sm = EvdevStateMachine::new(EVDEV_KEY_F13);
        assert_eq!(sm.reset(), None);

        assert_eq!(
            sm.process_key_event(EVDEV_KEY_F13, 1),
            Some(PttTransition::Start)
        );
        assert_eq!(sm.reset(), Some(PttTransition::Stop));
        assert!(!sm.is_pressed());
        assert_eq!(sm.reset(), None);
    }

    #[test]
    fn win_hook_state_machine_suppresses_autorepeat_and_unrelated_keys() {
        let mut sm = WinHookStateMachine::new(WIN_VK_RMENU);
        assert_eq!(sm.target_vk(), WIN_VK_RMENU);
        assert!(!sm.is_pressed());

        // Stray release before press is ignored.
        assert_eq!(sm.process_key_event(WIN_VK_RMENU, false), None);
        // Unrelated keys (including AltGr synthetic LControl 0xA2) are ignored.
        assert_eq!(sm.process_key_event(0xA2, true), None);
        assert_eq!(sm.process_key_event(WIN_VK_RCONTROL, true), None);
        assert!(!sm.is_pressed());

        // Initial press emits Start.
        assert_eq!(
            sm.process_key_event(WIN_VK_RMENU, true),
            Some(PttTransition::Start)
        );
        assert!(sm.is_pressed());

        // Windows OS autorepeat delivers repeated key-down events; all must be ignored.
        assert_eq!(sm.process_key_event(WIN_VK_RMENU, true), None);
        assert_eq!(sm.process_key_event(WIN_VK_RMENU, true), None);
        // Unrelated release while held does not stop PTT.
        assert_eq!(sm.process_key_event(0xA2, false), None);
        assert!(sm.is_pressed());

        // Target key release emits Stop.
        assert_eq!(
            sm.process_key_event(WIN_VK_RMENU, false),
            Some(PttTransition::Stop)
        );
        assert!(!sm.is_pressed());

        // Duplicate release is ignored.
        assert_eq!(sm.process_key_event(WIN_VK_RMENU, false), None);
    }

    #[test]
    fn win_hook_state_machine_reset_releases_active_hold() {
        let mut sm = WinHookStateMachine::new(WIN_VK_RSHIFT);
        assert_eq!(sm.reset(), None);

        assert_eq!(
            sm.process_key_event(WIN_VK_RSHIFT, true),
            Some(PttTransition::Start)
        );
        assert_eq!(sm.reset(), Some(PttTransition::Stop));
        assert!(!sm.is_pressed());
        assert_eq!(sm.reset(), None);
    }

    #[test]
    fn ptt_key_roundtrips_with_frontend_strings() {
        for raw in ["RightAlt", "RightCtrl", "RightShift", "Pause", "F13", "Ctrl+Shift+Space", "F8"] {
            let parsed = PttKey::from_str(raw).expect("valid key");
            assert_eq!(parsed.as_str(), raw);
            let json = serde_json::to_string(&parsed).unwrap();
            assert_eq!(json, format!("\"{raw}\""));
            let back: PttKey = serde_json::from_str(&json).unwrap();
            assert_eq!(back, parsed);
        }
        assert!(PttKey::from_str("Space").is_err());
    }
}
