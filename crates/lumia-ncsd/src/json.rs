//! The JSON of an answer, read the way the original reads it.
//!
//! The original uses `System.Text.Json`, and some of its habits decide what a
//! caller gets to see: the members of an object keep the order of the text, a
//! name that occurs twice is found by its last occurrence, a number is only an
//! integer when it is written as one, and a value can be asked for the exact
//! text it was written as. This reader has the same habits, so an answer gives
//! the same values here as there.

use std::fmt;
use std::sync::Arc;

/// Deepest nesting of arrays and objects that is accepted, as in .NET.
const MAX_DEPTH: usize = 64;

/// Why a text is not JSON.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{reason} at character {offset}")]
pub struct JsonError {
    offset: usize,
    reason: &'static str,
}

impl JsonError {
    /// Where in the text the problem is, counted in bytes from the start.
    pub fn offset(&self) -> usize {
        self.offset
    }
}

/// What a [`Value`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `null`.
    Null,
    /// `true` or `false`.
    Bool,
    /// A number.
    Number,
    /// A text.
    String,
    /// A list of values.
    Array,
    /// Named values.
    Object,
}

#[derive(Clone)]
enum Node {
    Null,
    Bool(bool),
    Number,
    String {
        text: String,
        /// False when the text holds half a surrogate pair. .NET accepts such
        /// a text as JSON and fails when the string is asked for.
        valid: bool,
    },
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
}

/// A value of an answer, together with the text it was written as.
#[derive(Clone)]
pub struct Value {
    source: Arc<str>,
    start: usize,
    end: usize,
    node: Node,
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.raw_text())
    }
}

impl Value {
    /// Reads a text that holds one JSON value and nothing else.
    pub fn parse(text: &str) -> Result<Self, JsonError> {
        let mut parser = Parser {
            source: Arc::from(text),
            bytes: text.as_bytes(),
            at: 0,
        };
        let value = parser.value(0)?;
        parser.skip_whitespace();
        if parser.at != parser.bytes.len() {
            return Err(parser.error("something follows the value"));
        }
        Ok(value)
    }

    /// What the value is.
    pub fn kind(&self) -> Kind {
        match self.node {
            Node::Null => Kind::Null,
            Node::Bool(_) => Kind::Bool,
            Node::Number => Kind::Number,
            Node::String { .. } => Kind::String,
            Node::Array(_) => Kind::Array,
            Node::Object(_) => Kind::Object,
        }
    }

    /// The text the value was written as, quotes, escapes and spaces included.
    pub fn raw_text(&self) -> &str {
        // The offsets come from the reader and are at ASCII characters.
        self.source.get(self.start..self.end).unwrap_or_default()
    }

    /// The content of a string.
    pub fn as_str(&self) -> Option<&str> {
        match &self.node {
            Node::String { text, valid: true } => Some(text),
            _ => None,
        }
    }

    /// `true` or `false`. A string or a number is not a flag here.
    pub fn as_bool(&self) -> Option<bool> {
        match self.node {
            Node::Bool(flag) => Some(flag),
            _ => None,
        }
    }

    /// A number that is written as a whole number and fits 32 bits.
    pub fn as_i32(&self) -> Option<i32> {
        self.number()?.parse().ok()
    }

    /// A number that is written as a whole number and fits 64 bits.
    pub fn as_i64(&self) -> Option<i64> {
        self.number()?.parse().ok()
    }

    /// A number that is written as a whole number from 0 to 255.
    pub fn as_u8(&self) -> Option<u8> {
        self.number()?.parse().ok()
    }

    /// The elements of an array.
    pub fn as_array(&self) -> Option<&[Value]> {
        match &self.node {
            Node::Array(elements) => Some(elements),
            _ => None,
        }
    }

    /// The members of an object, in the order of the text. A name that is
    /// written twice is there twice.
    pub fn as_object(&self) -> Option<&[(String, Value)]> {
        match &self.node {
            Node::Object(members) => Some(members),
            _ => None,
        }
    }

    /// An array of numbers from 0 to 255, as bytes.
    pub fn as_bytes(&self) -> Option<Vec<u8>> {
        self.as_array()?.iter().map(Value::as_u8).collect()
    }

