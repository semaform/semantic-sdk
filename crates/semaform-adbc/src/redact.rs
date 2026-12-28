//! Takes secrets out of what a driver says.
#![forbid(unsafe_code)]

use std::collections::HashSet;
use std::fmt;

/// The most bytes of a message that are searched and shown. It does not bound memory, since
/// ADBC has already copied the message and its details by then.
pub(crate) const MESSAGE_LIMIT: usize = 64 << 10;

/// How many characters in a row a message may have in common with a secret, plus one.
const RUN: usize = 4;

/// The texts that must not be in a message.
pub(crate) struct Secrets(Vec<String>);

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Redacted {
    /// The message with every part of a secret replaced.
    Text(String),
    /// The message must not be shown.
    Withheld(Reason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reason {
    /// It has a secret that is too short to replace it sensibly.
    ShortSecret,
    /// It is longer than [`MESSAGE_LIMIT`].
    TooLong,
}

impl fmt::Debug for Secrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Secrets({})", self.0.len())
    }
}

impl Secrets {
    pub(crate) fn new(values: impl IntoIterator<Item = String>) -> Self {
        Self(values.into_iter().collect())
    }

    /// Takes the secrets out of a message.
    ///
    /// The message is indexed and each form of a secret read once, so that the work is
    /// the sum of their sizes and not the product.
    pub(crate) fn redact(&self, message: &str) -> Redacted {
        if message.len() > MESSAGE_LIMIT {
            return Redacted::Withheld(Reason::TooLong);
        }
        let folded: Vec<char> = message.chars().map(|c| c.to_ascii_lowercase()).collect();
        let mut short: HashSet<&[char]> = HashSet::new();
        for length in 1..RUN {
            short.extend(folded.windows(length));
        }
        let runs: HashSet<&[char]> = folded.windows(RUN).collect();

        let mut found: HashSet<&[char]> = HashSet::new();
        for secret in &self.0 {
            for form in forms(secret) {
                let form: Vec<char> = form.chars().map(|c| c.to_ascii_lowercase()).collect();
                if form.len() >= RUN {
                    found.extend(form.windows(RUN).filter_map(|run| runs.get(run)));
                } else if short.contains(form.as_slice()) {
                    return Redacted::Withheld(Reason::ShortSecret);
                }
            }
        }

        let mut out = String::with_capacity(message.len());
        // Characters before this one are part of a secret.
        let mut hidden_to = 0;
        for (i, c) in message.chars().enumerate() {
            if folded
                .get(i..i + RUN)
                .is_some_and(|run| found.contains(run))
            {
                if hidden_to < i || i == 0 {
                    out.push_str("***");
                }
                hidden_to = i + RUN;
            }
            if i >= hidden_to {
                out.push(c);
            }
        }
        Redacted::Text(out)
    }
}

/// How a driver may write a secret, each once. Upper and lower case do not matter.
fn forms(secret: &str) -> Vec<String> {
    let mut forms = vec![secret.to_owned()];
    let others = [
        encoded(secret),
        decoded(secret),
        // JSON may leave some control characters as they are. Then as in Rust, in JSON, and
        // twice as in Go.
        quoted(secret, String::from),
        quoted(secret, |c| c.escape_unicode().to_string()),
        quoted(secret, |c| format!("\\u{:04x}", u32::from(c))),
        quoted(secret, |c| format!("\\x{:02x}", u32::from(c))),
        quoted(secret, |c| match c {
            '\x07' => "\\a".to_owned(),
            '\x08' => "\\b".to_owned(),
            '\x0b' => "\\v".to_owned(),
            '\x0c' => "\\f".to_owned(),
            c => format!("\\x{:02x}", u32::from(c)),
        }),
    ];
    for form in others {
        if !forms.contains(&form) {
            forms.push(form);
        }
    }
    forms
}

/// The text with every byte percent-encoded that can be.
fn encoded(secret: &str) -> String {
    let mut out = String::with_capacity(secret.len());
    for byte in secret.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push('%');
            for digit in [byte >> 4, byte & 15] {
                out.extend(char::from_digit(digit.into(), 16));
            }
        }
    }
    out
}

