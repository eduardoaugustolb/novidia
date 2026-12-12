//! Port de `pi-tui/keys.ts`: `parseKey` / `matchesKey` / `KeyId`.
//!
//! A entrada é a string crua do terminal (como no TS, pós-StdinBuffer).
//! Ordem canônica de modificadores na saída: `shift+ctrl+alt+super`.
//! O flag global "kitty protocol active" espelha o módulo TS via um AtomicBool.

use std::sync::atomic::{AtomicBool, Ordering};

static KITTY_ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn set_kitty_protocol_active(active: bool) {
    KITTY_ACTIVE.store(active, Ordering::Relaxed);
}

pub fn is_kitty_protocol_active() -> bool {
    KITTY_ACTIVE.load(Ordering::Relaxed)
}

// Bits de modificador (wire é +1).
pub const MOD_SHIFT: u8 = 1;
pub const MOD_ALT: u8 = 2;
pub const MOD_CTRL: u8 = 4;
pub const MOD_SUPER: u8 = 8;
const LOCK_MASK: u8 = 192; // caps(64) + numlock(128)

pub fn is_key_release(data: &str) -> bool {
    if data.contains("\x1b[200~") {
        return false;
    }
    [
        ":3u", ":3~", ":3A", ":3B", ":3C", ":3D", ":3H", ":3F", ":3P", ":3Q", ":3S",
    ]
    .iter()
    .any(|t| data.contains(t))
}

pub fn is_key_repeat(data: &str) -> bool {
    if data.contains("\x1b[200~") {
        return false;
    }
    [
        ":2u", ":2~", ":2A", ":2B", ":2C", ":2D", ":2H", ":2F", ":2P", ":2Q", ":2S",
    ]
    .iter()
    .any(|t| data.contains(t))
}

// ---------------------------------------------------------------------------
// KeyId parsing
// ---------------------------------------------------------------------------

pub const SPECIALS: &[&str] = &[
    "escape",
    "enter",
    "return",
    "tab",
    "space",
    "backspace",
    "delete",
    "insert",
    "clear",
    "home",
    "end",
    "pageUp",
    "pageDown",
    "up",
    "down",
    "left",
    "right",
    "f1",
    "f2",
    "f3",
    "f4",
    "f5",
    "f6",
    "f7",
    "f8",
    "f9",
    "f10",
    "f11",
    "f12",
];

const SYMBOLS: &str = "`-=[]\\;',./!@#$%^&*()_+|~{}:<>?";

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedKeyId {
    pub mods: u8,
    pub key: String,
}

pub fn parse_key_id(id: &str) -> Option<ParsedKeyId> {
    let mut rest = id.to_lowercase();
    let mut mods: u8 = 0;
    loop {
        let mut consumed = false;
        for (prefix, bit) in [
            ("ctrl+", MOD_CTRL),
            ("shift+", MOD_SHIFT),
            ("alt+", MOD_ALT),
            ("super+", MOD_SUPER),
        ] {
            if let Some(stripped) = rest.strip_prefix(prefix) {
                if mods & bit != 0 {
                    return None; // duplicado
                }
                mods |= bit;
                rest = stripped.to_string();
                consumed = true;
                break;
            }
        }
        if !consumed {
            break;
        }
    }
    if rest.is_empty() {
        return None;
    }
    if rest.contains('+') && rest != "+" {
        return None;
    }
    // Canonicaliza nomes especiais (case-insensitive na entrada).
    let key: String = match rest.as_str() {
        "esc" | "escape" => "escape".to_string(),
        "pageup" => "pageUp".to_string(),
        "pagedown" => "pageDown".to_string(),
        "return" => "return".to_string(),
        other => {
            let is_special = SPECIALS.iter().any(|s| s.to_lowercase() == other);
            let is_fkey = other.len() >= 2
                && other.starts_with('f')
                && other[1..].chars().all(|c| c.is_ascii_digit())
                && other[1..]
                    .parse::<u32>()
                    .is_ok_and(|n| (1..=12).contains(&n));
            let is_symbol = other.chars().count() == 1
                && (other.chars().next().unwrap().is_ascii_alphanumeric()
                    || SYMBOLS.contains(other.chars().next().unwrap()));
            if !(is_special || is_fkey || is_symbol) {
                return None;
            }
            other.to_string()
        }
    };
    Some(ParsedKeyId { mods, key })
}

fn format_key_name(mods: u8, base: &str) -> String {
    let mut out = String::new();
    if mods & MOD_SHIFT != 0 {
        out.push_str("shift+");
    }
    if mods & MOD_CTRL != 0 {
        out.push_str("ctrl+");
    }
    if mods & MOD_ALT != 0 {
        out.push_str("alt+");
    }
    if mods & MOD_SUPER != 0 {
        out.push_str("super+");
    }
    out.push_str(base);
    out
}

