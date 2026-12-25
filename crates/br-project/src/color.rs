use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// sRGB color with straight alpha, serialized as `#RRGGBB` or `#RRGGBBAA`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: u8::MAX }
    }
}

impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02X}{:02X}{:02X}", self.r, self.g, self.b)?;
        if self.a != u8::MAX {
            write!(f, "{:02X}", self.a)?;
        }
        Ok(())
    }
}

impl FromStr for Color {
    type Err = InvalidColor;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let invalid = || InvalidColor(s.to_owned());
        let hex = s.strip_prefix('#').ok_or_else(invalid)?;
        if !(hex.len() == 6 || hex.len() == 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid());
        }
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|_| invalid());
        Ok(Self {
            r: byte(0)?,
            g: byte(2)?,
            b: byte(4)?,
            a: if hex.len() == 8 { byte(6)? } else { u8::MAX },
        })
    }
}

impl TryFrom<String> for Color {
    type Error = InvalidColor;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        s.parse()
    }
}

impl From<Color> for String {
    fn from(c: Color) -> Self {
        c.to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid color {0:?} (expected #RRGGBB or #RRGGBBAA)")]
pub struct InvalidColor(pub String);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_format() {
        assert_eq!("#1A73E8".parse(), Ok(Color::rgb(0x1A, 0x73, 0xE8)));
        assert_eq!("#1a73e880".parse::<Color>().unwrap().a, 0x80);
        assert_eq!(Color::rgb(0, 0, 0).to_string(), "#000000");
        assert_eq!(
            Color {
                a: 0x80,
                ..Color::rgb(255, 0, 0)
            }
            .to_string(),
            "#FF000080"
        );
        for bad in [
            "1A73E8",
            "#1A73E",
            "#1A73E8F",
            "#GGGGGG",
            "#1A73E8800",
            "#+1A73E8",
            "#１２３４５６",
        ] {
            assert!(bad.parse::<Color>().is_err(), "{bad:?} accepted");
        }
    }
}
