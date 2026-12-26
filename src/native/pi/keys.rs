use super::*;

fn virtual_keys(ctrl: &Value) -> bool {
    match ctrl["type"].as_str() {
        Some("Win32") => true,
        Some("WlRoots") => ctrl["wlroots"]["use_win32_vk_code"] == true,
        Some("Linux") => ctrl["linux"]["use_win32_vk_code"] == true,
        _ => false,
    }
}

// Keep pipeline constants and option-derived shortcuts in the same key space.
// VK translation occurs at the input boundary, never twice.
fn evdev(vk: i32) -> Option<i32> {
    const LETTERS: [i32; 26] = [
        30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17,
        45, 21, 44,
    ];
    Some(match vk {
        65..=90 => LETTERS[(vk - 65) as usize],
        48 => 11,
        49..=57 => vk - 47,
        112..=121 => vk - 53,
        122..=123 => vk - 35,
        0x10 | 0xA0 => 42,
        0x11 | 0xA2 => 29,
        0x12 | 0xA4 => 56,
        0xA1 => 54,
        0xA3 => 97,
        0xA5 => 100,
        0x08 => 14,
        0x09 => 15,
        0x0D => 28,
        0x1B => 1,
        0x20 => 57,
        0x25 => 105,
        0x26 => 103,
        0x27 => 106,
        0x28 => 108,
        _ => return None,
    })
}

impl Project {
    pub fn map_key(&self, code: i32) -> Option<i32> {
        if virtual_keys(&self.controller) {
            evdev(code)
        } else {
            Some(code)
        }
    }

    fn keycode(&self, name: &str) -> Result<i32> {
        let name = name.trim().to_ascii_uppercase();
        let vk = match name.as_str() {
            "CTRL" => 17,
            "SHIFT" => 16,
            "ALT" => 18,
            "SPACE" => 32,
            "ENTER" => 13,
            "ESC" => 27,
            k if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() => k.as_bytes()[0] as i32,
            k => {
                111 + k
                    .strip_prefix('F')
                    .and_then(|n| n.parse::<i32>().ok())
                    .filter(|n| (1..=12).contains(n) && k == format!("F{n}"))
                    .context("Unsupported PI hotkey")?
            }
        };
        if virtual_keys(&self.controller) {
            return Ok(vk);
        }
        match self.controller["type"].as_str() {
            Some("Adb") => Ok(match vk {
                65..=90 => vk - 36,
                48..=57 => vk - 41,
                112..=123 => vk + 19,
                17 => 113,
                16 => 59,
                18 => 57,
                32 => 62,
                13 => 66,
                27 => 111,
                _ => anyhow::bail!(INVALID),
            }),
            Some("WlRoots" | "Linux" | "RRWL" | "Custom") => evdev(vk).context(INVALID),
            _ => Ok(vk),
        }
    }

    pub(super) fn hotkey(&self, fields: &mut Object, name: &str, binding: &str) -> Result<()> {
        let mut parts = binding.rsplitn(2, '+');
        let primary = self.keycode(parts.next().context(INVALID)?)?;
        fields.insert(name.into(), primary.into());
        fields.insert(format!("{name}.primary"), primary.into());
        if let Some(modifiers) = parts.next() {
            for (i, key) in modifiers.split('+').enumerate() {
                ensure!(i < 16, "PI hotkey is too long");
                let code = self.keycode(key)?;
                fields.insert(format!("{name}.modifier{}", i + 1), code.into());
                fields.insert(format!("{name}.modifiers[{i}]"), code.into());
            }
        }
        Ok(())
    }
}