    /// The member of an object with this name; the last one when the name is
    /// written more than once.
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.as_object()?
            .iter()
            .rev()
            .find(|(member, _)| member == name)
            .map(|(_, value)| value)
    }

    /// The value as the original shows it: the content of a string, and the
    /// text as it was written of anything else.
    pub fn display_text(&self) -> Option<String> {
        match &self.node {
            Node::String { text, valid } => valid.then(|| text.clone()),
            _ => Some(self.raw_text().to_owned()),
        }
    }

    fn number(&self) -> Option<&str> {
        matches!(self.node, Node::Number).then(|| self.raw_text())
    }
}

struct Parser<'a> {
    source: Arc<str>,
    bytes: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn error(&self, reason: &'static str) -> JsonError {
        JsonError {
            offset: self.at,
            reason,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn skip_whitespace(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value, JsonError> {
        self.skip_whitespace();
        let start = self.at;
        let node = match self.peek() {
            None => return Err(self.error("the text ends where a value should be")),
            Some(b'{') => self.object(depth)?,
            Some(b'[') => self.array(depth)?,
            Some(b'"') => {
                let (text, valid) = self.string()?;
                Node::String { text, valid }
            }
            Some(b't') => self.literal(b"true", Node::Bool(true))?,
            Some(b'f') => self.literal(b"false", Node::Bool(false))?,
            Some(b'n') => self.literal(b"null", Node::Null)?,
            Some(b'-' | b'0'..=b'9') => self.number()?,
            Some(_) => return Err(self.error("this is not the start of a value")),
        };
        Ok(Value {
            source: Arc::clone(&self.source),
            start,
            end: self.at,
            node,
        })
    }

    fn literal(&mut self, word: &[u8], node: Node) -> Result<Node, JsonError> {
        if self.bytes.get(self.at..self.at + word.len()) != Some(word) {
            return Err(self.error("this is not the start of a value"));
        }
        self.at += word.len();
        Ok(node)
    }

    fn digits(&mut self) -> Result<(), JsonError> {
        if !matches!(self.peek(), Some(b'0'..=b'9')) {
            return Err(self.error("a digit is missing in a number"));
        }
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.at += 1;
        }
        Ok(())
    }

    fn number(&mut self) -> Result<Node, JsonError> {
        if self.peek() == Some(b'-') {
            self.at += 1;
        }
        // A zero stands alone: what follows "0" in "012" is then not a
        // separator, which the caller reports.
        if self.peek() == Some(b'0') {
            self.at += 1;
        } else {
            self.digits()?;
        }
        if self.peek() == Some(b'.') {
            self.at += 1;
            self.digits()?;
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.at += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.at += 1;
            }
            self.digits()?;
        }
        Ok(Node::Number)
    }

    fn hex4(&mut self) -> Result<u16, JsonError> {
        let Some(digits) = self.bytes.get(self.at..self.at + 4) else {
            return Err(self.error("an escape in a string is cut off"));
        };
        let mut unit = 0u16;
        for digit in digits {
            let Some(value) = char::from(*digit).to_digit(16) else {
                return Err(self.error("an escape in a string has a wrong digit"));
            };
            // A hex digit is below 16.
            unit = (unit << 4) | value as u16;
        }
        self.at += 4;
        Ok(unit)
    }

    /// Reads the code unit of a `\u` escape and, when it is the first half of
    /// a surrogate pair, the second half that follows it.
    fn unicode_escape(&mut self) -> Result<Option<char>, JsonError> {
        let unit = self.hex4()?;
        match unit {
            0xD800..=0xDBFF => {
                let after_first = self.at;
                if self.bytes.get(self.at..self.at + 2) != Some(b"\\u") {
                    return Ok(None);
                }
                self.at += 2;
                let second = self.hex4()?;
                if !(0xDC00..=0xDFFF).contains(&second) {
                    // Not the other half: it is read again as an escape of its own.
                    self.at = after_first;
                    return Ok(None);
                }
                let code =
                    0x10000 + ((u32::from(unit) - 0xD800) << 10) + (u32::from(second) - 0xDC00);
                Ok(char::from_u32(code))
            }
            0xDC00..=0xDFFF => Ok(None),
            _ => Ok(char::from_u32(u32::from(unit))),
        }
    }

    fn string(&mut self) -> Result<(String, bool), JsonError> {
        self.at += 1;
        let mut text = String::new();
        let mut valid = true;
        let mut run = self.at;
        loop {
            match self.peek() {
                None => return Err(self.error("a string has no end")),
                Some(b'"') => {
                    text.push_str(self.run(run));
                    self.at += 1;
                    return Ok((text, valid));
                }
                Some(b'\\') => {
                    text.push_str(self.run(run));
                    self.at += 1;
                    let escape = self.peek();
                    self.at += 1;
                    match escape {
                        Some(b'"') => text.push('"'),
                        Some(b'\\') => text.push('\\'),
                        Some(b'/') => text.push('/'),
                        Some(b'b') => text.push('\u{8}'),
                        Some(b'f') => text.push('\u{c}'),
                        Some(b'n') => text.push('\n'),
                        Some(b'r') => text.push('\r'),
                        Some(b't') => text.push('\t'),
                        Some(b'u') => match self.unicode_escape()? {
                            Some(character) => text.push(character),
                            None => {
                                text.push(char::REPLACEMENT_CHARACTER);
                                valid = false;
                            }
                        },
                        _ => {
                            self.at -= 1;
                            return Err(self.error("a string has an unknown escape"));
                        }
                    }
                    run = self.at;
                }
                Some(byte) if byte < 0x20 => {
                    return Err(self.error("a string holds a control character"));
                }
                Some(_) => self.at += 1,
            }
        }
    }

    /// The text from `start` to the current position. Both are at ASCII
    /// characters, so the cut never splits a character.
    fn run(&self, start: usize) -> &str {
        self.source.get(start..self.at).unwrap_or_default()
    }

    fn open(&mut self, depth: usize) -> Result<(), JsonError> {
        if depth >= MAX_DEPTH {
            return Err(self.error("arrays and objects are nested too deeply"));
        }
        self.at += 1;
        self.skip_whitespace();
        Ok(())
    }

    fn array(&mut self, depth: usize) -> Result<Node, JsonError> {
        self.open(depth)?;
        let mut elements = Vec::new();
        if self.peek() == Some(b']') {
            self.at += 1;
            return Ok(Node::Array(elements));
        }
        loop {
            elements.push(self.value(depth + 1)?);
            self.skip_whitespace();
            match self.peek() {
                Some(b',') => self.at += 1,
                Some(b']') => {
                    self.at += 1;
                    return Ok(Node::Array(elements));
                }
                _ => return Err(self.error("a comma or the end of the array is missing")),
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<Node, JsonError> {
        self.open(depth)?;
        let mut members = Vec::new();
        if self.peek() == Some(b'}') {
            self.at += 1;
            return Ok(Node::Object(members));
        }
        loop {
            self.skip_whitespace();
            if self.peek() != Some(b'"') {
                return Err(self.error("the name of a member is missing"));
            }
            let (name, _) = self.string()?;
            self.skip_whitespace();
            if self.peek() != Some(b':') {
                return Err(self.error("the colon after a name is missing"));
            }
            self.at += 1;
            members.push((name, self.value(depth + 1)?));
            self.skip_whitespace();
            match self.peek() {
                Some(b',') => self.at += 1,
                Some(b'}') => {
                    self.at += 1;
                    return Ok(Node::Object(members));
                }
                _ => return Err(self.error("a comma or the end of the object is missing")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_keep_their_text_and_order() {
        let value =
            Value::parse(" {\"b\": 1.50, \"a\" : [true, null , \"x\\n\"],\"b\":2} ").unwrap();
        assert_eq!(value.kind(), Kind::Object);
        let names: Vec<&str> = value
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        assert_eq!(names, ["b", "a", "b"]);
        // The last of two members with one name is the one that is found.
        assert_eq!(value.get("b").unwrap().as_i32(), Some(2));
        let first = &value.as_object().unwrap()[0].1;
        assert_eq!(first.raw_text(), "1.50");
        assert_eq!(first.as_i32(), None);
        let list = value.get("a").unwrap();
        assert_eq!(list.raw_text(), "[true, null , \"x\\n\"]");
        let elements = list.as_array().unwrap();
        assert_eq!(elements[0].as_bool(), Some(true));
        assert_eq!(elements[1].kind(), Kind::Null);
        assert_eq!(elements[2].as_str(), Some("x\n"));
        assert_eq!(elements[2].raw_text(), "\"x\\n\"");
        assert_eq!(elements[2].display_text().as_deref(), Some("x\n"));
        assert_eq!(elements[1].display_text().as_deref(), Some("null"));
        assert!(value.get("c").is_none());
        assert!(list.get("a").is_none());
    }

    #[test]
    fn numbers_are_integers_only_when_written_as_integers() {
        let list = Value::parse("[0, -0, 255, 256, -1, 1.0, 1e2, 2147483647, 2147483648]").unwrap();
        let elements = list.as_array().unwrap();
        let as_i32: Vec<Option<i32>> = elements.iter().map(Value::as_i32).collect();
        assert_eq!(
            as_i32,
            [
                Some(0),
                Some(0),
                Some(255),
                Some(256),
                Some(-1),
                None,
                None,
                Some(i32::MAX),
                None
            ]
        );
        let as_u8: Vec<Option<u8>> = elements.iter().map(Value::as_u8).collect();
        assert_eq!(
            as_u8,
            [Some(0), None, Some(255), None, None, None, None, None, None]
        );
        assert_eq!(elements[8].as_i64(), Some(2_147_483_648));
        assert_eq!(list.as_bytes(), None);
        assert_eq!(
            Value::parse("[1,2,3]").unwrap().as_bytes(),
            Some(vec![1, 2, 3])
        );
        assert_eq!(Value::parse("\"1\"").unwrap().as_i32(), None);
    }

    #[test]
    fn escapes_are_resolved() {
        // "%u" stands for the start of an escape.
        let escaped = |text: &str| text.replace("%u", "\\u");
        let text = escaped(r#""\"\\\/\b\f\n\r\t%u0041%u00e9%uD83D%uDE00""#);
        let value = Value::parse(&text).unwrap();
        assert_eq!(
            value.as_str(),
            Some("\"\\/\u{8}\u{c}\n\r\tA\u{e9}\u{1F600}")
        );
        assert_eq!(value.raw_text(), text);
        // Half a pair is JSON, but not a string that can be handed out.
        for text in [
            r#""%uD800""#,
            r#""%uDC00""#,
            r#""%uD800%u0041""#,
            r#""%uD800x""#,
            r#""%uDE00%uD83D""#,
        ] {
            let text = escaped(text);
            let value = Value::parse(&text).unwrap();
            assert_eq!(value.kind(), Kind::String);
            assert_eq!(value.as_str(), None, "{text}");
            assert_eq!(value.display_text(), None, "{text}");
            assert_eq!(value.raw_text(), text);
        }
    }

    #[test]
    fn text_that_is_not_json_is_refused() {
        for text in [
            "",
            "   ",
            "{",
            "[1,]",
            "{\"a\":1,}",
            "{\"a\" 1}",
            "{a:1}",
            "{'a':1}",
            "[1 2]",
            "01",
            "1.",
            ".5",
            "+1",
            "1e",
            "-",
            "tru",
            "nul",
            "True",
            "\"abc",
            "\"a\\x\"",
            "\"a\\u12\"",
            "\"a\\u12G4\"",
            "\"a\nb\"",
            "{} {}",
            "{}\0",
            "// c\n{}",
            "<html>",
            "\u{e9}",
        ] {
            assert!(Value::parse(text).is_err(), "{text:?}");
        }
        let error = Value::parse("[1,x]").unwrap_err();
        assert_eq!(error.offset(), 3);
        assert_eq!(
            error.to_string(),
            "this is not the start of a value at character 3"
        );
    }

    #[test]
    fn nesting_has_a_limit() {
        let nested = |depth: usize| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
        assert!(Value::parse(&nested(64)).is_ok());
        assert!(Value::parse(&nested(65)).is_err());
        let objects = |depth: usize| format!("{}1{}", "{\"a\":".repeat(depth), "}".repeat(depth));
        assert!(Value::parse(&objects(64)).is_ok());
        assert!(Value::parse(&objects(65)).is_err());
    }

    #[test]
    fn text_outside_ascii_passes_through_strings() {
        let value = Value::parse("{\"n\u{e9}\":\"\u{20ac}\u{1F600}\"}").unwrap();
        assert_eq!(
            value.get("n\u{e9}").unwrap().as_str(),
            Some("\u{20ac}\u{1F600}")
        );
        assert_eq!(format!("{value:?}"), "{\"n\u{e9}\":\"\u{20ac}\u{1F600}\"}");
    }
}