/// Atalhos estilo `Key` do TS (nomes minúsculos como no objeto TS).
pub struct Key;
#[allow(non_upper_case_globals)]
impl Key {
    pub const escape: &'static str = "escape";
    pub const enter: &'static str = "enter";
    pub const tab: &'static str = "tab";
    pub const backspace: &'static str = "backspace";
    pub const delete: &'static str = "delete";
    pub const insert: &'static str = "insert";
    pub const home: &'static str = "home";
    pub const end: &'static str = "end";
    pub const page_up: &'static str = "pageUp";
    pub const page_down: &'static str = "pageDown";
    pub const up: &'static str = "up";
    pub const down: &'static str = "down";
    pub const left: &'static str = "left";
    pub const right: &'static str = "right";
    pub const space: &'static str = "space";
    pub const backtick: &'static str = "`";

    pub fn ctrl(k: &str) -> String {
        format!("ctrl+{}", k)
    }
    pub fn shift(k: &str) -> String {
        format!("shift+{}", k)
    }
    pub fn alt(k: &str) -> String {
        format!("alt+{}", k)
    }
    pub fn super_(k: &str) -> String {
        format!("super+{}", k)
    }
    pub fn ctrl_shift(k: &str) -> String {
        format!("ctrl+shift+{}", k)
    }
    pub fn ctrl_alt(k: &str) -> String {
        format!("ctrl+alt+{}", k)
    }
    pub fn shift_alt(k: &str) -> String {
        format!("shift+alt+{}", k)
    }
    pub fn ctrl_shift_alt(k: &str) -> String {
        format!("ctrl+shift+alt+{}", k)
    }
}

// ---------------------------------------------------------------------------
// Parsers de sequência (kitty CSI-u, modifyOtherKeys, funcionais)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
pub struct KittyCsiU {
    pub codepoint: u32,
    pub shifted: Option<u32>,
    pub base: Option<u32>,
    /// Bits 1-based decodificados (mod-1), sem lock mask removida.
    pub mods_raw: u8,
    pub event_type: u8,
}

fn parse_u(s: &str) -> Option<u32> {
    if s.is_empty() {
        None
    } else {
        s.parse().ok()
    }
}

/// Parseia `ESC[<cp>[:shifted[:base]];[mod[:event]]u` (âncoras completas).
pub fn parse_kitty_csi_u(data: &str) -> Option<KittyCsiU> {
    let body = data.strip_prefix("\x1b[")?.strip_suffix('u')?;
    let (main, mod_part) = match body.split_once(';') {
        Some((m, mo)) => (m, Some(mo)),
        None => (body, None),
    };
    let main_parts: Vec<&str> = main.split(':').collect();
    if main_parts.len() > 3 {
        return None;
    }
    let codepoint = parse_u(main_parts[0])?;
    let shifted = if main_parts.len() > 1 {
        parse_u(main_parts[1])
    } else {
        None
    };
    let base = if main_parts.len() > 2 {
        parse_u(main_parts[2])
    } else {
        None
    };
    let (mods_raw, event_type) = match mod_part {
        None => (0u8, 1u8),
        Some(mo) => {
            let mp: Vec<&str> = mo.split(':').collect();
            if mp.len() > 2 {
                return None;
            }
            let wire = parse_u(mp[0]).unwrap_or(1);
            let ev = if mp.len() > 1 {
                parse_u(mp[1]).unwrap_or(1) as u8
            } else {
                1
            };
            let bits = if wire == 0 { 0 } else { (wire - 1) as u8 };
            (bits, ev)
        }
    };
    Some(KittyCsiU {
        codepoint,
        shifted,
        base,
        mods_raw,
        event_type,
    })
}

#[derive(Debug, Clone, Copy)]
pub struct Mok {
    pub codepoint: u32,
    pub mods_raw: u8,
}

pub fn parse_modify_other_keys(data: &str) -> Option<Mok> {
    let body = data.strip_prefix("\x1b[27;")?.strip_suffix('~')?;
    let (mod_s, cp_s) = body.split_once(';')?;
    let wire: u32 = mod_s.parse().ok()?;
    let codepoint: u32 = cp_s.parse().ok()?;
    Some(Mok {
        codepoint,
        mods_raw: if wire == 0 { 0 } else { (wire - 1) as u8 },
    })
}

