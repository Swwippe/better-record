//! Which words of a line are private.
//!
//! The rules prefer to find too much: what is found is only proposed.

use crate::{Area, Word};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Email,
    Phone,
    /// A payment card.
    Card,
    /// A bank account.
    Account,
    /// What follows "password:".
    Password,
    /// A key or a token of a service.
    Key,
}

/// Something private in one picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub kind: Kind,
    pub text: String,
    pub area: Area,
}

const PASSWORDS: [&str; 14] = [
    "password",
    "passwort",
    "kennwort",
    "passe",
    "mdp",
    "contraseña",
    "contrasena",
    "senha",
    "palavra-passe",
    "passwd",
    "pwd",
    "passcode",
    "secret",
    "pin",
];
/// How the keys of well-known services start.
const KEYS: [&str; 13] = [
    "sk-",
    "sk_",
    "pk_",
    "rk_",
    "ghp_",
    "gho_",
    "github_pat_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "AKIA",
    "AIza",
    "GOCSPX-",
];
/// A card's or an account's number is at most this many words.
const LONGEST: usize = 9;

/// What is private in a line.
pub fn find(line: &[Word]) -> Vec<Hit> {
    let mut hits = Vec::new();
    let mut i = 0;
    while i < line.len() {
        let found = password(line, i)
            .or_else(|| email(line, i))
            .or_else(|| number(line, i))
            .or_else(|| key(line, i));
        i = if let Some((kind, from, to)) = found {
            hits.push(Hit {
                kind,
                text: line[from..to]
                    .iter()
                    .map(|w| w.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
                area: line[from..to]
                    .iter()
                    .map(|w| w.area)
                    .reduce(Area::with)
                    .unwrap_or(line[from].area),
            });
            to
        } else {
            i + 1
        };
    }
    hits
}

type Found = Option<(Kind, usize, usize)>;

/// "Password: value", "pwd=value".
fn password(line: &[Word], i: usize) -> Found {
    let text = line[i].text.to_lowercase();
    let (label, rest) = text.split_once([':', '=']).unwrap_or((&text, ""));
    if !PASSWORDS.contains(&label.trim_matches(|c: char| !c.is_alphanumeric())) {
        return None;
    }
    let separated = text.len() > label.len();
    if rest.chars().count() >= 3 {
        return Some((Kind::Password, i, i + 1));
    }
    let next = i + 1;
    let alone = |w: &Word| matches!(w.text.as_str(), ":" | "=");
    let value = if separated {
        next
    } else if line.get(next).is_some_and(alone) {
        next + 1
    } else {
        return None;
    };
    let shown = |w: &Word| w.text.chars().filter(|c| c.is_alphanumeric()).count() >= 3;
    line.get(value)
        .filter(|w| shown(w))
        .map(|_| (Kind::Password, value, value + 1))
}

fn email(line: &[Word], i: usize) -> Found {
    // The text can be read in pieces: "jean @ mail . com".
    (i + 1..=line.len().min(i + 5)).find_map(|to| {
        // Pieces only go together around the signs of an address.
        let joined = line[i..to]
            .windows(2)
            .all(|pair| pair[0].text.ends_with(['@', '.', '_', '-']) || pair[1].text.starts_with(['@', '.', '_', '-']));
        let text: String = line[i..to].iter().map(|w| w.text.as_str()).collect();
        // A longer name may follow: "jean@mail" then ".com".
        let more = line
            .get(to)
            .is_some_and(|w| w.text.starts_with('.') && w.text.len() > 1);
        (joined && !more && is_email(&text)).then_some((Kind::Email, i, to))
    })
}

fn is_email(text: &str) -> bool {
    let Some((name, domain)) = text.split_once('@') else {
        return false;
    };
    let name = name
        .chars()
        .rev()
        .take_while(|c| c.is_alphanumeric() || "._%+-".contains(*c))
        .count();
    let domain: String = domain
        .chars()
        .take_while(|c| c.is_alphanumeric() || ".-".contains(*c))
        .collect();
    let end = domain.trim_end_matches('.').rsplit_once('.');
    name > 0
        && end.is_some_and(|(host, top)| !host.is_empty() && top.len() >= 2 && top.chars().all(char::is_alphabetic))
}

/// The longest number that starts with this word.
fn number(line: &[Word], i: usize) -> Found {
    (i + 1..=line.len().min(i + LONGEST)).rev().find_map(|to| {
        let text: String = line[i..to]
            .iter()
            .map(|w| w.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let kind = if is_account(&text) {
            Kind::Account
        } else if is_card(&text) {
            Kind::Card
        } else if is_phone(&text) {
            Kind::Phone
        } else {
            return None;
        };
        Some((kind, i, to))
    })
}

/// The digits of `text` if it has nothing else than `signs`.
fn digits(text: &str, signs: &str) -> Option<Vec<u32>> {
    let text = text.trim_matches([',', ';', ':', '.']);
    text.chars()
        .all(|c| c.is_ascii_digit() || signs.contains(c))
        .then(|| text.chars().filter_map(|c| c.to_digit(10)).collect())
}

/// 13 to 19 digits whose last one checks the others (Luhn).
fn is_card(text: &str) -> bool {
    let Some(digits) = digits(text, " -") else { return false };
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(i, d)| if i % 2 == 0 { *d } else { d * 2 / 10 + d * 2 % 10 })
        .sum();
    (13..=19).contains(&digits.len()) && digits[0] != 0 && sum.is_multiple_of(10)
}

/// An IBAN: its two check digits must fit.
fn is_account(text: &str) -> bool {
    let text: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    if !(15..=34).contains(&text.len())
        || !text.iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        || !text[..2].iter().all(char::is_ascii_uppercase)
        || !text[2..4].iter().all(char::is_ascii_digit)
    {
        return false;
    }
    let rest = text[4..]
        .iter()
        .chain(&text[..4])
        .filter_map(|c| c.to_digit(36))
        .fold(0, |rest, v| {
            if v < 10 {
                (rest * 10 + v) % 97
            } else {
                (rest * 100 + v) % 97
            }
        });
    rest == 1
}

/// "+33 6 12 34 56 78", "06 12 34 56 78", "(555) 123-4567".
fn is_phone(text: &str) -> bool {
    let text = text.trim();
    let Some(digits) = digits(text, " +-.()") else {
        return false;
    };
    let plus = text.matches('+').count();
    if plus > 0 {
        return plus == 1 && text.trim_start_matches('(').starts_with('+') && (8..=15).contains(&digits.len());
    }
    let grouped = text.chars().any(|c| !c.is_ascii_digit());
    let american = digits.len() == 10 && {
        let groups: Vec<usize> = text
            .split(|c: char| !c.is_ascii_digit())
            .filter(|g| !g.is_empty())
            .map(str::len)
            .collect();
        groups == [3, 3, 4]
    };
    // A plain number of 10 digits that starts with 0 is a phone's too.
    american
        || digits.first() == Some(&0)
            && digits.get(1) != Some(&0)
            && (digits.len() == 10 || grouped && digits.len() == 11)
}

/// Long, and with everything mixed: nobody writes like this.
fn key(line: &[Word], i: usize) -> Found {
    let text = line[i].text.rsplit(['=', ':', '"', '\'']).find(|t| !t.is_empty())?;
    let plain = text.chars().all(|c| c.is_ascii_alphanumeric() || "_-+".contains(c));
    let has = |test: fn(&char) -> bool| text.chars().any(|c| test(&c));
    let known = KEYS.iter().any(|k| text.starts_with(k)) && text.len() >= 16;
    let mixed =
        text.len() >= 24 && has(char::is_ascii_digit) && has(char::is_ascii_uppercase) && has(char::is_ascii_lowercase);
    (plain && (known || mixed)).then_some((Kind::Key, i, i + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(line: &str) -> Vec<(Kind, String)> {
        let words: Vec<Word> = line
            .split(' ')
            .enumerate()
            .map(|(i, text)| Word {
                text: text.into(),
                area: Area([i as f64 / 100.0, 0.0, (i + 1) as f64 / 100.0, 0.1]),
            })
            .collect();
        find(&words).into_iter().map(|h| (h.kind, h.text)).collect()
    }

    fn only(line: &str) -> Option<(Kind, String)> {
        let mut all = found(line);
        assert!(all.len() < 2, "{all:?}");
        all.pop()
    }

    #[test]
    fn private_text_is_found() {
        for (line, kind, text) in [
            ("From: jane.doe@example.com today", Kind::Email, "jane.doe@example.com"),
            (
                "<jane+news@mail.example.co.uk>,",
                Kind::Email,
                "<jane+news@mail.example.co.uk>,",
            ),
            ("write to jane @example .com", Kind::Email, "jane @example .com"),
            ("Tel. 06 12 34 56 78 (mobile)", Kind::Phone, "06 12 34 56 78"),
            ("+33 6 12 34 56 78", Kind::Phone, "+33 6 12 34 56 78"),
            ("Call (555) 123-4567 now", Kind::Phone, "(555) 123-4567"),
            ("0612345678", Kind::Phone, "0612345678"),
            ("Card 4242 4242 4242 4242 12/30", Kind::Card, "4242 4242 4242 4242"),
            (
                "GB82 WEST 1234 5698 7654 32 ok",
                Kind::Account,
                "GB82 WEST 1234 5698 7654 32",
            ),
            ("Password: hunter2", Kind::Password, "hunter2"),
            ("Mot de passe : Soleil-42", Kind::Password, "Soleil-42"),
            ("DB_HOST=a pwd=abc123", Kind::Password, "pwd=abc123"),
            ("key sk-abcdefghijklmnop1234", Kind::Key, "sk-abcdefghijklmnop1234"),
            (
                "TOKEN=aB3dE5fG7hJ9kL1mN3pQ5rS7",
                Kind::Key,
                "TOKEN=aB3dE5fG7hJ9kL1mN3pQ5rS7",
            ),
        ] {
            assert_eq!(only(line), Some((kind, text.to_owned())), "{line}");
        }
    }

    #[test]
    fn ordinary_text_is_left_alone() {
        for line in [
            "",
            "Meeting at 10:30 on 24.12.2026",
            "2026-12-24 10:30:00",
            "Total 1 234 567,89",
            "Version 0.1.1 build 20261224",
            "4242 4242 4242 4241",
            "Follow @betterrecord for news",
            "Forgot your password? Reset it",
            "Password: ••••••••",
            "3446c7d1f2a5b6c7d8e9f0a1b2c3d4e5f6a7b8c9",
            "https://example.com/some/long/path/Index2026",
            "handleRecordingFinishedAndOpenEditor",
            "192.168.1.20",
        ] {
            assert_eq!(found(line), [], "{line}");
        }
    }

    #[test]
    fn two_on_a_line_are_both_found() {
        let kinds: Vec<_> = found("a@b.com 06 12 34 56 78").into_iter().map(|h| h.0).collect();
        assert_eq!(kinds, [Kind::Email, Kind::Phone]);
    }
}
