//! Takes secrets out of what a driver says.
#![forbid(unsafe_code)]

use std::collections::HashSet;
use std::fmt;
use std::ops::Range;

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
    /// Encoders differ in what they escape, so the message is also searched with its escapes
    /// undone. Each of these views is indexed and each form of a secret read once, so that
    /// the work is the sum of their sizes and not the product.
    pub(crate) fn redact(&self, message: &str) -> Redacted {
        if message.len() > MESSAGE_LIMIT {
            return Redacted::Withheld(Reason::TooLong);
        }
        let forms: Vec<Vec<char>> = self.0.iter().flat_map(|secret| forms(secret)).collect();
        // One text is often put into another, as a URI into JSON. So up to two escapes are
        // undone, in every order.
        let mut views = vec![View::new(message)];
        let mut last = 0..1;
        for _ in 0..2 {
            for i in last.clone() {
                let undone = [views[i].undo(percent), views[i].undo(escape)];
                views.extend(undone.into_iter().flatten());
            }
            last = last.end..views.len();
        }
        // For each character of the message, whether it is part of a secret.
        let mut hidden = vec![false; message.chars().count()];
        for view in &views {
            if !view.hide(&forms, &mut hidden) {
                return Redacted::Withheld(Reason::ShortSecret);
            }
        }
        let mut out = String::with_capacity(message.len());
        let mut last = false;
        for (c, hidden) in message.chars().zip(hidden) {
            match (hidden, last) {
                (false, _) => out.push(c),
                (true, false) => out.push_str("***"),
                (true, true) => {}
            }
            last = hidden;
        }
        Redacted::Text(out)
    }
}

/// A message, or what it says when escapes are undone.
struct View {
    chars: Vec<char>,
    /// For each character, which ones of the message it comes from.
    places: Vec<Range<usize>>,
}

/// What an escape stands for.
enum Unit {
    Byte(u8),
    Char(char),
}

impl View {
    fn new(message: &str) -> Self {
        let chars: Vec<char> = message.chars().collect();
        let places = (0..chars.len()).map(|i| i..i + 1).collect();
        Self { chars, places }
    }

    /// The view with escapes undone, if it has any. `read` reads the one at the start of the
    /// characters, and says how long it is. Bytes that are not UTF-8 together are replaced.
    fn undo(&self, read: fn(&[char]) -> Option<(Unit, usize)>) -> Option<Self> {
        let mut bytes = Vec::with_capacity(self.chars.len());
        let mut places = Vec::with_capacity(self.chars.len());
        let mut any = false;
        let mut i = 0;
        while let Some(c) = self.chars.get(i) {
            let escape = read(&self.chars[i..]);
            any |= escape.is_some();
            let (unit, length) = escape.unwrap_or((Unit::Char(*c), 1));
            match unit {
                Unit::Byte(byte) => bytes.push(byte),
                Unit::Char(c) => bytes.extend(c.encode_utf8(&mut [0; 4]).bytes()),
            }
            places.resize(
                bytes.len(),
                self.places[i].start..self.places[i + length - 1].end,
            );
            i += length;
        }
        if !any {
            return None;
        }
        let mut view = Self {
            chars: Vec::with_capacity(bytes.len()),
            places: Vec::with_capacity(bytes.len()),
        };
        let mut at = 0;
        let mut add = |c, length: usize| {
            view.chars.push(c);
            view.places
                .push(places[at].start..places[at + length - 1].end);
            at += length;
        };
        for chunk in bytes.utf8_chunks() {
            chunk.valid().chars().for_each(|c| add(c, c.len_utf8()));
            if !chunk.invalid().is_empty() {
                add(char::REPLACEMENT_CHARACTER, chunk.invalid().len());
            }
        }
        Some(view)
    }

    /// Marks what the view has in common with a form. Gives `false` if it has a short one.
    fn hide(&self, forms: &[Vec<char>], hidden: &mut [bool]) -> bool {
        let chars: Vec<char> = self.chars.iter().map(|c| folded(*c)).collect();
        let mut short: HashSet<&[char]> = HashSet::new();
        for length in 1..RUN {
            short.extend(chars.windows(length));
        }
        let runs: HashSet<&[char]> = chars.windows(RUN).collect();
        let mut found: HashSet<&[char]> = HashSet::new();
        for form in forms {
            if form.len() >= RUN {
                found.extend(form.windows(RUN).filter_map(|run| runs.get(run)));
            } else if short.contains(form.as_slice()) {
                return false;
            }
        }
        for (i, run) in chars.windows(RUN).enumerate() {
            if found.contains(run) {
                hidden[self.places[i].start..self.places[i + RUN - 1].end].fill(true);
            }
        }
        true
    }
}