fn functional_name_from_code(n: u32) -> Option<&'static str> {
    Some(match n {
        2 => "insert",
        3 => "delete",
        5 => "pageUp",
        6 => "pageDown",
        7 => "home",
        8 => "end",
        11 => "f1",
        12 => "f2",
        13 => "f3",
        14 => "f4",
        15 => "f5",
        17 => "f6",
        18 => "f7",
        19 => "f8",
        20 => "f9",
        21 => "f10",
        23 => "f11",
        24 => "f12",
        _ => return None,
    })
}

/// Kitty: `\x1b[1;<mod>[:ev][ABCDHF]`, `\x1b[<n>[;<mod>[:ev]]~`,
/// `\x1b[(1;<mod>[:ev])?[PQS]`. Retorna (nome base, mods sem lock).
fn parse_kitty_functional(data: &str) -> Option<(String, u8)> {
    let body_all = data.strip_prefix("\x1b[")?;
    let (body, final_byte) = body_all.split_at(body_all.len().checked_sub(1)?);
    let final_byte = final_byte.chars().next()?;
    let mods_and_event = |s: &str| -> Option<u8> {
        if s.is_empty() {
            return Some(0);
        }
        let mp: Vec<&str> = s.split(':').collect();
        let wire: u32 = mp[0].parse().ok()?;
        Some((if wire == 0 { 0 } else { (wire - 1) as u8 }) & !LOCK_MASK)
    };
    match final_byte {
        'A' | 'B' | 'C' | 'D' | 'H' | 'F' => {
            // Deve ser 1;<mod....>
            let rest = body.strip_prefix("1;")?;
            let mods = mods_and_event(rest)?;
            let name = match final_byte {
                'A' => "up",
                'B' => "down",
                'C' => "right",
                'D' => "left",
                'H' => "home",
                _ => "end",
            };
            Some((name.to_string(), mods))
        }
        '~' => {
            let (n_s, mod_s) = match body.split_once(';') {
                Some((n, m)) => (n, m),
                None => (body, ""),
            };
            let n: u32 = n_s.parse().ok()?;
            let name = functional_name_from_code(n)?;
            Some((name.to_string(), mods_and_event(mod_s)?))
        }
        'P' | 'Q' | 'S' => {
            let mods = if body.is_empty() {
                0
            } else {
                let rest = body.strip_prefix("1;")?;
                mods_and_event(rest)?
            };
            let name = match final_byte {
                'P' => "f1",
                'Q' => "f2",
                _ => "f4",
            };
            Some((name.to_string(), mods))
        }
        _ => None,
    }
}

fn pua_functional_name(cp: u32) -> Option<&'static str> {
    Some(match cp {
        57417 => "left",
        57418 => "right",
        57419 => "up",
        57420 => "down",
        57421 => "pageUp",
        57422 => "pageDown",
        57423 => "home",
        57424 => "end",
        57426 => "insert",
        57427 => "delete",
        57414 => "enter",
        _ => return None,
    })
}

fn pua_char(cp: u32) -> Option<char> {
    match cp {
        57399..=57408 => char::from_u32('0' as u32 + (cp - 57399)),
        57409 => Some('.'),
        57410 => Some('/'),
        57411 => Some('*'),
        57412 => Some('-'),
        57413 => Some('+'),
        57415 => Some('='),
        57416 => Some(','),
        _ => None,
    }
}

const SHIFTED_SYMBOL_KEYS: &str = "~!@#$%^&*()_+|{}:<>?";

fn normalize_letter_cp(cp: u32, mods_raw: u8) -> u32 {
    // A-Z viram a-z quando shift está setado, ou caps-lock com outro modificador.
    if (0x41..=0x5A).contains(&cp) {
        let shift = mods_raw & MOD_SHIFT != 0;
        let caps = mods_raw & 64 != 0 && (mods_raw & !LOCK_MASK) != 0;
        if shift || caps {
            return cp + 32;
        }
    }
    cp
}

fn mods_without_lock(mods_raw: u8) -> u8 {
    mods_raw & !LOCK_MASK
}

/// (codepoint normalizado, mods sem lock) de CSI-u ou modifyOtherKeys.
fn kitty_or_mok_codepoint(data: &str) -> Option<(u32, u8)> {
    if let Some(k) = parse_kitty_csi_u(data) {
        return Some((
            normalize_letter_cp(k.codepoint, k.mods_raw),
            mods_without_lock(k.mods_raw),
        ));
    }
    if let Some(m) = parse_modify_other_keys(data) {
        return Some((
            normalize_letter_cp(m.codepoint, m.mods_raw),
            mods_without_lock(m.mods_raw),
        ));
    }
    None
}

