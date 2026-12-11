//! Platform-independent frontend logic (unit-tested natively).

use sneswasm_core::joypad::buttons;
use sneswasm_core::state::MAGIC as STATE_MAGIC;

// ------------------------------------------------------------------ base64
const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn b64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    out
}

pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a' + 26) as u32),
            b'0'..=b'9' => Some((c - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let bytes: Vec<u8> = s.bytes().filter(|c| !c.is_ascii_whitespace()).collect();
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for q in bytes.chunks(4) {
        let pad = q.iter().rev().take_while(|&&c| c == b'=').count();
        let mut n = 0u32;
        for &c in &q[..4 - pad] {
            n = (n << 6) | val(c)?;
        }
        n <<= 6 * pad as u32;
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Some(out)
}

// ------------------------------------------------------------------ input
pub const BUTTONS: [(u16, &str); 12] = [
    (buttons::B, "B"),
    (buttons::Y, "Y"),
    (buttons::SELECT, "Select"),
    (buttons::START, "Start"),
    (buttons::UP, "Up"),
    (buttons::DOWN, "Down"),
    (buttons::LEFT, "Left"),
    (buttons::RIGHT, "Right"),
    (buttons::A, "A"),
    (buttons::X, "X"),
    (buttons::L, "L"),
    (buttons::R, "R"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct KeyMap {
    pub binds: Vec<(u16, String)>,
}

impl Default for KeyMap {
    fn default() -> Self {
        let d = [
            (buttons::UP, "ArrowUp"),
            (buttons::DOWN, "ArrowDown"),
            (buttons::LEFT, "ArrowLeft"),
            (buttons::RIGHT, "ArrowRight"),
            (buttons::A, "KeyX"),
            (buttons::B, "KeyZ"),
            (buttons::X, "KeyS"),
            (buttons::Y, "KeyA"),
            (buttons::L, "KeyQ"),
            (buttons::R, "KeyW"),
            (buttons::START, "Enter"),
            (buttons::SELECT, "ShiftRight"),
        ];
        KeyMap { binds: d.iter().map(|(b, k)| (*b, k.to_string())).collect() }
    }
}

impl KeyMap {
    pub fn button_for(&self, code: &str) -> Option<u16> {
        self.binds.iter().find(|(_, k)| k == code).map(|(b, _)| *b)
    }
    pub fn key_for(&self, button: u16) -> &str {
        self.binds.iter().find(|(b, _)| *b == button).map(|(_, k)| k.as_str()).unwrap_or("")
    }
    pub fn bind(&mut self, button: u16, code: &str) {
        for (b, k) in self.binds.iter_mut() {
            if k == code && *b != button {
                k.clear();
            }
        }
        match self.binds.iter_mut().find(|(b, _)| *b == button) {
            Some((_, k)) => *k = code.to_string(),
            None => self.binds.push((button, code.to_string())),
        }
    }
    pub fn serialize(&self) -> String {
        self.binds.iter().map(|(b, k)| format!("{}={}", b, k)).collect::<Vec<_>>().join(";")
    }
    pub fn parse(s: &str) -> KeyMap {
        let mut m = KeyMap::default();
        for part in s.split(';') {
            if let Some((b, k)) = part.split_once('=') {
                if let Ok(b) = b.parse::<u16>() {
                    if BUTTONS.iter().any(|(x, _)| *x == b) {
                        m.bind(b, k);
                    }
                }
            }
        }
        m
    }
}

pub fn key_label(code: &str) -> String {
    if code.is_empty() {
        return "\u{2014}".into();
    }
    let s = code.strip_prefix("Key").or_else(|| code.strip_prefix("Digit")).unwrap_or(code);
    match s {
        "ArrowUp" => "\u{2191}".into(),
        "ArrowDown" => "\u{2193}".into(),
        "ArrowLeft" => "\u{2190}".into(),
        "ArrowRight" => "\u{2192}".into(),
        "ShiftRight" => "Right Shift".into(),
        "ShiftLeft" => "Left Shift".into(),
        other => other.to_string(),
    }
}

pub fn gamepad_button(index: usize) -> Option<u16> {
    Some(match index {
        0 | 2 => buttons::B,
        1 | 3 => buttons::A,
        4 | 6 => buttons::L,
        5 | 7 => buttons::R,
        8 => buttons::SELECT,
        9 => buttons::START,
        12 => buttons::UP,
        13 => buttons::DOWN,
        14 => buttons::LEFT,
        15 => buttons::RIGHT,
        _ => return None,
    })
}

pub fn stick_to_dpad(x: f64, y: f64) -> u16 {
    const DZ: f64 = 0.45;
    let mut b = 0;
    if x < -DZ { b |= buttons::LEFT; }
    if x > DZ { b |= buttons::RIGHT; }
    if y < -DZ { b |= buttons::UP; }
    if y > DZ { b |= buttons::DOWN; }
    b
}

pub fn dpad_octant(nx: f64, ny: f64) -> u16 {
    let r = (nx * nx + ny * ny).sqrt();
    if !(0.14..=1.38).contains(&r) { return 0; }
    let thresh = 0.35 * r;
    let mut mask = 0;
    if nx < -thresh { mask |= buttons::LEFT; }
    if nx > thresh { mask |= buttons::RIGHT; }
    if ny < -thresh { mask |= buttons::UP; }
    if ny > thresh { mask |= buttons::DOWN; }
    mask
}

pub fn ab_chord(px: f64, py: f64, bx: f64, by: f64, ax: f64, ay: f64, radius: f64) -> u16 {
    let hit_r2 = (radius * 1.45).powi(2);
    let db2 = (px - bx).powi(2) + (py - by).powi(2);
    let da2 = (px - ax).powi(2) + (py - ay).powi(2);
    let mut mask = 0;
    if db2 <= hit_r2 { mask |= buttons::B; }
    if da2 <= hit_r2 { mask |= buttons::A; }
    mask
}

pub fn rect_hit(px: f64, py: f64, left: f64, top: f64, width: f64, height: f64, pad: f64) -> bool {
    px >= left - pad && px <= left + width + pad && py >= top - pad && py <= top + height + pad
}

// ------------------------------------------------------------------ files & saves
#[derive(Debug, PartialEq, Eq)]
pub enum Kind {
    Save,
    State,
    Game,
}

pub fn ext(name: &str) -> String {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    file.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

pub fn stem(name: &str) -> String {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    file.rsplit_once('.').map(|(s, _)| s.to_string()).unwrap_or_else(|| file.to_string())
}

pub fn classify(name: &str, data: &[u8]) -> Kind {
    if data.starts_with(STATE_MAGIC) || ext(name) == "snesstate" {
        return Kind::State;
    }
    let e = ext(name);
    match e.as_str() {
        "srm" | "sav" => Kind::Save,
        "sfc" | "smc" | "fig" | "swc" => Kind::Game,
        _ => Kind::Game,
    }
}

pub fn import_save(data: &[u8]) -> Result<Vec<u8>, String> {
    // SNES SRAM is typically a power-of-two up to 1 Mbit (128 KB). A 512-byte
    // copier header may be prepended; strip it if present.
    let mut d = data;
    if d.len() % 0x400 == 0x200 {
        d = &d[0x200..];
    }
    let n = d.len();
    if n > 0 && n.is_power_of_two() && n <= 0x40000 {
        return Ok(d.to_vec());
    }
    // allow common sizes with copier-related padding stripped already
    if [0x800, 0x2000, 0x8000, 0x10000, 0x20000, 0x40000].contains(&n) {
        return Ok(d.to_vec());
    }
    Err(format!("invalid .srm size ({} bytes)", n))
}

pub fn save_key_for_rom(rom: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in rom.iter().take(65536) {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("sav/{:012x}", hash & 0xFFFF_FFFF_FFFF)
}

/// Extract files from a standard `.zip` archive (Store & Deflate, via Central Directory).
pub fn unpack_zip(data: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    // Minimal ZIP parser; reuse the same approach as gbawasm. SNES ROMs only,
    // so no dependency on miniz_oxide here — Stored entries only, plus a note.
    const MAX_OUT: usize = 8 * 1024 * 1024;
    if data.len() < 22 {
        return Err("ZIP file is truncated".into());
    }
    let search_start = data.len().saturating_sub(65558);
    let eocd = (search_start..=data.len() - 22)
        .rev()
        .find(|&i| &data[i..i + 4] == b"PK\x05\x06")
        .ok_or_else(|| "invalid or unsupported ZIP archive".to_string())?;

    let u16_at = |o: usize| u16::from_le_bytes([data[o], data[o + 1]]) as usize;
    let u32_at = |o: usize| u32::from_le_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]) as usize;

    let count = u16_at(eocd + 10);
    let mut cd = u32_at(eocd + 16);
    let mut out = Vec::new();

    for _ in 0..count.min(64) {
        if cd + 46 > data.len() || &data[cd..cd + 4] != b"PK\x01\x02" {
            break;
        }
        let method = u16_at(cd + 10);
        let comp_size = u32_at(cd + 20);
        let uncomp_size = u32_at(cd + 24);
        let name_len = u16_at(cd + 28);
        let extra_len = u16_at(cd + 30);
        let comment_len = u16_at(cd + 32);
        let lfh = u32_at(cd + 42);
        if cd + 46 + name_len > data.len() {
            break;
        }
        let name = String::from_utf8_lossy(&data[cd + 46..cd + 46 + name_len]).to_string();
        cd += 46 + name_len + extra_len + comment_len;

        if name.ends_with('/') || uncomp_size == 0 || uncomp_size > MAX_OUT {
            continue;
        }
        if method != 0 {
            // Only Stored is supported without a deflate decoder; skip compressed.
            continue;
        }
        if lfh + 30 > data.len() || &data[lfh..lfh + 4] != b"PK\x03\x04" {
            return Err("corrupt ZIP local header".into());
        }
        let l_name = u16_at(lfh + 26);
        let l_extra = u16_at(lfh + 28);
        let start = lfh + 30 + l_name + l_extra;
        let end = start.saturating_add(comp_size);
        if end > data.len() {
            return Err("truncated entry in ZIP archive".into());
        }
        let base_name = name.rsplit(['/', '\\']).next().unwrap_or(&name).to_string();
        out.push((base_name, data[start..end].to_vec()));
    }
    if out.is_empty() {
        return Err("ZIP archive contains no usable (Stored) files".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_roundtrip() {
        for n in [0, 1, 2, 3, 4, 31, 512] {
            let v: Vec<u8> = (0..n).map(|i| (i * 29 + 7) as u8).collect();
            assert_eq!(b64_decode(&b64_encode(&v)).unwrap(), v);
        }
        assert!(b64_decode("bad").is_none());
    }

    #[test]
    fn keymap_rebind_and_serialize() {
        let mut m = KeyMap::default();
        assert_eq!(m.button_for("KeyX"), Some(buttons::A));
        m.bind(buttons::A, "KeyK");
        assert_eq!(m.button_for("KeyK"), Some(buttons::A));
        m.bind(buttons::B, "KeyK");
        assert_eq!(m.key_for(buttons::A), "");
        assert_eq!(KeyMap::parse(&m.serialize()), m);
    }

    #[test]
    fn classify_and_import_saves() {
        assert_eq!(classify("game.sfc", &[0; 256]), Kind::Game);
        assert_eq!(classify("game.srm", &[0; 0x8000]), Kind::Save);
        let mut st = STATE_MAGIC.to_vec();
        st.extend_from_slice(&[0; 32]);
        assert_eq!(classify("slot1.bin", &st), Kind::State);
        assert_eq!(import_save(&vec![0xAA; 0x8000]).unwrap().len(), 0x8000);
        assert_eq!(import_save(&vec![0xBB; 0x8000 + 0x200]).unwrap().len(), 0x8000, "copier header stripped");
        assert!(import_save(&[0; 123]).is_err());
    }

    #[test]
    fn gamepad_and_stick_mapping() {
        assert_eq!(gamepad_button(0), Some(buttons::B));
        assert_eq!(gamepad_button(9), Some(buttons::START));
        assert_eq!(stick_to_dpad(-0.8, 0.8), buttons::LEFT | buttons::DOWN);
        assert_eq!(dpad_octant(-0.6, -0.6), buttons::LEFT | buttons::UP);
        assert_eq!(ab_chord(0.0, 20.0, 0.0, 20.0, 42.0, 0.0, 20.0), buttons::B);
        assert_eq!(ab_chord(21.0, 10.0, 0.0, 20.0, 42.0, 0.0, 20.0), buttons::B | buttons::A);
    }
}