/// The number that these characters are, all of them digits of 16.
fn hex(digits: &[char]) -> Option<u32> {
    let digits = digits.iter().map(|c| c.to_digit(16));
    digits.reduce(|all, digit| all?.checked_mul(16)?.checked_add(digit?))?
}

/// Reads `%40`.
fn percent(chars: &[char]) -> Option<(Unit, usize)> {
    match chars {
        // Two digits of 16 are at most 255.
        ['%', high, low, ..] => Some((Unit::Byte(hex(&[*high, *low])? as u8), 3)),
        _ => None,
    }
}

/// Reads an escape of JSON, Rust, Go and similar languages.
fn escape(chars: &[char]) -> Option<(Unit, usize)> {
    let unit = |start: usize| match chars.get(start..start + 6)? {
        ['\\', 'u', digits @ ..] => hex(digits),
        _ => None,
    };
    let c = match chars {
        ['\\', 'x', high, low, ..] => {
            return Some((Unit::Byte(hex(&[*high, *low])? as u8), 4));
        }
        ['\\', 'u', '{', rest @ ..] => {
            let length = rest.iter().take(7).position(|c| *c == '}')?;
            let c = char::from_u32(hex(&rest[..length])?)?;
            return Some((Unit::Char(c), length + 4));
        }
        ['\\', 'u', ..] => {
            let first = unit(0)?;
            if let Some(c) = char::from_u32(first) {
                return Some((Unit::Char(c), 6));
            }
            // JSON writes characters above U+FFFF as two halves.
            let halves = [first as u16, unit(6)? as u16];
            let c = char::decode_utf16(halves).next()?.ok()?;
            return Some((Unit::Char(c), 12));
        }
        ['\\', 'U', digits @ ..] => {
            let c = char::from_u32(hex(digits.get(..8)?)?)?;
            return Some((Unit::Char(c), 10));
        }
        ['\\', 'n', ..] => '\n',
        ['\\', 'r', ..] => '\r',
        ['\\', 't', ..] => '\t',
        ['\\', 'a', ..] => '\x07',
        ['\\', 'b', ..] => '\x08',
        ['\\', 'v', ..] => '\x0b',
        ['\\', 'f', ..] => '\x0c',
        ['\\', c @ ('\\' | '"' | '\'' | '/'), ..] => *c,
        _ => return None,
    };
    Some((Unit::Char(c), 2))
}

/// The character as it is compared. In the query of a URL, `+` is a space.
fn folded(c: char) -> char {
    match c {
        '+' => ' ',
        c => c.to_ascii_lowercase(),
    }
}

