//! Character-at-a-time conversion for the registry's character-set service.
//! Each operation is atomic at one character so a short output buffer never consumes input.

use crate::{abi::generated as g, mem::Mem};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Charset {
    Utf8 = 1,
    Utf16Le,
    Utf16Be,
    Ucs2Le,
    Ucs2Be,
    Utf32Le,
    Utf32Be,
    Sjis,
    Sjis16Le,
    Sjis16Be,
}

impl Charset {
    pub fn parse(name: &str) -> Option<Self> {
        let name = name.trim().to_ascii_lowercase().replace('_', "-");
        Some(match name.as_str() {
            "utf-8" | "utf8" => Self::Utf8,
            "utf-16le" | "utf-16host" => Self::Utf16Le,
            "utf-16" | "utf-16be" => Self::Utf16Be,
            "ucs-2le" | "ucs-2host" => Self::Ucs2Le,
            "ucs-2" | "ucs-2be" => Self::Ucs2Be,
            "utf-32le" | "utf-32host" => Self::Utf32Le,
            "utf-32" | "utf-32be" => Self::Utf32Be,
            "shift-jis" | "shift-jis-8" | "sjis" => Self::Sjis,
            "shift-jis-16le" | "shift-jis-16host" => Self::Sjis16Le,
            "shift-jis-16be" => Self::Sjis16Be,
            _ => return None,
        })
    }

    pub fn from_id(id: u32) -> Option<Self> {
        Some(match id {
            1 => Self::Utf8,
            2 => Self::Utf16Le,
            3 => Self::Utf16Be,
            4 => Self::Ucs2Le,
            5 => Self::Ucs2Be,
            6 => Self::Utf32Le,
            7 => Self::Utf32Be,
            8 => Self::Sjis,
            9 => Self::Sjis16Le,
            10 => Self::Sjis16Be,
            _ => return None,
        })
    }

    pub fn decode(self, mem: &Mem, at: u32, size: u32) -> Result<(u32, u32), u32> {
        let read = |n: usize| -> Result<Vec<u8>, u32> {
            if size < n as u32 {
                return Err(g::AEE_EINCOMPLETEITEM);
            }
            at.checked_add(n as u32 - 1).ok_or(g::AEE_EBADPARM)?;
            mem.read_bytes(at, n).map_err(|_| g::AEE_EBADPARM)
        };
        match self {
            Self::Utf8 => {
                let first = read(1)?[0];
                let n = match first {
                    0..=0x7f => 1,
                    0xc2..=0xdf => 2,
                    0xe0..=0xef => 3,
                    0xf0..=0xf7 => 4,
                    _ => return Err(g::AEE_EBADITEM),
                };
                let bytes = read(n)?;
                let mut point = u32::from(first & (0x7f >> n));
                if n == 1 {
                    point = u32::from(first);
                }
                for byte in &bytes[1..] {
                    if byte & 0xc0 != 0x80 {
                        return Err(g::AEE_EBADITEM);
                    }
                    point = (point << 6) | u32::from(byte & 0x3f);
                }
                if (n == 2 && point < 0x80)
                    || (n == 3 && point < 0x800)
                    || (n == 4 && point < 0x10000)
                {
                    return Err(g::AEE_EBADITEM);
                }
                Ok((point, n as u32))
            }
            Self::Utf16Le | Self::Utf16Be | Self::Ucs2Le | Self::Ucs2Be => {
                let le = matches!(self, Self::Utf16Le | Self::Ucs2Le);
                let word = |b: &[u8]| {
                    if le {
                        u16::from_le_bytes([b[0], b[1]])
                    } else {
                        u16::from_be_bytes([b[0], b[1]])
                    }
                };
                let hi = word(&read(2)?);
                if matches!(self, Self::Utf16Le | Self::Utf16Be)
                    && (0xd800..=0xdbff).contains(&hi)
                    && size >= 4
                {
                    let bytes = read(4)?;
                    let lo = word(&bytes[2..]);
                    if (0xdc00..=0xdfff).contains(&lo) {
                        return Ok((
                            0x10000 + ((u32::from(hi) - 0xd800) << 10) + u32::from(lo) - 0xdc00,
                            4,
                        ));
                    }
                }
                // Raw surrogate codepoints and BOMs survive Unicode-to-Unicode conversion.
                Ok((u32::from(hi), 2))
            }
            Self::Utf32Le | Self::Utf32Be => {
                let b = read(4)?;
                let word = [b[0], b[1], b[2], b[3]];
                Ok((
                    if self == Self::Utf32Le {
                        u32::from_le_bytes(word)
                    } else {
                        u32::from_be_bytes(word)
                    },
                    4,
                ))
            }
            Self::Sjis | Self::Sjis16Le | Self::Sjis16Be => {
                let (bytes, consumed) = if self == Self::Sjis {
                    let first = read(1)?[0];
                    let n = if matches!(first, 0x81..=0x9f | 0xe0..=0xfc) {
                        2
                    } else {
                        1
                    };
                    (read(n)?, n as u32)
                } else {
                    let b = read(2)?;
                    let w = if self == Self::Sjis16Le {
                        u16::from_le_bytes([b[0], b[1]])
                    } else {
                        u16::from_be_bytes([b[0], b[1]])
                    };
                    (
                        if w <= 255 {
                            vec![w as u8]
                        } else {
                            vec![(w >> 8) as u8, w as u8]
                        },
                        2,
                    )
                };
                let point = sjis_decode(&bytes).ok_or(g::AEE_EBADITEM)?;
                Ok((point, consumed))
            }
        }
    }

