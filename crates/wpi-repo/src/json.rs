//! JSON as `System.Text.Json` of .NET reads and writes it.
//!
//! The answers of the shared profile service are read by the C# app with
//! that library, and the reports are written with it. What it accepts and
//! what it refuses decides whether a lookup gives a profile, so the reader
//! here follows it: the strict grammar of JSON without comments or trailing
//! commas, at most 64 levels of nesting, and texts that are only checked for
//! valid characters when they are used.

use crate::{Error, Result};

/// How deep arrays and objects can be nested.
const MAX_DEPTH: usize = 64;

/// The text between the quotes of a JSON string, as it is written. Escapes
/// are not resolved, and the bytes are not checked to be UTF-8.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RawString<'a>(&'a [u8]);

impl RawString<'_> {
    /// Whether the string is written with an escape.
    pub(crate) fn has_escapes(&self) -> bool {
        self.0.contains(&b'\\')
    }

    /// The text that the string stands for. `None` when the bytes are not
    /// UTF-8, or when an escape is half of a surrogate pair: .NET cannot
    /// make a string of either.
    pub(crate) fn decode(&self) -> Option<String> {
        let mut bytes = Vec::with_capacity(self.0.len());
        let mut rest = self.0;
        while let Some((&first, after)) = rest.split_first() {
            if first != b'\\' {
                bytes.push(first);
                rest = after;
                continue;
            }
            let (&escape, after) = after.split_first()?;
            rest = after;
            let character = match escape {
                b'"' => '"',
                b'\\' => '\\',
                b'/' => '/',
                b'b' => '\u{8}',
                b'f' => '\u{C}',
                b'n' => '\n',
                b'r' => '\r',
                b't' => '\t',
                b'u' => {
                    let unit = hex4(rest)?;
                    rest = &rest[4..];
                    match unit {
                        0xD800..=0xDBFF => {
                            let low = rest
                                .strip_prefix(b"\\u")
                                .and_then(hex4)
                                .filter(|low| (0xDC00..=0xDFFF).contains(low))?;
                            rest = &rest[6..];
                            let scalar = 0x10000
                                + ((u32::from(unit) - 0xD800) << 10)
                                + (u32::from(low) - 0xDC00);
                            char::from_u32(scalar)?
                        }
                        0xDC00..=0xDFFF => return None,
                        _ => char::from_u32(u32::from(unit))?,
                    }
                }
                _ => return None,
            };
            bytes.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes());
        }
        String::from_utf8(bytes).ok()
    }
}

fn hex4(bytes: &[u8]) -> Option<u16> {
    let digits = bytes.get(..4)?;
    if !digits.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    u16::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()
}

/// A member of a JSON object.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Member<'a> {
    /// The name.
    pub(crate) name: RawString<'a>,
    /// The value.
    pub(crate) value: Json<'a>,
    /// The value as it is written.
    pub(crate) raw: &'a [u8],
}

