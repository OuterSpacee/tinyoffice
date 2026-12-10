//! Windows-1252 (PDF WinAnsiEncoding) code page, used by CHAR/CODE and by the
//! PDF standard fonts.

#[rustfmt::skip] // sixteen codes per row: 0x80 to 0x8F, then 0x90 to 0x9F
const HIGH: [u16; 32] = [
    0x20AC, 0, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0, 0x017D, 0,
    0, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0, 0x017E, 0x0178,
];

/// Code point for a Windows-1252 byte.
pub fn to_char(b: u8) -> Option<char> {
    if (0x80..0xA0).contains(&b) {
        let u = HIGH[(b - 0x80) as usize];
        if u == 0 {
            None
        } else {
            char::from_u32(u as u32)
        }
    } else {
        Some(b as char)
    }
}

/// Windows-1252 byte for a character, if it has one.
pub fn from_char(c: char) -> Option<u8> {
    let u = c as u32;
    if u < 0x80 || (0xA0..=0xFF).contains(&u) {
        return Some(u as u8);
    }
    HIGH.iter().position(|&h| h as u32 == u && h != 0).map(|i| 0x80 + i as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping() {
        assert_eq!(from_char('€'), Some(0x80));
        assert_eq!(to_char(0x80), Some('€'));
        assert_eq!(from_char('é'), Some(0xE9));
        assert_eq!(from_char('Ж'), None);
        for b in 0u8..=255 {
            if let Some(c) = to_char(b) {
                assert_eq!(from_char(c), Some(b));
            }
        }
    }
}
