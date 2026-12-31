//! The global keys: the shortcut, Escape while the panel is up, and the key held to talk.
use x11rb::connection::Connection;
use x11rb::protocol::xinput::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{ConnectionExt as _, GrabMode, ModMask};

use crate::x;

pub const ESCAPE: u32 = 0xff1b;

/// "ctrl+shift+space" as modifiers and a keysym.
pub fn parse(shortcut: &str) -> Option<(u16, u32)> {
    let mut mods = 0u16;
    let mut sym = None;
    for part in shortcut.split('+') {
        match part {
            "ctrl" => mods |= u16::from(ModMask::CONTROL),
            "shift" => mods |= u16::from(ModMask::SHIFT),
            "alt" => mods |= u16::from(ModMask::M1),
            "super" => mods |= u16::from(ModMask::M4),
            "space" => sym = Some(0x20),
            key if key.len() == 1 => sym = key.chars().next().map(|c| c as u32),
            key => sym = key.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()).filter(|n| (1..=24).contains(n)).map(|n| 0xffbd + n),
        }
    }
    sym.map(|s| (mods, s))
}

/// The other way round, for a key that was just pressed; None for keys that cannot be a shortcut.
pub fn describe(mods: u16, sym: u32) -> Option<String> {
    let key = match sym {
        0x20 => "space".to_string(),
        0xffbe..=0xffd5 => format!("f{}", sym - 0xffbd),
        0x30..=0x39 | 0x61..=0x7a => (sym as u8 as char).to_string(),
        _ => return None,
    };
    let mut out = String::new();
    for (bit, name) in [(ModMask::CONTROL, "ctrl"), (ModMask::M1, "alt"), (ModMask::SHIFT, "shift"), (ModMask::M4, "super")] {
        if mods & u16::from(bit) != 0 {
            out += name;
            out.push('+');
        }
    }
    // a letter on its own, or with Shift only, would take that letter away from every program
    (mods & !u16::from(ModMask::SHIFT) != 0 || sym >= 0xffbe).then(|| out + &key)
}

/// Num Lock and Caps Lock must not stop a shortcut from working.
const LOCKS: [u16; 4] = [0, 2, 16, 18];

/// Takes a key combination for the app; false when another program has it.
pub fn grab(mods: u16, sym: u32) -> bool {
    let d = x::get();
    let Some(code) = d.keymap().code(sym) else { return false };
    LOCKS.iter().fold(true, |all, lock| {
        let ok = d.conn.grab_key(false, d.root, ModMask::from(mods | lock), code, GrabMode::ASYNC, GrabMode::ASYNC)
            .ok().is_some_and(|c| c.check().is_ok());
        all && ok
    })
}

pub fn ungrab(mods: u16, sym: u32) {
    let d = x::get();
    let Some(code) = d.keymap().code(sym) else { return };
    for lock in LOCKS {
        let _ = d.conn.ungrab_key(code, d.root, ModMask::from(mods | lock));
    }
    d.flush();
}

/// Asks for every key and button press, whichever window has the focus (XInput 2 raw events).
pub fn watch() -> Result<(), String> {
    let d = x::get();
    let err = |e: &dyn std::fmt::Display| format!("XInput 2 is needed: {e}");
    d.conn.xinput_xi_query_version(2, 2).map_err(|e| err(&e))?.reply().map_err(|e| err(&e))?;
    let mask = xinput::EventMask {
        deviceid: 1, // all master devices
        mask: vec![xinput::XIEventMask::RAW_KEY_PRESS | xinput::XIEventMask::RAW_KEY_RELEASE | xinput::XIEventMask::RAW_BUTTON_PRESS],
    };
    d.conn.xinput_xi_select_events(d.root, &[mask]).map_err(|e| err(&e))?.check().map_err(|e| err(&e))?;
    d.conn.flush().map_err(|e| err(&e))
}

/// What the talk key did, as the app understands it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Talk {
    Release,
    Press,
    /// Used as an ordinary modifier: nothing was meant.
    Used,
    /// Pressed with Shift down.
    PressShifted,
    /// Keep the panel open (hands-free).
    Keep,
}

#[derive(Default)]
pub struct TalkKey {
    /// X keycode (evdev): 105 Right Ctrl, 108 Right Alt, 0 switched off.
    pub code: u8,
    held: bool,
    shift: [bool; 2],
}

impl TalkKey {
    pub fn key(&mut self, code: u8, down: bool) -> Option<Talk> {
        const SHIFT: [u8; 2] = [50, 62];
        if let Some(i) = SHIFT.iter().position(|&s| s == code) {
            self.shift[i] = down;
        }
        if self.code != 0 && code == self.code {
            if down && !self.held {
                self.held = true;
                return Some(if self.shift[0] || self.shift[1] { Talk::PressShifted } else { Talk::Press });
            }
            if !down && std::mem::take(&mut self.held) {
                return Some(Talk::Release);
            }
            return None;
        }
        if self.code == 0 || !self.held || !down {
            return None;
        }
        match code {
            50 | 62 | 107 => Some(Talk::Keep), // Shift, Print Screen
            133 | 134 => None,                 // Super by itself is not a Ctrl shortcut
            _ => Some(Talk::Used),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_go_there_and_back() {
        for name in ["ctrl+shift+space", "f9", "alt+super+d", "ctrl+alt+shift+f12"] {
            let (mods, sym) = parse(name).unwrap();
            assert_eq!(describe(mods, sym).as_deref(), Some(name));
        }
        assert_eq!(describe(0, 'a' as u32), None);
        assert_eq!(describe(ModMask::SHIFT.into(), 'a' as u32), None, "Shift + A would take capital A away");
        assert_eq!(describe(ModMask::SHIFT.into(), 0xffc5).as_deref(), Some("shift+f8"));
        assert_eq!(parse("ctrl+nonsense"), None);
    }

    #[test]
    fn talk_key_hold_cancel_and_hands_free() {
        let mut t = TalkKey { code: 105, ..Default::default() };
        assert_eq!(t.key(105, true), Some(Talk::Press));
        assert_eq!(t.key(105, true), None);
        assert_eq!(t.key(105, false), Some(Talk::Release));
        t.key(105, true);
        assert_eq!(t.key(54, true), Some(Talk::Used)); // Right Ctrl + C
        assert_eq!(t.key(50, true), Some(Talk::Keep));
        t.key(105, false);
        assert_eq!(t.key(105, true), Some(Talk::PressShifted));
        t.code = 0;
        assert_eq!(t.key(105, true), None);
    }
}
