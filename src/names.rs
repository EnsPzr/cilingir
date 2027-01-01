//! macOS (UTF-8, NFD/NFC karışık) ile NTFS (UTF-16) adları arasında dönüşüm.
use crate::ffi::*;
use unicode_normalization::UnicodeNormalization;

/// Windows'ta yasak karakterler, macOS'in SMB'de kullandığı özel alana eşlenir:
/// "a:b" Mac'te aynen görünür, Windows'ta da dosya açılabilir kalır.
const SFM: &[u8] = b"\"*:<>?\\|";

pub type Name = Vec<u16>;

fn to_sfm(c: u16) -> u16 {
    if c > 0 && c < 0x20 { return 0xF000 + c }
    match SFM.iter().position(|&s| s as u16 == c) { Some(p) => 0xF020 + p as u16, None => c }
}
pub fn from_sfm(c: u16) -> u16 {
    match c {
        0xF001..=0xF01F => c - 0xF000,
        0xF020..=0xF027 => SFM[(c - 0xF020) as usize] as u16,
        0xF028 => b' ' as u16,
        0xF029 => b'.' as u16,
        _ => c,
    }
}
pub fn escape(n: &[u16]) -> Name {
    let mut v: Name = n.iter().map(|&c| to_sfm(c)).collect();
    if let Some(l) = v.last_mut() {
        if *l == b' ' as u16 { *l = 0xF028 } else if *l == b'.' as u16 { *l = 0xF029 }
    }
    v
}

/// UTF-8 -> UTF-16; eşsiz vekiller 3 bayt olarak kabul edilir (WTF-8).
pub fn to16(s: &[u8]) -> Result<Name, i32> {
    if let Ok(s) = std::str::from_utf8(s) { return Ok(s.encode_utf16().collect()) }
    let (mut out, mut i) = (Name::new(), 0);
    while i < s.len() {
        if let [a @ 0xED, b @ 0xA0..=0xBF, c @ 0x80..=0xBF, ..] = s[i..] {
            out.push((a as u16 & 0xF) << 12 | (b as u16 & 0x3F) << 6 | (c as u16 & 0x3F));
            i += 3;
            continue;
        }
        let n = match s[i] { 0..=0x7F => 1, 0xC2..=0xDF => 2, 0xE0..=0xEF => 3, 0xF0..=0xF4 => 4, _ => return Err(libc::EILSEQ) };
        let ch = s.get(i..i + n).and_then(|b| std::str::from_utf8(b).ok()).ok_or(libc::EILSEQ)?;
        out.extend(ch.encode_utf16());
        i += n;
    }
    Ok(out)
}
pub fn to8(n: &[u16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(n.len() * 3);
    for r in char::decode_utf16(n.iter().copied()) {
        match r {
            Ok(c) => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
            Err(e) => { let c = e.unpaired_surrogate(); out.extend([0xE0 | (c >> 12) as u8, 0x80 | (c >> 6 & 63) as u8, 0x80 | (c & 63) as u8]) }
        }
    }
    out
}

fn norm(n: &[u16], composed: bool) -> Option<Name> {
    let s = String::from_utf16(n).ok()?;
    let v: Name = if composed { s.nfc().collect::<String>() } else { s.nfd().collect() }.encode_utf16().collect();
    Some(v)
}
pub fn nfc(n: &[u16]) -> Name { if n.iter().all(|&c| c < 0x80) { n.to_vec() } else { norm(n, true).unwrap_or_else(|| n.to_vec()) } }

fn parse(name: &[u8]) -> Result<Name, i32> {
    if name.is_empty() || name.contains(&b'/') || name.contains(&0) { return Err(libc::EINVAL) }
    to16(name)
}

/// Diskte denenecek biçimler: olduğu gibi, kaçışlı, NFC, NFD.
pub fn candidates(name: &[u8]) -> Result<Vec<Name>, i32> {
    let raw = parse(name)?;
    let mut forms = vec![raw.clone()];
    if raw.iter().any(|&c| c >= 0x80) { forms.extend([norm(&raw, true), norm(&raw, false)].into_iter().flatten()) }
    let mut out: Vec<Name> = Vec::new();
    for f in forms {
        let e = escape(&f);
        for c in [f, e] { if c.len() <= 255 && !out.contains(&c) { out.push(c) } }
    }
    if out.is_empty() { Err(libc::ENAMETOOLONG) } else { Ok(out) }
}

/// Yeni adlar Windows ile aynı biçimde (NFC) yazılır.
pub fn for_create(vol: *mut Vol, name: &[u8]) -> Result<Name, i32> {
    let n = escape(&nfc(&parse(name)?));
    if n.len() > 255 { return Err(libc::ENAMETOOLONG) }
    if unsafe { ny_forbidden(vol, n.as_ptr(), n.len() as i32) } != 0 { return Err(libc::EINVAL) }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sfm_gidis_donus() {
        for s in ["a:b?", "son.", "boşluk ", "normal", "\u{1}x", "a\\b|c"] {
            let u = to16(s.as_bytes()).unwrap();
            let back: Name = escape(&u).into_iter().map(from_sfm).collect();
            assert_eq!(back, u);
        }
    }
    #[test]
    fn wtf8() {
        let u = vec![0x61, 0xD800, 0x62, 0xD83D, 0xDE00];
        assert_eq!(to16(&to8(&u)).unwrap(), u);
        assert!(to16(b"\xff").is_err() && to16(b"\xe2\x82").is_err());
    }
    #[test]
    fn nfd_ayni_dosyayi_bulur() {
        let c = candidates("s\u{327}".as_bytes()).unwrap();
        assert!(c.contains(&vec![0x15F]));
    }
}