/// A JSON value.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Json<'a> {
    /// `null`.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A number, as it is written.
    Number(&'a str),
    /// A string.
    String(RawString<'a>),
    /// An array.
    Array(Vec<Json<'a>>),
    /// An object, with its members in the order they are written. A name
    /// can be there more than once.
    Object(Vec<Member<'a>>),
}

impl<'a> Json<'a> {
    /// Reads a JSON text. A byte order mark of UTF-8 at the start is passed
    /// over.
    pub(crate) fn parse(bytes: &'a [u8]) -> Result<Self> {
        let start = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
            3
        } else {
            0
        };
        let mut parser = Parser {
            bytes,
            position: start,
        };
        parser.skip_space();
        if parser.position == bytes.len() {
            return Err(parser.error("the text holds no JSON value"));
        }
        let value = parser.value(0)?;
        parser.skip_space();
        if parser.position != bytes.len() {
            return Err(parser.error("there is something after the JSON value"));
        }
        Ok(value)
    }

    /// The number as .NET reads a 64-bit integer: from a number that is
    /// written without fraction and exponent, or from a string that holds an
    /// optional sign and digits and nothing else. `None` for everything
    /// else, and for a number that does not fit.
    pub(crate) fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Number(literal) => literal.parse().ok(),
            Self::String(raw) => {
                let text = raw.decode()?;
                let digits = text.strip_prefix(['+', '-']).unwrap_or(&text);
                if digits.is_empty() || !digits.bytes().all(|digit| digit.is_ascii_digit()) {
                    return None;
                }
                text.parse().ok()
            }
            _ => None,
        }
    }

    /// [`Self::as_i64`] for a 32-bit integer.
    pub(crate) fn as_i32(&self) -> Option<i32> {
        self.as_i64().and_then(|number| i32::try_from(number).ok())
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Parser<'a> {
    fn error(&self, message: &str) -> Error {
        Error::Json {
            offset: self.position,
            message: message.to_owned(),
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.position).copied()
    }

    /// JSON knows four white space characters, and no others.
    fn skip_space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.position += 1;
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json<'a>> {
        match self.peek() {
            Some(b'{') => self.object(depth + 1),
            Some(b'[') => self.array(depth + 1),
            Some(b'"') => self.string().map(Json::String),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(b't') => self.literal("true", Json::Bool(true)),
            Some(b'f') => self.literal("false", Json::Bool(false)),
            Some(b'n') => self.literal("null", Json::Null),
            Some(_) => Err(self.error("a JSON value is expected")),
            None => Err(self.error("the text ends where a JSON value is expected")),
        }
    }

    fn literal(&mut self, word: &str, value: Json<'a>) -> Result<Json<'a>> {
        if self.bytes[self.position..].starts_with(word.as_bytes()) {
            self.position += word.len();
            Ok(value)
        } else {
            Err(self.error("a JSON value is expected"))
        }
    }

    fn check_depth(&self, depth: usize) -> Result<()> {
        if depth > MAX_DEPTH {
            Err(self.error("the value is nested deeper than 64 levels"))
        } else {
            Ok(())
        }
    }

    fn array(&mut self, depth: usize) -> Result<Json<'a>> {
        self.check_depth(depth)?;
        self.position += 1;
        let mut items = Vec::new();
        self.skip_space();
        if self.peek() == Some(b']') {
            self.position += 1;
            return Ok(Json::Array(items));
        }
        loop {
            self.skip_space();
            items.push(self.value(depth)?);
            self.skip_space();
            match self.peek() {
                Some(b',') => self.position += 1,
                Some(b']') => {
                    self.position += 1;
                    return Ok(Json::Array(items));
                }
                _ => return Err(self.error("\",\" or \"]\" is expected")),
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<Json<'a>> {
        self.check_depth(depth)?;
        self.position += 1;
        let mut members = Vec::new();
        self.skip_space();
        if self.peek() == Some(b'}') {
            self.position += 1;
            return Ok(Json::Object(members));
        }
        loop {
            self.skip_space();
            if self.peek() != Some(b'"') {
                return Err(self.error("the name of a member is expected"));
            }
            let name = self.string()?;
            self.skip_space();
            if self.peek() != Some(b':') {
                return Err(self.error("\":\" is expected"));
            }
            self.position += 1;
            self.skip_space();
            let start = self.position;
            let value = self.value(depth)?;
            members.push(Member {
                name,
                value,
                raw: &self.bytes[start..self.position],
            });
            self.skip_space();
            match self.peek() {
                Some(b',') => self.position += 1,
                Some(b'}') => {
                    self.position += 1;
                    return Ok(Json::Object(members));
                }
                _ => return Err(self.error("\",\" or \"}\" is expected")),
            }
        }
    }

    /// Reads a string and checks its escapes. Whether its bytes are UTF-8
    /// is only found out when it is decoded.
    fn string(&mut self) -> Result<RawString<'a>> {
        self.position += 1;
        let start = self.position;
        loop {
            match self.peek() {
                None => return Err(self.error("the string is not closed")),
                Some(b'"') => {
                    let raw = RawString(&self.bytes[start..self.position]);
                    self.position += 1;
                    return Ok(raw);
                }
                Some(b'\\') => {
                    self.position += 1;
                    match self.peek() {
                        Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => {
                            self.position += 1;
                        }
                        Some(b'u') => {
                            self.position += 1;
                            if hex4(&self.bytes[self.position..]).is_none() {
                                return Err(
                                    self.error("\\u must be followed by four hexadecimal digits")
                                );
                            }
                            self.position += 4;
                        }
                        _ => return Err(self.error("the escape in the string is not valid")),
                    }
                }
                Some(0x00..=0x1F) => {
                    return Err(self.error("a control character in a string must be escaped"));
                }
                Some(_) => self.position += 1,
            }
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.position;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.position += 1;
        }
        self.position - start
    }

    fn number(&mut self) -> Result<Json<'a>> {
        let start = self.position;
        if self.peek() == Some(b'-') {
            self.position += 1;
        }
        let leading_zero = self.peek() == Some(b'0');
        let digits = self.digits();
        if digits == 0 || (leading_zero && digits > 1) {
            return Err(self.error("the number is not valid"));
        }
        if self.peek() == Some(b'.') {
            self.position += 1;
            if self.digits() == 0 {
                return Err(self.error("the number is not valid"));
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.position += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.position += 1;
            }
            if self.digits() == 0 {
                return Err(self.error("the number is not valid"));
            }
        }
        // Only ASCII was accepted, so this is text.
        let literal = std::str::from_utf8(&self.bytes[start..self.position])
            .map_err(|_| self.error("the number is not valid"))?;
        Ok(Json::Number(literal))
    }
}

