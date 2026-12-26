use windows::Win32::UI::Input::KeyboardAndMouse::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hotkey {
    pub modifiers: u32,
    pub vk: u32,
}

impl Hotkey {
    /// Whether it is a single key, which other programs may want for themselves.
    pub fn is_alone(self) -> bool {
        self.modifiers == 0
    }

    fn is_f_key(self) -> bool {
        (VK_F1.0 as u32..=VK_F24.0 as u32).contains(&self.vk)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HotkeyError {
    #[error("The hotkey is empty.")]
    Empty,
    #[error("Hold Alt, Ctrl, Shift or Win with it.")]
    NoModifier,
    #[error("\"{0}\" is not a known key.")]
    UnknownKey(String),
    #[error("Only letters, digits, F keys and a few others can be used.")]
    Unusable,
    #[error("Shift with that key is needed for typing. Add Ctrl or Alt.")]
    Typing,
    #[error("Other programs need {0}. Pick something else.")]
    Common(String),
}

/// Keys with a name of their own, besides letters, digits and F keys.
const NAMED: [(&str, VIRTUAL_KEY); 8] = [
    ("Space", VK_SPACE),
    ("Tab", VK_TAB),
    ("Home", VK_HOME),
    ("End", VK_END),
    ("Insert", VK_INSERT),
    ("Delete", VK_DELETE),
    ("PageUp", VK_PRIOR),
    ("PageDown", VK_NEXT),
];

/// Combinations nearly every program uses. Claiming one would take it away from all of them.
const COMMON: [&str; 14] = [
    "F12",
    "Alt+F4",
    "Alt+Tab",
    "Alt+Space",
    "Alt+Shift+Tab",
    "Ctrl+Tab",
    "Ctrl+A",
    "Ctrl+C",
    "Ctrl+F",
    "Ctrl+S",
    "Ctrl+V",
    "Ctrl+X",
    "Ctrl+Y",
    "Ctrl+Z",
];

/// Parses text such as `Ctrl+Shift+F9`. The last part is the key; the rest are modifiers.
pub fn parse(text: &str) -> Result<Hotkey, HotkeyError> {
    if text.trim().is_empty() {
        return Err(HotkeyError::Empty);
    }
    let parts: Vec<&str> = text.split('+').map(str::trim).collect();
    let (key, modifier_names) = parts.split_last().ok_or(HotkeyError::Empty)?;
    let mut modifiers = 0;
    for name in modifier_names {
        modifiers |= match name.to_ascii_lowercase().as_str() {
            "alt" => MOD_ALT.0,
            "ctrl" | "control" => MOD_CONTROL.0,
            "shift" => MOD_SHIFT.0,
            "win" => MOD_WIN.0,
            _ => return Err(HotkeyError::UnknownKey((*name).into())),
        };
    }
    let vk = key_code(key).ok_or_else(|| HotkeyError::UnknownKey((*key).into()))?;
    let hotkey = Hotkey { modifiers, vk };
    // Letters and the like are needed for typing.
    if hotkey.is_alone() && !hotkey.is_f_key() {
        return Err(HotkeyError::NoModifier);
    }
    Ok(hotkey)
}

/// The text `parse` reads, or `None` for a key it has no name for.
pub fn describe(key: Hotkey) -> Option<String> {
    let vk = VIRTUAL_KEY(key.vk as u16);
    let name = match vk {
        _ if (VK_F1.0..=VK_F24.0).contains(&vk.0) => format!("F{}", vk.0 - VK_F1.0 + 1),
        _ if (VK_0.0..=VK_9.0).contains(&vk.0) || (VK_A.0..=VK_Z.0).contains(&vk.0) => {
            char::from(vk.0 as u8).to_string()
        }
        _ => NAMED.iter().find(|(_, other)| *other == vk)?.0.to_string(),
    };
    let modifiers = [(MOD_WIN, "Win+"), (MOD_CONTROL, "Ctrl+"), (MOD_ALT, "Alt+")];
    let modifiers = modifiers.into_iter().chain([(MOD_SHIFT, "Shift+")]);
    let held = modifiers.filter(|(modifier, _)| key.modifiers & modifier.0 != 0);
    Some(held.map(|(_, name)| name).collect::<String>() + &name)
}

/// Whether keys someone pressed make a sensible hotkey, and if so their text.
pub fn check(key: Hotkey) -> Result<String, HotkeyError> {
    let text = describe(key).ok_or(HotkeyError::Unusable)?;
    if key.is_alone() && !key.is_f_key() {
        return Err(HotkeyError::NoModifier);
    }
    if key.modifiers == MOD_SHIFT.0 && !key.is_f_key() {
        return Err(HotkeyError::Typing);
    }
    if COMMON.contains(&text.as_str()) { Err(HotkeyError::Common(text)) } else { Ok(text) }
}

fn key_code(name: &str) -> Option<u32> {
    let upper = name.to_ascii_uppercase();
    if let [byte] = upper.as_bytes()
        && byte.is_ascii_alphanumeric()
    {
        return Some(*byte as u32);
    }
    if let Some(number) = upper.strip_prefix('F').and_then(|n| n.parse::<u32>().ok())
        && (1..=24).contains(&number)
    {
        return Some(VK_F1.0 as u32 + number - 1);
    }
    let named = NAMED.iter().find(|(other, _)| other.eq_ignore_ascii_case(name));
    named.map(|(_, vk)| vk.0 as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_alt_g() {
        assert_eq!(parse("Alt+G"), Ok(Hotkey { modifiers: MOD_ALT.0, vk: 0x47 }));
    }

    #[test]
    fn parses_multiple_modifiers_any_case() {
        let expected = Hotkey { modifiers: MOD_CONTROL.0 | MOD_SHIFT.0, vk: VK_F9.0 as u32 };
        assert_eq!(parse("ctrl+SHIFT+F9"), Ok(expected));
        assert_eq!(parse(" Ctrl + Shift + f9 "), Ok(expected));
    }

    #[test]
    fn rejects_hotkey_without_modifier() {
        assert_eq!(parse("G"), Err(HotkeyError::NoModifier));
    }

    #[test]
    fn an_f_key_is_enough_on_its_own() {
        let alone = Hotkey { modifiers: 0, vk: VK_F8.0 as u32 };
        assert_eq!(parse("F8"), Ok(alone));
        assert_eq!(check(alone).as_deref(), Ok("F8"));
        assert!(alone.is_alone());
        // Windows keeps this one for debuggers.
        let debugger = check(Hotkey { modifiers: 0, vk: VK_F12.0 as u32 });
        assert_eq!(debugger, Err(HotkeyError::Common("F12".into())));
    }

    #[test]
    fn rejects_unknown_key() {
        for (text, key) in [
            ("Alt+Banana", "Banana"),
            ("Alt+F25", "F25"),
            ("Alt+G+H", "G"),
            ("Alt+", ""),
            ("Alt+é", "é"),
        ] {
            assert_eq!(parse(text), Err(HotkeyError::UnknownKey(key.into())), "{text}");
        }
    }

    #[test]
    fn rejects_modifier_only() {
        assert_eq!(parse("Ctrl+Alt"), Err(HotkeyError::UnknownKey("Alt".into())));
    }

    #[test]
    fn every_known_key_can_be_written_and_read_back() {
        let named = NAMED.iter().map(|(_, vk)| vk.0 as u32);
        let keys = (0x30..=0x39).chain(0x41..=0x5A).chain(VK_F1.0 as u32..=VK_F24.0 as u32);
        for vk in keys.chain(named) {
            for modifiers in [MOD_ALT.0, MOD_WIN.0 | MOD_CONTROL.0 | MOD_ALT.0 | MOD_SHIFT.0] {
                let key = Hotkey { modifiers, vk };
                assert_eq!(parse(&describe(key).unwrap()), Ok(key));
            }
        }
        let key = |modifiers, vk| describe(Hotkey { modifiers, vk });
        assert_eq!(key(MOD_SHIFT.0 | MOD_CONTROL.0, 0x78).as_deref(), Some("Ctrl+Shift+F9"));
        assert_eq!(key(MOD_ALT.0, VK_NEXT.0 as u32).as_deref(), Some("Alt+PageDown"));
        assert_eq!(key(MOD_ALT.0, VK_RETURN.0 as u32), None);
    }

    #[test]
    fn pressed_keys_that_would_get_in_the_way_are_refused() {
        let pressed = |modifiers: HOT_KEY_MODIFIERS, vk: VIRTUAL_KEY| {
            check(Hotkey { modifiers: modifiers.0, vk: vk.0 as u32 })
        };
        assert_eq!(pressed(MOD_ALT, VK_G).as_deref(), Ok("Alt+G"));
        assert_eq!(pressed(MOD_SHIFT, VK_F9).as_deref(), Ok("Shift+F9"));
        assert_eq!(pressed(MOD_CONTROL | MOD_SHIFT, VK_C).as_deref(), Ok("Ctrl+Shift+C"));
        assert_eq!(pressed(HOT_KEY_MODIFIERS(0), VK_G), Err(HotkeyError::NoModifier));
        assert_eq!(pressed(MOD_ALT, VK_RETURN), Err(HotkeyError::Unusable));
        assert_eq!(pressed(MOD_SHIFT, VK_A), Err(HotkeyError::Typing));
        assert_eq!(pressed(MOD_SHIFT, VK_SPACE), Err(HotkeyError::Typing));
        for (modifiers, vk) in [(MOD_ALT, VK_F4), (MOD_ALT, VK_TAB), (MOD_CONTROL, VK_C)] {
            assert!(matches!(pressed(modifiers, vk), Err(HotkeyError::Common(_))), "{vk:?}");
        }
    }

    #[test]
    fn rejects_empty() {
        assert_eq!(parse("  "), Err(HotkeyError::Empty));
    }
}