    pub fn encode(self, point: u32) -> Option<Vec<u8>> {
        Some(match self {
            Self::Utf8 => match point {
                0..=0x7f => vec![point as u8],
                0x80..=0x7ff => vec![0xc0 | (point >> 6) as u8, 0x80 | (point & 63) as u8],
                0x800..=0xffff => vec![
                    0xe0 | (point >> 12) as u8,
                    0x80 | ((point >> 6) & 63) as u8,
                    0x80 | (point & 63) as u8,
                ],
                0x10000..=0x1fffff => vec![
                    0xf0 | (point >> 18) as u8,
                    0x80 | ((point >> 12) & 63) as u8,
                    0x80 | ((point >> 6) & 63) as u8,
                    0x80 | (point & 63) as u8,
                ],
                _ => return None,
            },
            Self::Utf16Le | Self::Utf16Be | Self::Ucs2Le | Self::Ucs2Be => {
                let le = matches!(self, Self::Utf16Le | Self::Ucs2Le);
                let words = if point <= 0xffff {
                    vec![point as u16]
                } else if point <= 0x10ffff && matches!(self, Self::Utf16Le | Self::Utf16Be) {
                    vec![
                        0xd800 | ((point - 0x10000) >> 10) as u16,
                        0xdc00 | ((point - 0x10000) & 1023) as u16,
                    ]
                } else {
                    return None;
                };
                words
                    .into_iter()
                    .flat_map(|w| if le { w.to_le_bytes() } else { w.to_be_bytes() })
                    .collect()
            }
            Self::Utf32Le => point.to_le_bytes().to_vec(),
            Self::Utf32Be => point.to_be_bytes().to_vec(),
            Self::Sjis | Self::Sjis16Le | Self::Sjis16Be => {
                let bytes = sjis_encode(point)?;
                if self == Self::Sjis {
                    bytes
                } else {
                    let w = if bytes.len() == 1 {
                        u16::from(bytes[0])
                    } else {
                        u16::from_be_bytes([bytes[0], bytes[1]])
                    };
                    if self == Self::Sjis16Le {
                        w.to_le_bytes().to_vec()
                    } else {
                        w.to_be_bytes().to_vec()
                    }
                }
            }
        })
    }
}

// The SDK specifies the original Unicode Shift-JIS table, not the Windows extensions.
// Keep the common JIS table in the codec and correct its compatibility mappings here.
fn sjis_decode(bytes: &[u8]) -> Option<u32> {
    if bytes.len() == 1 {
        return match bytes[0] {
            0x5c => Some(0xa5),
            0x7e => Some(0x203e),
            0..=0x7f => Some(u32::from(bytes[0])),
            0xa1..=0xdf => Some(0xff61 + u32::from(bytes[0] - 0xa1)),
            _ => None,
        };
    }
    if bytes.len() != 2 {
        return None;
    }
    let code = u16::from_be_bytes([bytes[0], bytes[1]]);
    if !matches!(bytes[0],0x81..=0x84 | 0x88..=0x9f | 0xe0..=0xea) || code > 0xeaa4 {
        return None;
    }
    let special = match code {
        0x815f => Some(0x005c),
        0x8160 => Some(0x301c),
        0x8161 => Some(0x2016),
        0x817c => Some(0x2212),
        0x8191 => Some(0x00a2),
        0x8192 => Some(0x00a3),
        0x81ca => Some(0x00ac),
        _ => None,
    };
    if special.is_some() {
        return special;
    }
    let decoded =
        encoding_rs::SHIFT_JIS.decode_without_bom_handling_and_without_replacement(bytes)?;
    let mut chars = decoded.chars();
    let point = chars.next()? as u32;
    if chars.next().is_some() {
        None
    } else {
        Some(point)
    }
}

fn sjis_encode(point: u32) -> Option<Vec<u8>> {
    let special: Option<u16> = match point {
        0xa5 => Some(0x5c),
        0x203e => Some(0x7e),
        0x005c => Some(0x815f),
        0x301c => Some(0x8160),
        0x2016 => Some(0x8161),
        0x2212 => Some(0x817c),
        0x00a2 => Some(0x8191),
        0x00a3 => Some(0x8192),
        0x00ac => Some(0x81ca),
        _ => None,
    };
    let bytes = if let Some(code) = special {
        if code < 256 {
            vec![code as u8]
        } else {
            code.to_be_bytes().to_vec()
        }
    } else {
        let text = char::from_u32(point)?.to_string();
        let (bytes, _, errors) = encoding_rs::SHIFT_JIS.encode(&text);
        if errors {
            return None;
        }
        bytes.into_owned()
    };
    if sjis_decode(&bytes) == Some(point) {
        Some(bytes)
    } else {
        None
    }
}