pub fn decode_kitty_printable(data: &str) -> Option<String> {
    let k = parse_kitty_csi_u(data)?;
    let mods = k.mods_raw;
    if mods_without_lock(mods) & !(MOD_SHIFT) != 0 {
        return None;
    }
    let cp = if mods & MOD_SHIFT != 0 {
        k.shifted.unwrap_or(k.codepoint)
    } else {
        k.codepoint
    };
    if cp < 32 || (57344..=63743).contains(&cp) {
        return None;
    }
    char::from_u32(cp).map(|c| c.to_string())
}

pub fn decode_modify_other_keys_printable(data: &str) -> Option<String> {
    let m = parse_modify_other_keys(data)?;
    if mods_without_lock(m.mods_raw) & !(MOD_SHIFT) != 0 {
        return None;
    }
    let cp = m.codepoint;
    if cp < 32 || (57344..=63743).contains(&cp) {
        return None;
    }
    char::from_u32(cp).map(|c| c.to_string())
}

pub fn decode_printable_key(data: &str) -> Option<String> {
    decode_kitty_printable(data).or_else(|| decode_modify_other_keys_printable(data))
}

// ---------------------------------------------------------------------------
// Sequências legadas
// ---------------------------------------------------------------------------

fn legacy_plain_seqs(base: &str) -> Vec<&'static str> {
    match base {
        "up" => vec!["\x1b[A", "\x1bOA"],
        "down" => vec!["\x1b[B", "\x1bOB"],
        "right" => vec!["\x1b[C", "\x1bOC"],
        "left" => vec!["\x1b[D", "\x1bOD"],
        "home" => vec!["\x1b[H", "\x1bOH", "\x1b[1~", "\x1b[7~"],
        "end" => vec!["\x1b[F", "\x1bOF", "\x1b[4~", "\x1b[8~"],
        "insert" => vec!["\x1b[2~"],
        "delete" => vec!["\x1b[3~"],
        "pageUp" => vec!["\x1b[5~", "\x1b[[5~"],
        "pageDown" => vec!["\x1b[6~", "\x1b[[6~"],
        "clear" => vec!["\x1b[E", "\x1bOE"],
        "f1" => vec!["\x1bOP", "\x1b[11~", "\x1b[[A"],
        "f2" => vec!["\x1bOQ", "\x1b[12~", "\x1b[[B"],
        "f3" => vec!["\x1bOR", "\x1b[13~", "\x1b[[C"],
        "f4" => vec!["\x1bOS", "\x1b[14~", "\x1b[[D"],
        "f5" => vec!["\x1b[15~", "\x1b[[E"],
        "f6" => vec!["\x1b[17~"],
        "f7" => vec!["\x1b[18~"],
        "f8" => vec!["\x1b[19~"],
        "f9" => vec!["\x1b[20~"],
        "f10" => vec!["\x1b[21~"],
        "f11" => vec!["\x1b[23~"],
        "f12" => vec!["\x1b[24~"],
        _ => vec![],
    }
}

fn legacy_modified_seqs(base: &str, shift: bool) -> Vec<String> {
    // shift => sufixo '$' nas formas numéricas; ctrl => '^'.
    let suffix = if shift { '$' } else { '^' };
    let numeric: &[&str] = match base {
        "insert" => &["2"],
        "delete" => &["3"],
        "pageUp" => &["5"],
        "pageDown" => &["6"],
        "home" => &["1", "7"],
        "end" => &["4", "8"],
        "f1" => &["11"],
        "f2" => &["12"],
        "f3" => &["13"],
        "f4" => &["14"],
        "f5" => &["15"],
        "f6" => &["17"],
        "f7" => &["18"],
        "f8" => &["19"],
        "f9" => &["20"],
        "f10" => &["21"],
        "f11" => &["23"],
        "f12" => &["24"],
        _ => return vec![],
    };
    numeric
        .iter()
        .map(|n| format!("\x1b[{}~", n).replace('~', &suffix.to_string()))
        .collect()
}

fn legacy_arrow_modified_seqs(base: &str, shift: bool) -> Vec<&'static str> {
    // shift: \x1b[a-d ; ctrl: \x1bOa-d
    let lower = match (base, shift) {
        ("up", true) => Some("\x1b[a"),
        ("down", true) => Some("\x1b[b"),
        ("right", true) => Some("\x1b[c"),
        ("left", true) => Some("\x1b[d"),
        ("up", false) => Some("\x1bOa"),
        ("down", false) => Some("\x1bOb"),
        ("right", false) => Some("\x1bOc"),
        ("left", false) => Some("\x1bOd"),
        ("clear", true) => Some("\x1b[e"),
        ("clear", false) => Some("\x1bOe"),
        _ => None,
    };
    lower.into_iter().collect()
}