/// How a driver may write a secret, each once and [`folded`]. Escapes in the message are
/// undone as well, but a message can be cut in the middle of one.
fn forms(secret: &str) -> Vec<Vec<char>> {
    let forms = [
        secret.to_owned(),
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
    let mut different: Vec<String> = Vec::new();
    for form in forms {
        if !different.contains(&form) {
            different.push(form);
        }
    }
    let folded = |form: &String| form.chars().map(folded).collect();
    different.iter().map(folded).collect()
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
    fn any_escapes() {
        for (secret, written) in [
            ("abc-def_ghi", "abc%2Ddef%5Fghi"),
            ("a&b<c>d", r"a\u0026b\u003cc\u003ed"),
            ("a b+c d", "a+b%2Bc+d"),
            ("http://x", r"http:\/\/x"),
            ("a\u{1f600}b\u{f6}", r"a\ud83d\ude00b\u00F6"),
            ("a\u{f6}'cd", r"a\xc3\xb6\'cd"),
            ("k=a&b=c", r"k=a\u0026b%3dc"),
            ("k=a&b=c", r"k%3Da%26b%3Dc"),
            ("ab&c", r"ab%5Cu0026c"),
            ("a@b@", "a%2540b%2540"),
            ("a\"b\"", r#"a\\\"b\\\""#),
            ("ab\u{1f600}c", r"ab\U0001F600c"),
            ("abc+def+ghi", "abc def ghi"),
            ("abc%20def%20ghi", "abc+def+ghi"),
            ("abc%20def%20ghi", "abc%2Bdef+ghi"),
            ("a+b%2Bc+d", "a b+c d"),
            ("a+b%2Bc+d", "a+b+c+d"),
        ] {
            assert_eq!(text(&[secret], &format!("is {written}!")), "is ***!");
        }
        assert_eq!(redact(&["a-c"], "is a%2Dc"), SHORT);
        assert_eq!(redact(&["a&c"], r"is a%5Cu0026c"), SHORT);
        assert_eq!(redact(&["a+c"], "is a c"), SHORT);
        // What is not a secret stays as it is.
        for message in [
            r"50% \d \u12 \u{zz} \ud83d x \",
            "a%2Db",
            "%",
            r"\U00110000 \U1",
            r"\u{110000}",
        ] {
            assert_eq!(text(&["secret"], message), message);
        }
        assert_eq!(text(&["%zz\\q9"], r"is %zz\q9 %FF"), "is *** %FF");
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
        // Not `%5C`, since a backslash could make an escape that the test cannot undo.
        prop_oneof![
            "[a-d@/%\" ]{0,12}",
            // No escapes but those that the test can undo itself.
            r"([a-zA-Zäöß:&]|\\c){1,8}",
            "(%[4-7][0-9ABDEF]|%F[EF]|[a-c\n\u{1}\u{7f}]){1,8}"
        ]
    }

    proptest! {
        /// However an encoder decides for each character.
        #[test]
        fn any_choice_of_escapes(
            chars in prop::collection::vec(
                (prop::char::any().prop_filter("not around it", |c| !"()".contains(*c)), 0..4_u8),
                4..20,
            ),
            percent in any::<bool>(),
        ) {
            let secret: String = chars.iter().map(|(c, _)| c).collect();
            // Then nothing is withheld, and nothing around the secret looks like a part of it.
            let forms = super::forms(&secret);
            let usable = |form: &Vec<char>| form.len() >= RUN && !form.iter().any(|c| "()".contains(*c));
            prop_assume!(forms.iter().all(usable));
            let mut written = String::new();
            for (c, how) in chars {
                if percent {
                    let bytes = c.to_string().into_bytes();
                    match how {
                        0 | 1 if c != '%' => written.push(c),
                        2 => written.extend(bytes.iter().map(|byte| format!("%{byte:02x}"))),
                        _ => written.extend(bytes.iter().map(|byte| format!("%{byte:02X}"))),
                    }
                } else {
                    match how {
                        0 | 1 if c != '\\' => written.push(c),
                        2 => written.extend(c.escape_unicode()),
                        _ => {
                            let units = c.encode_utf16(&mut [0; 2]).to_vec();
                            written.extend(units.iter().map(|unit| format!("\\u{unit:04x}")));
                        }
                    }
                }
            }
            prop_assert_eq!(text(&[&secret], &format!("({written})")), "(***)");
        }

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
                    let decoded = |text: &str| forms_again(text).pop().unwrap();
                    // `\u{0}` stands for an escaped backslash meanwhile.
                    let unquoted = |text: &str| {
                        text.replace(r"\\", "\0")
                            .replace("\\\"", "\"")
                            .replace(r"\n", "\n")
                            .replace(r"\u{1}", "\u{1}")
                            .replace(r"\u{7f}", "\u{7f}")
                            .replace('\0', r"\")
                    };
                    let mut views = vec![message.to_ascii_lowercase()];
                    for _ in 0..2 {
                        let more = views.iter().flat_map(|view| [decoded(view), unquoted(view)]);
                        let more: Vec<String> = more.map(|view| view.to_ascii_lowercase()).collect();
                        views.extend(more);
                    }
                    let short = |form: &&String| (1..4).contains(&form.chars().count());
                    let mut short = forms.iter().filter(short);
                    prop_assert!(short.any(|form| views.iter().any(|view| view.contains(form))));
                }
            }
        }
    }
}
