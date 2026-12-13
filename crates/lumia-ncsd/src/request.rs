//! Requests, written byte for byte like the original writes them.

use std::fmt::Write as _;

/// The name of the parameter that every request ends with.
pub(crate) const MESSAGE_VERSION: &str = "MessageVersion";

/// The value of one parameter of a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Param {
    /// A whole number.
    Int(i64),
    /// A text.
    Text(String),
    /// Bytes. They are sent as an array of numbers.
    Bytes(Vec<u8>),
    /// A flag.
    Bool(bool),
}

impl From<i32> for Param {
    fn from(value: i32) -> Self {
        Self::Int(i64::from(value))
    }
}

impl From<u32> for Param {
    fn from(value: u32) -> Self {
        Self::Int(i64::from(value))
    }
}

impl From<i64> for Param {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl From<bool> for Param {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<&str> for Param {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

impl From<String> for Param {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl From<&[u8]> for Param {
    fn from(value: &[u8]) -> Self {
        Self::Bytes(value.to_vec())
    }
}

impl<const N: usize> From<&[u8; N]> for Param {
    fn from(value: &[u8; N]) -> Self {
        Self::Bytes(value.to_vec())
    }
}

impl From<Vec<u8>> for Param {
    fn from(value: Vec<u8>) -> Self {
        Self::Bytes(value)
    }
}

/// The parameters of a request, in the order in which they are sent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Params(Vec<(String, Param)>);

impl Params {
    /// No parameters.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a parameter, or gives a new value to the one of that name.
    #[must_use]
    pub fn with(mut self, name: impl Into<String>, value: impl Into<Param>) -> Self {
        self.set(name, value);
        self
    }

    /// Adds a parameter, or gives a new value to the one of that name. The
    /// parameter keeps its place in the order then.
    pub fn set(&mut self, name: impl Into<String>, value: impl Into<Param>) -> &mut Self {
        let name = name.into();
        let value = value.into();
        match self.0.iter_mut().find(|(existing, _)| *existing == name) {
            Some((_, existing)) => *existing = value,
            None => self.0.push((name, value)),
        }
        self
    }

    /// Whether there are no parameters.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The parameters in the order in which they are sent.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Param)> {
        self.0.iter().map(|(name, value)| (name.as_str(), value))
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        self.0.iter().any(|(existing, _)| existing == name)
    }
}

/// Writes a text as a JSON string the way `System.Text.Json` does by default:
/// besides what JSON asks for, it escapes everything outside ASCII and the
/// characters that mean something in HTML.
fn push_string(out: &mut String, text: &str) {
    out.push('"');
    for unit in text.encode_utf16() {
        match unit {
            0x08 => out.push_str("\\b"),
            0x09 => out.push_str("\\t"),
            0x0A => out.push_str("\\n"),
            0x0C => out.push_str("\\f"),
            0x0D => out.push_str("\\r"),
            0x5C => out.push_str("\\\\"),
            0x20..=0x7E if !b"\"&'+<>`".contains(&(unit as u8)) => out.push(char::from(unit as u8)),
            _ => {
                // Writing to a String cannot fail.
                let _ = write!(out, "\\u{unit:04X}");
            }
        }
    }
    out.push('"');
}

fn push_value(out: &mut String, value: &Param) {
    match value {
        Param::Int(number) => {
            let _ = write!(out, "{number}");
        }
        Param::Text(text) => push_string(out, text),
        Param::Bytes(bytes) => {
            out.push('[');
            for (index, byte) in bytes.iter().enumerate() {
                if index != 0 {
                    out.push(',');
                }
                let _ = write!(out, "{byte}");
            }
            out.push(']');
        }
        Param::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
    }
}

/// The bytes of a request. The result is ASCII: everything else is escaped.
pub(crate) fn encode(id: i32, method: &str, params: &Params) -> Vec<u8> {
    let mut out = String::from("{\"jsonrpc\":\"2.0\",\"id\":");
    let _ = write!(out, "{id}");
    out.push_str(",\"method\":");
    push_string(&mut out, method);
    out.push_str(",\"params\":{");
    for (name, value) in params.iter() {
        push_string(&mut out, name);
        out.push(':');
        push_value(&mut out, value);
        out.push(',');
    }
    push_string(&mut out, MESSAGE_VERSION);
    out.push_str(":0}}");
    out.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(id: i32, method: &str, params: &Params) -> String {
        String::from_utf8(encode(id, method, params)).unwrap()
    }

    #[test]
    fn a_request_without_parameters() {
        assert_eq!(
            text(0, "ReadProductCode", &Params::new()),
            r#"{"jsonrpc":"2.0","id":0,"method":"ReadProductCode","params":{"MessageVersion":0}}"#
        );
    }

    #[test]
    fn parameters_keep_their_order_and_kind() {
        let params = Params::new()
            .with("AsskMask", &[1u8, 0, 16])
            .with("Challenge", Vec::<u8>::new())
            .with("AsicIndex", 0)
            .with("CertName", "RDC")
            .with("Flag", true)
            .with("Offset", -7i64);
        assert_eq!(
            text(-3, "TerminalChallenge", &params),
            concat!(
                r#"{"jsonrpc":"2.0","id":-3,"method":"TerminalChallenge","params":{"AsskMask":[1,0,16],"#,
                r#""Challenge":[],"AsicIndex":0,"CertName":"RDC","Flag":true,"Offset":-7,"MessageVersion":0}}"#
            )
        );
    }

    #[test]
    fn a_new_value_keeps_the_place_of_the_parameter() {
        let mut params = Params::new().with("A", 1).with("B", 2);
        params.set("A", "x").set("C", false);
        let names: Vec<&str> = params.iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["A", "B", "C"]);
        assert_eq!(
            params.iter().next().unwrap().1,
            &Param::Text("x".to_owned())
        );
        assert!(!params.is_empty());
        assert!(Params::new().is_empty());
        assert!(params.contains("B"));
    }

    #[test]
    fn text_is_escaped_like_dotnet_does() {
        let all: String = (0u8..0x80).map(char::from).collect();
        let params = Params::new().with("K\"e<y", format!("{all}\u{e9}\u{20ac}\u{1F600}"));
        // "%u" stands for the start of an escape.
        let expected = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"Me%u0022th%u003Cod%u00E9","params":{"K%u0022e%u003Cy":""#,
            r#"%u0000%u0001%u0002%u0003%u0004%u0005%u0006%u0007\b\t\n%u000B\f\r%u000E%u000F"#,
            r#"%u0010%u0011%u0012%u0013%u0014%u0015%u0016%u0017%u0018%u0019%u001A%u001B%u001C%u001D%u001E%u001F"#,
            r#" !%u0022#$%%u0026%u0027()*%u002B,-./0123456789:;%u003C=%u003E?@ABCDEFGHIJKLMNOPQRSTUVWXYZ"#,
            r#"[\\]^_%u0060abcdefghijklmnopqrstuvwxyz{|}~%u007F%u00E9%u20AC%uD83D%uDE00","MessageVersion":0}}"#
        )
        .replace("%u", "\\u");
        assert_eq!(text(1, "Me\"th<od\u{e9}", &params), expected);
    }
}