fn is_functional_base(base: &str) -> bool {
    !legacy_plain_seqs(base).is_empty()
}

fn raw_ctrl_byte_for_key(key: &str) -> Option<u8> {
    let c = key.chars().next()?;
    Some(match c {
        'a'..='z' => (c as u8 - b'a') + 1,
        '[' => 27,
        '\\' => 28,
        ']' => 29,
        '_' | '-' => 31,
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// matchesKey
// ---------------------------------------------------------------------------

fn kitty_functional_matches(data: &str, base: &str, mods: u8) -> bool {
    if let Some((name, km)) = parse_kitty_functional(data) {
        if name == base && km == mods {
            return true;
        }
    }
    if let Some(k) = parse_kitty_csi_u(data) {
        if let Some(name) = pua_functional_name(k.codepoint) {
            if name == base && mods_without_lock(k.mods_raw) == mods {
                return true;
            }
        }
    }
    false
}

pub fn matches_key(data: &str, key_id: &str) -> bool {
    if data.contains("\x1b[200~") {
        return false;
    }
    let Some(parsed) = parse_key_id(key_id) else {
        return false;
    };
    let mods = parsed.mods;
    let base = parsed.key.as_str();
    let kitty = is_kitty_protocol_active();

    // escape
    if base == "escape" {
        if mods != 0 {
            return false;
        }
        if data == "\x1b" {
            return true;
        }
        if let Some((cp, m)) = kitty_or_mok_codepoint(data) {
            return cp == 27 && m == 0;
        }
        return false;
    }

    // enter / return
    if base == "enter" || base == "return" {
        return matches_enter(data, mods, kitty);
    }

    // tab
    if base == "tab" {
        if mods == MOD_SHIFT {
            if data == "\x1b[Z" {
                return true;
            }
            if let Some((cp, m)) = kitty_or_mok_codepoint(data) {
                return cp == 9 && m == MOD_SHIFT;
            }
            return false;
        }
        if mods == 0 {
            if data == "\t" {
                return true;
            }
            if let Some(k) = parse_kitty_csi_u(data) {
                return k.codepoint == 9 && mods_without_lock(k.mods_raw) == 0;
            }
            return false;
        }
        if let Some((cp, m)) = kitty_or_mok_codepoint(data) {
            return cp == 9 && m == mods;
        }
        return false;
    }

    // space
    if base == "space" {
        if mods == 0 {
            if data == " " {
                return true;
            }
            if let Some((cp, m)) = kitty_or_mok_codepoint(data) {
                return cp == 32 && m == 0;
            }
            return false;
        }
        if mods == MOD_CTRL && !kitty {
            return data == "\x00";
        }
        if mods == MOD_ALT && !kitty {
            return data == "\x1b ";
        }
        if let Some((cp, m)) = kitty_or_mok_codepoint(data) {
            return cp == 32 && m == mods;
        }
        return false;
    }

    // backspace
    if base == "backspace" {
        if mods == MOD_ALT {
            if data == "\x1b\x7f" || data == "\x1b\x08" {
                return true;
            }
            if let Some((cp, m)) = kitty_or_mok_codepoint(data) {
                return cp == 127 && m == MOD_ALT;
            }
            return false;
        }
        if mods == MOD_CTRL {
            // Heurística WT do TS: \x08 é ctrl+backspace só na sessão WT.
            let wt = windows_terminal_session();
            if data == "\x08" {
                return wt;
            }
            if let Some((cp, m)) = kitty_or_mok_codepoint(data) {
                return (cp == 127 || cp == 8) && m == MOD_CTRL;
            }
            return false;
        }
        if mods == 0 {
            if data == "\x7f" {
                return true;
            }
            if data == "\x08" {
                return !windows_terminal_session();
            }
            if let Some((cp, m)) = kitty_or_mok_codepoint(data) {
                return cp == 127 && m == 0;
            }
            return false;
        }
        if let Some((cp, m)) = kitty_or_mok_codepoint(data) {
            return cp == 127 && m == mods;
        }
        return false;
    }

    // Teclas funcionais / navegação / F-keys
    if is_functional_base(base) {
        // alt+setas legadas especiais
        if mods == MOD_ALT && matches!(base, "up" | "down" | "left" | "right") {
            let specials: &[&str] = match base {
                "up" => &["\x1bp"],
                "down" => &["\x1bn"],
                "left" => &["\x1b[1;3D", "\x1bb"],
                _ => &["\x1b[1;3C", "\x1bf"],
            };
            if specials.contains(&data) {
                return true;
            }
            if !kitty {
                let legacy_alt = match base {
                    "left" => "\x1bB",
                    "right" => "\x1bF",
                    _ => "",
                };
                if !legacy_alt.is_empty() && data == legacy_alt {
                    return true;
                }
            }
        }
        if mods == MOD_CTRL && (base == "left" || base == "right") {
            let seq = if base == "left" {
                "\x1b[1;5D"
            } else {
                "\x1b[1;5C"
            };
            if data == seq {
                return true;
            }
        }
        if kitty_functional_matches(data, base, mods) {
            return true;
        }
        if mods == 0 {
            return legacy_plain_seqs(base).contains(&data);
        }
        if mods == MOD_SHIFT {
            if legacy_arrow_modified_seqs(base, true).contains(&data) {
                return true;
            }
            return legacy_modified_seqs(base, true).iter().any(|s| data == *s);
        }
        if mods == MOD_CTRL {
            if legacy_arrow_modified_seqs(base, false).contains(&data) {
                return true;
            }
            return legacy_modified_seqs(base, false).iter().any(|s| data == *s);
        }
        return false;
    }

    // Letra / dígito / símbolo
    let key_char = base.chars().next().unwrap_or('\0');
    let key_lower = key_char.to_lowercase().next().unwrap_or(key_char);

    if mods == MOD_CTRL | MOD_ALT && !kitty {
        if let Some(byte) = raw_ctrl_byte_for_key(&key_lower.to_string()) {
            let expected = vec![0x1bu8, byte];
            return data.as_bytes() == expected.as_slice();
        }
        return false;
    }
    if mods == MOD_ALT && !kitty {
        // ESC + tecla (a tecla do KeyId é minúscula; aceita maiúscula digitada)
        if data.len() == 2 && data.starts_with('\x1b') {
            let c = data.chars().nth(1).unwrap();
            return c == key_lower || c == key_char || c.to_lowercase().next() == Some(key_lower);
        }
        return false;
    }
    if mods == MOD_CTRL {
        if let Some(byte) = raw_ctrl_byte_for_key(&key_lower.to_string()) {
            if data.len() == 1 && data.as_bytes()[0] == byte {
                return true;
            }
        }
        if let Some((cp, m)) = kitty_or_mok_codepoint(data) {
            return m == MOD_CTRL && char_matches_cp(cp, key_lower);
        }
        return false;
    }
    if mods == MOD_SHIFT && key_lower.is_ascii_alphabetic() {
        // Shift+letra legado = caractere maiúsculo.
        if let Some(km) = kitty_or_mok_codepoint(data) {
            if km.1 == MOD_SHIFT && char_matches_cp(km.0, key_lower) {
                return true;
            }
        }
        return data.chars().count() == 1
            && data
                .chars()
                .next()
                .is_some_and(|c| c == key_lower.to_uppercase().next().unwrap_or(key_lower));
    }
    if mods == 0 {
        if data == base {
            return true;
        }
        if data.chars().count() == 1 {
            let dc = data.chars().next().unwrap();
            // data === key com key minúscula: "A" não casa com "a" no TS
            // (parseKey devolve "A"); matchesKey compara com a chave dada.
            if dc == key_char {
                return true;
            }
        }
        if let Some((cp, m)) = kitty_or_mok_codepoint(data) {
            return m == 0 && char_matches_cp(cp, key_lower);
        }
        return false;
    }
    // Demais modificadores: somente kitty/mok.
    if let Some((cp, m)) = kitty_or_mok_codepoint(data) {
        return m == mods && char_matches_cp(cp, key_lower);
    }
    false
}

fn char_matches_cp(cp: u32, key_lower: char) -> bool {
    if let Some(c) = char::from_u32(cp) {
        return c.to_lowercase().next() == Some(key_lower) || c == key_lower;
    }
    if let Some(c) = pua_char(cp) {
        return c == key_lower;
    }
    false
}

fn windows_terminal_session() -> bool {
    std::env::var_os("WT_SESSION").is_some()
}

fn matches_enter(data: &str, mods: u8, kitty: bool) -> bool {
    let enter_cps = [13u32, 57414];
    if mods == MOD_SHIFT {
        if kitty && (data == "\x1b\r" || data == "\n") {
            return true;
        }
        if let Some((cp, m)) = kitty_or_mok_codepoint(data) {
            return enter_cps.contains(&cp) && m == MOD_SHIFT;
        }
        return false;
    }
    if mods == MOD_ALT {
        if !kitty && data == "\x1b\r" {
            return true;
        }
        if let Some((cp, m)) = kitty_or_mok_codepoint(data) {
            return enter_cps.contains(&cp) && m == MOD_ALT;
        }
        return false;
    }
    if mods == 0 {
        if data == "\r" || data == "\x1bOM" {
            return true;
        }
        if !kitty && data == "\n" {
            return true;
        }
        if let Some((cp, m)) = kitty_or_mok_codepoint(data) {
            return enter_cps.contains(&cp) && m == 0;
        }
        return false;
    }
    if let Some((cp, m)) = kitty_or_mok_codepoint(data) {
        return enter_cps.contains(&cp) && m == mods;
    }
    false
}

// ---------------------------------------------------------------------------
// parseKey
// ---------------------------------------------------------------------------

pub fn parse_key(data: &str) -> Option<String> {
    if data.contains("\x1b[200~") {
        return None;
    }
    // 1) Kitty CSI-u / kitty funcional (com transform de símbolo deslocado)
    if let Some(k) = parse_kitty_csi_u(data) {
        let mods = mods_without_lock(k.mods_raw);
        if mods & MOD_SHIFT != 0 {
            if let Some(shifted_cp) = k.shifted {
                if let Some(sc) = char::from_u32(shifted_cp) {
                    if SHIFTED_SYMBOL_KEYS.contains(sc) {
                        let base = sc.to_string();
                        return Some(format_key_name(mods & !MOD_SHIFT, &base));
                    }
                }
            }
        }
        let cp = normalize_letter_cp(k.codepoint, k.mods_raw);
        if let Some(name) = pua_functional_name(cp) {
            return Some(format_key_name(mods, name));
        }
        let ch = char::from_u32(cp)?;
        let base_name = kitty_base_name(ch, cp);
        return Some(format_key_name(mods, &base_name));
    }
    if let Some((name, mods)) = parse_kitty_functional(data) {
        return Some(format_key_name(mods, &name));
    }
    // 2) modifyOtherKeys
    if let Some(m) = parse_modify_other_keys(data) {
        let mods = mods_without_lock(m.mods_raw);
        let cp = normalize_letter_cp(m.codepoint, m.mods_raw);
        if let Some(name) = pua_functional_name(cp) {
            return Some(format_key_name(mods, name));
        }
        let ch = char::from_u32(cp)?;
        let base_name = kitty_base_name(ch, cp);
        return Some(format_key_name(mods, &base_name));
    }

    let kitty = is_kitty_protocol_active();

    // 3) kitty: \x1b\r e \n são shift+enter
    if kitty && (data == "\x1b\r" || data == "\n") {
        return Some("shift+enter".to_string());
    }

    // 4) Legado
    for base in [
        "up", "down", "left", "right", "home", "end", "insert", "delete", "pageUp", "pageDown",
        "clear", "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12",
    ] {
        if legacy_plain_seqs(base).contains(&data) {
            return Some(base.to_string());
        }
        if legacy_arrow_modified_seqs(base, true).contains(&data) {
            return Some(format_key_name(MOD_SHIFT, base));
        }
        if legacy_arrow_modified_seqs(base, false).contains(&data) {
            return Some(format_key_name(MOD_CTRL, base));
        }
        if legacy_modified_seqs(base, true).iter().any(|s| data == *s) {
            return Some(format_key_name(MOD_SHIFT, base));
        }
        if legacy_modified_seqs(base, false).iter().any(|s| data == *s) {
            return Some(format_key_name(MOD_CTRL, base));
        }
    }
    // alt+setas legadas por letra
    match data {
        "\x1bb" => return Some("alt+left".to_string()),
        "\x1bf" => return Some("alt+right".to_string()),
        "\x1bp" => return Some("alt+up".to_string()),
        "\x1bn" => return Some("alt+down".to_string()),
        _ => {}
    }
    if !kitty && data == "\x1bB" {
        return Some("alt+left".to_string());
    }
    if !kitty && data == "\x1bF" {
        return Some("alt+right".to_string());
    }

    // 5) Singles crus
    match data {
        "\x1b" => return Some("escape".to_string()),
        "\x1c" => return Some("ctrl+\\".to_string()),
        "\x1d" => return Some("ctrl+]".to_string()),
        "\x1f" => return Some("ctrl+-".to_string()),
        "\x1b\x1b" => return Some("ctrl+alt+[".to_string()),
        "\x1b\x1c" => return Some("ctrl+alt+\\".to_string()),
        "\x1b\x1d" => return Some("ctrl+alt+]".to_string()),
        "\x1b\x1f" => return Some("ctrl+alt+-".to_string()),
        "\t" => return Some("tab".to_string()),
        "\r" => return Some("enter".to_string()),
        "\x1bOM" => return Some("enter".to_string()),
        "\x00" => return Some("ctrl+space".to_string()),
        " " => return Some("space".to_string()),
        "\x7f" => return Some("backspace".to_string()),
        "\x1b[Z" => return Some("shift+tab".to_string()),
        "\x1b\x7f" | "\x1b\x08" => return Some("alt+backspace".to_string()),
        _ => {}
    }
    if !kitty {
        if data == "\n" {
            return Some("enter".to_string());
        }
        if data == "\x1b\r" {
            return Some("alt+enter".to_string());
        }
        if data == "\x1b " {
            return Some("alt+space".to_string());
        }
    }
    if data == "\x08" {
        return Some(
            if windows_terminal_session() {
                "ctrl+backspace"
            } else {
                "backspace"
            }
            .to_string(),
        );
    }

    let bytes = data.as_bytes();
    if bytes.len() == 2 && bytes[0] == 0x1b && (1..=26).contains(&bytes[1]) {
        let letter = (b'a' + bytes[1] - 1) as char;
        // \t (9) e \r (13) já tratados acima como singles.
        if bytes[1] != 9 && bytes[1] != 13 {
            return Some(format!("ctrl+alt+{}", letter));
        }
    }
    if bytes.len() == 1 {
        let b = bytes[0];
        if (1..=26).contains(&b) {
            return Some(format!("ctrl+{}", (b'a' + b - 1) as char));
        }
        if (32..=126).contains(&b) {
            return Some((b as char).to_string());
        }
        return None;
    }
    // Caractere Unicode único digitável.
    let mut chars = data.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if (c as u32) >= 32 && c != '\u{7f}' {
            return Some(c.to_string());
        }
    }
    None
}

fn kitty_base_name(ch: char, cp: u32) -> String {
    match cp {
        27 => "escape".to_string(),
        13 => "enter".to_string(),
        9 => "tab".to_string(),
        127 => "backspace".to_string(),
        32 => "space".to_string(),
        _ => ch.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // O flag kitty é global (como no TS); testes que o leem/setam são serializados.
    static KITTY_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn parse_legacy() {
        let _g = KITTY_TEST_LOCK.lock().unwrap();
        set_kitty_protocol_active(false);
        assert_eq!(parse_key("\x1b").as_deref(), Some("escape"));
        assert_eq!(parse_key("\x03").as_deref(), Some("ctrl+c"));
        assert_eq!(parse_key("\r").as_deref(), Some("enter"));
        assert_eq!(parse_key("\x1b[Z").as_deref(), Some("shift+tab"));
        assert_eq!(parse_key("\x1b[A").as_deref(), Some("up"));
        assert_eq!(parse_key("\x1bb").as_deref(), Some("alt+left"));
        assert_eq!(parse_key("a").as_deref(), Some("a"));
        assert_eq!(parse_key("A").as_deref(), Some("A"));
    }

    #[test]
    fn matches_common() {
        let _g = KITTY_TEST_LOCK.lock().unwrap();
        set_kitty_protocol_active(false);
        assert!(matches_key("\x03", "ctrl+c"));
        assert!(matches_key("\x1b", "escape"));
        assert!(matches_key("\r", "enter"));
        assert!(matches_key("a", "a"));
        assert!(!matches_key("a", "b"));
        assert!(matches_key("\x17", "ctrl+w"));
        assert!(matches_key("\x7f", "backspace"));
        assert!(matches_key("\x1b\x7f", "alt+backspace"));
        assert!(matches_key("\x1b[5~", "pageUp"));
        assert!(matches_key("\x1bb", "alt+left"));
    }

    #[test]
    fn kitty_csi_u() {
        let _g = KITTY_TEST_LOCK.lock().unwrap();
        set_kitty_protocol_active(true);
        // shift+enter kitty: cp13 mod2 (wire) = shift
        assert_eq!(parse_key("\x1b[13;2u").as_deref(), Some("shift+enter"));
        assert!(matches_key("\x1b[13;2u", "shift+enter"));
        // Esc em kitty CSI-u (codepoint 27, sem modificadores)
        assert!(matches_key("\x1b[27u", "escape"));
        assert!(matches_key("\n", "shift+enter"));
        assert_eq!(decode_kitty_printable("\x1b[97u").as_deref(), Some("a"));
        assert_eq!(decode_kitty_printable("\x1b[97;5u"), None); // ctrl+a não é printable
        set_kitty_protocol_active(false);
    }

    #[test]
    fn release_detection() {
        // Evento release kitty: campo de evento ":3" antes do final.
        assert!(is_key_release("\x1b[97;1:3u"));
        assert!(is_key_release("\x1b[3;1:3~"));
        assert!(!is_key_release("\x1b[97;1:1u"));
        assert!(!is_key_release("\x1b[200~abc\x1b[201~"));
    }
}