/// Which characters of a string are written as escapes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Escaping {
    /// What `System.Text.Json` does by default: everything outside of ASCII
    /// and every character that means something in HTML is escaped.
    DotNet,
    /// Only what JSON asks for.
    Minimal,
}

/// Writes a string with its quotes.
pub(crate) fn write_string(out: &mut String, text: &str, escaping: Escaping) {
    out.push('"');
    for character in text.chars() {
        let short = match character {
            '\\' => Some("\\\\"),
            '\u{8}' => Some("\\b"),
            '\u{C}' => Some("\\f"),
            '\n' => Some("\\n"),
            '\r' => Some("\\r"),
            '\t' => Some("\\t"),
            '"' if escaping == Escaping::Minimal => Some("\\\""),
            _ => None,
        };
        if let Some(short) = short {
            out.push_str(short);
            continue;
        }
        let plain = match escaping {
            Escaping::DotNet => {
                matches!(character, ' '..='~')
                    && !matches!(character, '"' | '&' | '\'' | '+' | '<' | '>' | '`')
            }
            Escaping::Minimal => character >= ' ',
        };
        if plain {
            out.push(character);
        } else {
            for unit in character.encode_utf16(&mut [0; 2]) {
                out.push_str(&format!("\\u{unit:04X}"));
            }
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member<'a>(value: &'a Json<'a>, name: &str) -> &'a Json<'a> {
        let Json::Object(members) = value else {
            panic!("not an object");
        };
        &members
            .iter()
            .find(|member| member.name.decode().as_deref() == Some(name))
            .unwrap()
            .value
    }

    #[test]
    fn reads_values() {
        let text = br#" { "a" : [1, -2.5e+3, true, false, null, "x\n\u00e9\ud83d\ude00"], "b": {}, "c": [] } "#;
        let value = Json::parse(text).unwrap();
        let Json::Array(items) = member(&value, "a") else {
            panic!("not an array");
        };
        assert_eq!(items[0], Json::Number("1"));
        assert_eq!(items[1], Json::Number("-2.5e+3"));
        assert_eq!(items[2], Json::Bool(true));
        assert_eq!(items[3], Json::Bool(false));
        assert_eq!(items[4], Json::Null);
        let Json::String(raw) = &items[5] else {
            panic!("not a string");
        };
        assert_eq!(raw.decode().as_deref(), Some("x\né😀"));
        assert_eq!(member(&value, "b"), &Json::Object(Vec::new()));
        assert_eq!(member(&value, "c"), &Json::Array(Vec::new()));

        let Json::Object(members) = &value else {
            panic!("not an object");
        };
        assert_eq!(members[1].raw, b"{}");
        assert!(Json::parse(b"\xEF\xBB\xBFnull").is_ok());
    }

    #[test]
    fn refuses_what_dotnet_refuses() {
        for text in [
            &b""[..],
            b"  ",
            b"{",
            b"[1,]",
            b"{\"a\":1,}",
            b"{'a':1}",
            b"{\"a\" 1}",
            b"{\"a\":}",
            b"{5:1}",
            b"[1 2]",
            b"[/* c */1]",
            b"nul",
            b"True",
            b"01",
            b"+1",
            b"-",
            b"1.",
            b"1e",
            b".5",
            b"\"a",
            b"\"a\tb\"",
            b"\"\\x\"",
            b"\"\\u12\"",
            b"null extra",
            b"{}{}",
            b"null\0",
            b"\x0Bnull",
            b"\x0Cnull",
            b"\xC2\xA0null",
        ] {
            assert!(
                Json::parse(text).is_err(),
                "{:?} was accepted",
                String::from_utf8_lossy(text)
            );
        }
    }

    #[test]
    fn nesting_is_limited() {
        let nested = |depth: usize| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
        assert!(Json::parse(nested(64).as_bytes()).is_ok());
        assert!(Json::parse(nested(65).as_bytes()).is_err());
        let objects = |depth: usize| format!("{}1{}", "{\"a\":".repeat(depth), "}".repeat(depth));
        assert!(Json::parse(objects(64).as_bytes()).is_ok());
        assert!(Json::parse(objects(65).as_bytes()).is_err());
    }

    #[test]
    fn strings_are_checked_when_they_are_used() {
        // Accepted as JSON, but not a text.
        for text in [
            &b"\"\\ud800\""[..],
            b"\"\\udc00\"",
            b"\"\\ud800\\u0041\"",
            b"\"\xFF\"",
            b"\"\xC3(\"",
        ] {
            let Json::String(raw) = Json::parse(text).unwrap() else {
                panic!("not a string");
            };
            assert_eq!(raw.decode(), None, "{:?}", String::from_utf8_lossy(text));
        }
        let Json::String(raw) = Json::parse(br#""\"\\\/\b\f\n\r\t\u0041\u007f""#).unwrap() else {
            panic!("not a string");
        };
        assert_eq!(
            raw.decode().as_deref(),
            Some("\"\\/\u{8}\u{C}\n\r\tA\u{7F}")
        );
    }

    #[test]
    fn integers_as_dotnet_reads_them() {
        let number = |text: &str| Json::parse(text.as_bytes()).unwrap().as_i64();
        assert_eq!(number("5"), Some(5));
        assert_eq!(number("-0"), Some(0));
        assert_eq!(number("9223372036854775807"), Some(i64::MAX));
        assert_eq!(number("-9223372036854775808"), Some(i64::MIN));
        assert_eq!(number("9223372036854775808"), None);
        assert_eq!(number("2.0"), None);
        assert_eq!(number("2e0"), None);
        assert_eq!(number("\"6\""), Some(6));
        assert_eq!(number("\"+6\""), Some(6));
        assert_eq!(number("\"-007\""), Some(-7));
        assert_eq!(number("\"-0\""), Some(0));
        assert_eq!(number("\"\\u0036\""), Some(6));
        for text in [
            "\"\"",
            "\" 6\"",
            "\"6 \"",
            "\"-\"",
            "\"+-6\"",
            "\"6.0\"",
            "\"1e1\"",
            "\"0x10\"",
            "\"\\u0666\"",
            "null",
            "true",
        ] {
            assert_eq!(number(text), None, "{text}");
        }
        let small = |text: &str| Json::parse(text.as_bytes()).unwrap().as_i32();
        assert_eq!(small("2147483647"), Some(i32::MAX));
        assert_eq!(small("2147483648"), None);
        assert_eq!(small("\"-2147483648\""), Some(i32::MIN));
        assert_eq!(small("\"-2147483649\""), None);
    }

    #[test]
    fn writes_strings() {
        let write = |text: &str, escaping| {
            let mut out = String::new();
            write_string(&mut out, text, escaping);
            out
        };
        assert_eq!(
            write(
                "T\"<>&'+\\/`é\u{2028}😀\t\r\n\u{8}\u{C}\u{1F}\u{7F} ~",
                Escaping::DotNet
            ),
            r#""T\u0022\u003C\u003E\u0026\u0027\u002B\\/\u0060\u00E9\u2028\uD83D\uDE00\t\r\n\b\f\u001F\u007F ~""#
        );
        assert_eq!(
            write("C:\\Users\\é \"x\"\n\u{1}", Escaping::Minimal),
            "\"C:\\\\Users\\\\é \\\"x\\\"\\n\\u0001\""
        );
    }
}