/// The text without percent-encoding. Bytes that are not UTF-8 are replaced.
fn decoded(secret: &str) -> String {
    let bytes = secret.as_bytes();
    let digit = |i: usize| bytes.get(i).and_then(|b| char::from(*b).to_digit(16));
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(byte) = bytes.get(i) {
        match (byte, digit(i + 1), digit(i + 2)) {
            (b'%', Some(high), Some(low)) => {
                // Two digits of 16 are at most 255.
                out.push((high * 16 + low) as u8);
                i += 3;
            }
            _ => {
                out.push(*byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The text as in a quoted string. `control` writes the rarer control characters.
fn quoted(secret: &str, control: fn(char) -> String) -> String {
    let mut out = String::with_capacity(secret.len());
    for c in secret.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&control(c)),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use proptest::prelude::*;

    use super::*;

    fn redact(secrets: &[&str], message: &str) -> Redacted {
        Secrets::new(secrets.iter().map(|secret| (*secret).to_owned())).redact(message)
    }

    fn text(secrets: &[&str], message: &str) -> String {
        match redact(secrets, message) {
            Redacted::Text(text) => text,
            Redacted::Withheld(reason) => panic!("{message} is withheld: {reason:?}"),
        }
    }

    const SHORT: Redacted = Redacted::Withheld(Reason::ShortSecret);

    #[test]
    fn forms() {
        for written in [
            "p@ss/wörd\"1",
            "p%40ss%2Fw%C3%B6rd%221",
            "p%40ss%2fw%c3%b6rd%221",
            "p@ss/wörd\\\"1",
            "P@SS/WöRD\"1",
        ] {
            let message = format!("failed: {written}.");
            assert_eq!(text(&["p@ss/wörd\"1"], &message), "failed: ***.");
        }
        assert_eq!(text(&["p%40ssword"], "failed: p@ssword."), "failed: ***.");
    }

    #[test]
    fn parts_of_a_secret() {
        assert_eq!(text(&["abcdefgh"], "x cdef y"), "x *** y");
        assert_eq!(text(&["abcdefgh"], "x cde y"), "x cde y");
    }

    #[test]
    fn short_forms_withhold() {
        assert_eq!(redact(&["%41%42%43"], "password ABC"), SHORT);
        assert_eq!(redact(&["ab"], "password ab"), SHORT);
        assert_eq!(redact(&["x"], "password X"), SHORT);
        assert_eq!(text(&["ab"], "a b"), "a b");
        assert_eq!(redact(&["ÄÖÜ"], "password ÄÖÜ"), SHORT);
        assert_eq!(text(&["ÄÖÜß"], "password ÄÖÜß"), "password ***");
    }

    #[test]
    fn odd_forms() {
        assert_eq!(text(&[""], "all fine"), "all fine");
        assert_eq!(text(&["%FF%FEabcd"], "is abcd"), "is ***");
        for secret in ["%", "%4", "%zz", "%C3", "%4ö", "ö%"] {
            assert_eq!(text(&[secret], "fine"), "fine");
        }
        assert_eq!(text(&["line1\nline2"], r"got line1\nline2"), "got ***");
        assert_eq!(text(&["a\n\u{7f}b"], "is a\\n\u{7f}b!"), "is ***!");
        assert_eq!(text(&["%FF%FEab"], "is \u{fffd}\u{fffd}ab"), "is ***");
        for written in [
            r"ab\u{8}cd",
            r"ab\u0008cd",
            r"ab\bcd",
            r"ab\x08cd",
            "ab\u{8}cd",
        ] {
            assert_eq!(text(&["ab\u{8}cd"], &format!("is {written}!")), "is ***!");
        }
    }

    #[test]
    fn overlaps() {
        assert_eq!(text(&["abcdef", "defghi"], "(abcdefghi)"), "(***)");
        assert_eq!(text(&["aaaa"], "(aaaaaa)"), "(***)");
        assert_eq!(text(&["***x"], "a ***x b"), "a *** b");
        assert_eq!(text(&["abcd"], "abcd abcd"), "*** ***");
    }

    #[test]
    fn a_password_inside_a_uri() {
        let message = "invalid password: abc";
        let uri = "example://user:abc@warehouse.example.com";
        assert_eq!(text(&[uri], message), message);
        assert_eq!(redact(&["abc", uri], message), SHORT);
        let (message, uri) = (message.replace("abc", "abcd"), uri.replace("abc", "abcd"));
        assert_eq!(text(&[&uri], &message), "invalid password: ***");
        assert_eq!(text(&["abcd", &uri], &message), "invalid password: ***");
    }

    #[test]
    fn a_long_message_is_withheld() {
        assert_eq!(text(&["secret"], &"x".repeat(65_536)).len(), 65_536);
        let long = redact(&["secret"], &"x".repeat(65_537));
        assert_eq!(long, Redacted::Withheld(Reason::TooLong));
    }

    #[test]
    fn work_does_not_multiply() {
        // A simple generator is enough to have few repetitions.
        let mut state = 1_u32;
        let mut random = |length: usize| -> String {
            let mut next = || {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                char::from(b'a' + (state >> 24) as u8 % 26)
            };
            (0..length).map(|_| next()).collect()
        };
        let start = Instant::now();
        let (message, secret) = (random(64 << 10), random(1 << 20));
        text(&[&secret], &message);
        assert_eq!(text(&[&"a".repeat(1 << 20)], &"a".repeat(64 << 10)), "***");
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "{:?}",
            start.elapsed()
        );
    }

    #[test]
    fn debug_shows_no_secret() {
        let secrets = Secrets::new(["SENTINEL".to_owned()]);
        assert_eq!(format!("{secrets:?}"), "Secrets(1)");
    }

    /// The forms, made in another way than in the code that is tested.
    fn forms_again(secret: &str) -> Vec<String> {
        let encoded = secret.bytes().map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        });
        let quoted = format!("{secret:?}").replace("\\'", "'");
        let bytes = secret.as_bytes();
        let mut decoded = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            let hex = secret.get(i + 1..i + 3).filter(|_| bytes[i] == b'%');
            match hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                Some(byte) => {
                    decoded.push(byte);
                    i += 3;
                }
                None => {
                    decoded.push(bytes[i]);
                    i += 1;
                }
            }
        }
        vec![
            secret.to_owned(),
            encoded.collect(),
            quoted[1..quoted.len() - 1].to_owned(),
            secret
                .replace('\\', r"\\")
                .replace('"', "\\\"")
                .replace('\n', r"\n"),
            String::from_utf8_lossy(&decoded).into_owned(),
        ]
    }

    fn secret() -> impl Strategy<Value = String> {
        prop_oneof![
            "[a-d@/%\" ]{0,12}",
            "[a-zA-Zäöß:&\\\\]{1,8}",
            "(%[4-7][0-9A-F]|%F[EF]|[a-c\n\u{1}\u{7f}]){1,8}"
        ]
    }

    proptest! {
        #[test]
        fn nothing_longer_than_three_is_left(
            secrets in prop::collection::vec(secret(), 1..4),
            pieces in prop::collection::vec((0..4_usize, 0..5_usize, "[a-e ]{0,6}"), 0..8),
            upper in any::<bool>(),
        ) {
            let mut message = String::new();
            for (which, form, other) in pieces {
                if let Some(secret) = secrets.get(which) {
                    message.push_str(&forms_again(secret)[form]);
                }
                message.push_str(&other);
            }
            if upper {
                message.make_ascii_uppercase();
            }
            let forms: Vec<String> = secrets
                .iter()
                .flat_map(|secret| forms_again(secret))
                .map(|form| form.to_ascii_lowercase())
                .collect();
            match redact(&secrets.iter().map(String::as_str).collect::<Vec<_>>(), &message) {
                Redacted::Text(text) => {
                    for piece in text.to_ascii_lowercase().split("***") {
                        let piece: Vec<char> = piece.chars().collect();
                        for run in piece.windows(4) {
                            let run: String = run.iter().collect();
                            prop_assert!(!forms.iter().any(|form| form.contains(&run)));
                        }
                    }
                }
                Redacted::Withheld(_) => {
                    let message = message.to_ascii_lowercase();
                    let short = |form: &String| (1..4).contains(&form.chars().count());
                    prop_assert!(forms.iter().any(|form| short(form) && message.contains(form)));
                }
            }
        }
    }
}
