//! Reading and writing XML the way the C# code does it through
//! `XmlSerializer`.
//!
//! The settings file and the files with flashing profiles must be read
//! exactly as the original reads them, and what is written must be the same
//! bytes. The reader therefore follows the XML reader of .NET where the two
//! could differ: what counts as well-formed, which texts are white space that
//! is dropped, how line ends and character references come out, and how far
//! into the document it looks at all. The settings file and the files with
//! flashing profiles cannot have a document type declaration; elsewhere the
//! entities of its internal subset are known when their text is plain text.

use crate::{Error, Result};

/// The namespace that the prefix `xml` always stands for.
const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";
/// The namespace of `xmlns` attributes.
const XMLNS_NAMESPACE: &str = "http://www.w3.org/2000/xmlns/";
/// The schema instance namespace, in which `nil` and `type` live.
const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";
/// Two older versions of the schema instance namespace that `XmlSerializer`
/// still knows. They spell `nil` as `null`.
const XSI_OLDER: [&str; 2] = [
    "http://www.w3.org/2000/10/XMLSchema-instance",
    "http://www.w3.org/1999/XMLSchema-instance",
];

/// The characters that XML calls white space.
pub(crate) fn is_space(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\r' | '\n')
}

/// The characters that an XML 1.0 document may hold.
pub(crate) fn is_xml_character(character: char) -> bool {
    matches!(character,
        '\t' | '\n' | '\r'
        | '\u{20}'..='\u{D7FF}'
        | '\u{E000}'..='\u{FFFD}'
        | '\u{10000}'..='\u{10FFFF}')
}

/// Whether a name can start with this character. The lists of XML are
/// longer; this takes every letter, which is all the names need that this
/// crate looks for.
fn is_name_start(character: char) -> bool {
    character == '_' || character == ':' || character.is_alphabetic()
}

fn is_name_character(character: char) -> bool {
    is_name_start(character)
        || matches!(character, '-' | '.' | '\u{B7}')
        || character.is_alphanumeric()
}

/// One piece of a document.
#[derive(Debug)]
pub(crate) enum Node<'a> {
    /// A start tag, or a tag of an element without content.
    Start(Element<'a>),
    /// An end tag.
    End,
    /// The text up to the next tag, comment or other markup, with its
    /// character references resolved and its line ends as `\n`.
    Text(String),
    /// The content of a CDATA section, with its line ends as `\n`.
    CData(String),
    /// A comment or a processing instruction.
    Other,
    /// The end of the document.
    Eof,
}

/// An attribute of an element.
#[derive(Debug)]
pub(crate) struct Attribute<'a> {
    /// The name without its prefix.
    pub(crate) local: &'a str,
    /// The namespace, or `None` when the attribute is in none.
    pub(crate) namespace: Option<String>,
    /// The value, with references resolved.
    pub(crate) value: String,
}

/// The start tag of an element.
#[derive(Debug)]
pub(crate) struct Element<'a> {
    /// The name without its prefix.
    pub(crate) local: &'a str,
    /// The namespace, or `None` when the element is in none.
    pub(crate) namespace: Option<String>,
    /// The attributes, without the namespace declarations.
    pub(crate) attributes: Vec<Attribute<'a>>,
    /// Written as `<a/>`: there is no content and no end tag to read.
    pub(crate) empty: bool,
    /// Whether `xml:space="preserve"` holds for the content.
    pub(crate) preserve_space: bool,
    /// The default namespace that holds inside the start tag, for names in
    /// attribute values.
    default_namespace: Option<String>,
    /// Offset of the tag in the document.
    pub(crate) position: usize,
}

impl Element<'_> {
    /// Whether this is the element `name` in no namespace, as all elements
    /// of the C# model are.
    pub(crate) fn is(&self, name: &str) -> bool {
        self.namespace.is_none() && self.local == name
    }

    /// The value of an attribute in no namespace.
    pub(crate) fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|attribute| attribute.namespace.is_none() && attribute.local == name)
            .map(|attribute| attribute.value.as_str())
    }

    fn attribute_in(&self, namespace: &str, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|attribute| {
                attribute.namespace.as_deref() == Some(namespace) && attribute.local == name
            })
            .map(|attribute| attribute.value.as_str())
    }
}

/// An element that is open while its content is read.
#[derive(Debug)]
struct Open<'a> {
    /// The name as it is written, with its prefix.
    name: &'a str,
    /// How many namespace bindings there were before its start tag.
    bindings: usize,
    /// Whether white space is kept in its content.
    preserve_space: bool,
}

/// Reads a document piece by piece.
///
/// Nothing is read ahead, which matters: the C# stops at the end tag of the
/// root element and never sees what follows it.
#[derive(Debug)]
pub(crate) struct Reader<'a> {
    text: &'a str,
    position: usize,
    open: Vec<Open<'a>>,
    /// Prefix and namespace of every `xmlns` attribute that is in scope. The
    /// empty prefix is the default namespace.
    bindings: Vec<(&'a str, String)>,
    /// Whether a root element has been read.
    seen_root: bool,
    /// Whether a document type declaration is an error. Otherwise the
    /// internal entities it declares are taken, and the rest is skipped.
    refuse_doctype: bool,
    /// The general entities of the document type declaration: name, and the
    /// text it stands for when that is plain text. `None` is an entity that
    /// cannot be used here: an external one, or one with markup or
    /// references in its text.
    entities: Vec<(&'a str, Option<String>)>,
    /// How many characters the entities have put into the document so far.
    entity_characters: usize,
    /// The encoding that the XML declaration names.
    declared_encoding: Option<&'a str>,
}

impl<'a> Reader<'a> {
    /// Starts reading `text` and reads its XML declaration, if it has one.
    pub(crate) fn new(text: &'a str, refuse_doctype: bool) -> Result<Self> {
        // The XML reader of .NET steps over a byte order mark.
        let position = if text.starts_with('\u{FEFF}') {
            '\u{FEFF}'.len_utf8()
        } else {
            0
        };
        let mut reader = Self {
            text,
            position,
            open: Vec::new(),
            bindings: Vec::new(),
            seen_root: false,
            refuse_doctype,
            entities: Vec::new(),
            entity_characters: 0,
            declared_encoding: None,
        };
        reader.declaration()?;
        Ok(reader)
    }

    /// The encoding that the XML declaration names, as it is written.
    pub(crate) fn declared_encoding(&self) -> Option<&'a str> {
        self.declared_encoding
    }

    /// An error at an offset of the document.
    pub(crate) fn error(&self, position: usize, message: impl Into<String>) -> Error {
        let end = position.min(self.text.len());
        let line = self.text.as_bytes()[..end]
            .iter()
            .filter(|&&byte| byte == b'\n')
            .count()
            + 1;
        Error::Xml {
            line,
            message: message.into(),
        }
    }

    fn rest(&self) -> &'a str {
        &self.text[self.position..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn skip_space(&mut self) -> bool {
        let rest = self.rest();
        let trimmed = rest.trim_start_matches(is_space);
        self.position += rest.len() - trimmed.len();
        trimmed.len() != rest.len()
    }

    fn expect(&mut self, token: &str, context: &str) -> Result<()> {
        if self.rest().starts_with(token) {
            self.position += token.len();
            Ok(())
        } else {
            Err(self.error(self.position, format!("\"{token}\" is expected {context}")))
        }
    }

    /// Reads a name: of an element, an attribute or a processing instruction.
    fn name(&mut self) -> Result<&'a str> {
        let rest = self.rest();
        let mut end = 0;
        for (index, character) in rest.char_indices() {
            let fits = if index == 0 {
                is_name_start(character)
            } else {
                is_name_character(character)
            };
            if !fits {
                break;
            }
            end = index + character.len_utf8();
        }
        if end == 0 {
            return Err(self.error(self.position, "a name is expected"));
        }
        self.position += end;
        Ok(&rest[..end])
    }

    /// Checks that a piece of the document holds only characters that XML
    /// allows.
    fn check_characters(&self, start: usize, text: &str) -> Result<()> {
        match text
            .char_indices()
            .find(|&(_, character)| !is_xml_character(character))
        {
            Some((index, character)) => Err(self.error(
                start + index,
                format!("U+{:04X} is an invalid character", u32::from(character)),
            )),
            None => Ok(()),
        }
    }

    /// Reads `<?xml version="1.0" encoding="..." standalone="..."?>` at the
    /// very start of the document.
    fn declaration(&mut self) -> Result<()> {
        let Some(rest) = self.rest().strip_prefix("<?xml") else {
            return Ok(());
        };
        if !rest.starts_with(is_space) {
            // Another target that starts with these letters, like xml-stylesheet.
            return Ok(());
        }
        self.position += "<?xml".len();
        let syntax =
            |reader: &Self| reader.error(reader.position, "the XML declaration is not valid");

        self.skip_space();
        if !self.rest().starts_with("version") {
            return Err(syntax(self));
        }
        let version = self.pseudo_attribute("version")?;
        if version != "1.0" {
            return Err(self.error(
                self.position,
                format!("version number \"{version}\" is invalid"),
            ));
        }

        let mut had_space = self.skip_space();
        if self.rest().starts_with("encoding") {
            if !had_space {
                return Err(syntax(self));
            }
            let encoding = self.pseudo_attribute("encoding")?;
            let mut characters = encoding.chars();
            let valid = characters
                .next()
                .is_some_and(|first| first.is_ascii_alphabetic())
                && characters.all(|character| {
                    character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-')
                });
            if !valid {
                return Err(syntax(self));
            }
            self.declared_encoding = Some(encoding);
            had_space = self.skip_space();
        }
        if self.rest().starts_with("standalone") {
            if !had_space {
                return Err(syntax(self));
            }
            let standalone = self.pseudo_attribute("standalone")?;
            if !matches!(standalone, "yes" | "no") {
                return Err(syntax(self));
            }
            self.skip_space();
        }
        if !self.rest().starts_with("?>") {
            return Err(syntax(self));
        }
        self.position += 2;
        Ok(())
    }

    /// Reads `name = "value"` of the XML declaration.
    fn pseudo_attribute(&mut self, name: &str) -> Result<&'a str> {
        let syntax =
            |reader: &Self| reader.error(reader.position, "the XML declaration is not valid");
        self.position += name.len();
        self.skip_space();
        if !self.rest().starts_with('=') {
            return Err(syntax(self));
        }
        self.position += 1;
        self.skip_space();
        let quote = match self.peek() {
            Some(quote @ ('"' | '\'')) => quote,
            _ => return Err(syntax(self)),
        };
        self.position += 1;
        let rest = self.rest();
        let Some(end) = rest.find(quote) else {
            return Err(syntax(self));
        };
        self.position += end + 1;
        Ok(&rest[..end])
    }

    /// Reads the next piece of the document.
    pub(crate) fn next(&mut self) -> Result<Node<'a>> {
        loop {
            let rest = self.rest();
            if rest.is_empty() {
                if let Some(open) = self.open.last() {
                    return Err(self.error(
                        self.position,
                        format!(
                            "the document ends before the element <{}> is closed",
                            open.name
                        ),
                    ));
                }
                return Ok(Node::Eof);
            }
            if let Some(after) = rest.strip_prefix("<!--") {
                return self.comment(after);
            }
            if let Some(after) = rest.strip_prefix("<![CDATA[") {
                return self.cdata(after);
            }
            if rest.starts_with("<!DOCTYPE") {
                self.doctype()?;
                continue;
            }
            if rest.starts_with("<?") {
                return self.processing_instruction();
            }
            if rest.starts_with("</") {
                return self.end_tag();
            }
            if rest.starts_with('<') {
                return self.start_tag().map(Node::Start);
            }
            if let Some(text) = self.text()? {
                return Ok(Node::Text(text));
            }
        }
    }

    fn comment(&mut self, after: &'a str) -> Result<Node<'a>> {
        let start = self.position + "<!--".len();
        let Some(end) = after.find("--") else {
            return Err(self.error(self.position, "the comment is not closed"));
        };
        if !after[end..].starts_with("-->") {
            return Err(self.error(start + end, "\"--\" is not allowed inside a comment"));
        }
        self.check_characters(start, &after[..end])?;
        self.position = start + end + "-->".len();
        Ok(Node::Other)
    }

    fn cdata(&mut self, after: &'a str) -> Result<Node<'a>> {
        if self.open.is_empty() {
            return Err(self.error(self.position, "data at the root level is invalid"));
        }
        let start = self.position + "<![CDATA[".len();
        let Some(end) = after.find("]]>") else {
            return Err(self.error(self.position, "the CDATA section is not closed"));
        };
        self.check_characters(start, &after[..end])?;
        self.position = start + end + "]]>".len();
        Ok(Node::CData(normalize_line_ends(&after[..end])))
    }

    fn doctype(&mut self) -> Result<()> {
        if self.refuse_doctype {
            return Err(self.error(self.position, "a document type declaration is not accepted"));
        }
        if self.seen_root {
            return Err(self.error(
                self.position,
                "a document type declaration cannot follow the root element",
            ));
        }
        // It ends at the first > outside of the internal subset and outside
        // of a quoted text.
        let start = self.position;
        let rest = self.rest();
        let mut brackets = 0usize;
        let mut quote = None;
        let mut subset = (0, 0);
        for (index, character) in rest.char_indices() {
            match (quote, character) {
                (Some(open), _) if character == open => quote = None,
                (Some(_), _) => {}
                (None, '"' | '\'') => quote = Some(character),
                (None, '[') => {
                    if brackets == 0 {
                        subset.0 = index + 1;
                    }
                    brackets += 1;
                }
                (None, ']') => {
                    brackets = brackets.saturating_sub(1);
                    if brackets == 0 {
                        subset.1 = index;
                    }
                }
                (None, '>') if brackets == 0 => {
                    self.check_characters(start, &rest[..index])?;
                    self.position += index + 1;
                    if subset.1 > subset.0 {
                        self.declare_entities(&rest[subset.0..subset.1]);
                    }
                    return Ok(());
                }
                _ => {}
            }
        }
        Err(self.error(start, "the document type declaration is not closed"))
    }

    /// Takes the general entities that the internal subset of a document
    /// type declaration declares. The XML reader of .NET takes them as well;
    /// the emergency files of the care tools never have any.
    fn declare_entities(&mut self, subset: &'a str) {
        let mut rest = subset;
        while let Some(character) = rest.chars().next() {
            rest = if let Some(after) = rest.strip_prefix("<!--") {
                after
                    .find("-->")
                    .map_or("", |end| &after[end + "-->".len()..])
            } else if let Some(after) = rest.strip_prefix("<!ENTITY") {
                self.entity_declaration(after)
            } else if matches!(character, '"' | '\'') {
                let after = &rest[1..];
                after.find(character).map_or("", |end| &after[end + 1..])
            } else {
                &rest[character.len_utf8()..]
            };
        }
    }

    /// Reads what follows `<!ENTITY` and returns the rest of the subset.
    fn entity_declaration(&mut self, after: &'a str) -> &'a str {
        let trimmed = after.trim_start_matches(is_space);
        // A parameter entity is only of use inside the subset.
        if trimmed.len() == after.len() || trimmed.starts_with('%') {
            return trimmed;
        }
        let name_end = trimmed
            .find(|character: char| is_space(character) || matches!(character, '"' | '\'' | '>'))
            .unwrap_or(trimmed.len());
        let name = &trimmed[..name_end];
        let rest = trimmed[name_end..].trim_start_matches(is_space);
        let literal = match rest.chars().next() {
            Some(quote @ ('"' | '\'')) => rest[1..]
                .find(quote)
                .map(|end| (&rest[1..1 + end], &rest[end + 2..])),
            _ => None,
        };
        // Of an entity that is declared twice the first declaration counts.
        let known = name.is_empty() || self.entities.iter().any(|(known, _)| *known == name);
        match literal {
            Some((value, remaining)) => {
                if !known {
                    let plain = !value.contains(['&', '<', '%']);
                    self.entities
                        .push((name, plain.then(|| normalize_line_ends(value))));
                }
                remaining
            }
            // An external entity: the reader of .NET does not fetch it.
            None => {
                if !known {
                    self.entities.push((name, None));
                }
                rest
            }
        }
    }

    fn processing_instruction(&mut self) -> Result<Node<'a>> {
        let start = self.position;
        self.position += "<?".len();
        let target = self.name()?;
        if target.eq_ignore_ascii_case("xml") {
            return Err(self.error(
                start,
                "an XML declaration can only be the first thing in the document, and it is written in lower case",
            ));
        }
        let rest = self.rest();
        if !rest.starts_with(is_space) && !rest.starts_with("?>") {
            return Err(self.error(self.position, "the processing instruction is not valid"));
        }
        let Some(end) = rest.find("?>") else {
            return Err(self.error(start, "the processing instruction is not closed"));
        };
        self.check_characters(self.position, &rest[..end])?;
        self.position += end + "?>".len();
        Ok(Node::Other)
    }

    fn end_tag(&mut self) -> Result<Node<'a>> {
        let start = self.position;
        self.position += "</".len();
        let name = self.name()?;
        self.skip_space();
        self.expect(">", "at the end of an end tag")?;
        let Some(open) = self.open.pop() else {
            return Err(self.error(start, format!("unexpected end tag </{name}>")));
        };
        if open.name != name {
            return Err(self.error(
                start,
                format!(
                    "the start tag <{}> does not match the end tag </{name}>",
                    open.name
                ),
            ));
        }
        self.bindings.truncate(open.bindings);
        Ok(Node::End)
    }

    fn start_tag(&mut self) -> Result<Element<'a>> {
        let start = self.position;
        if self.open.is_empty() && self.seen_root {
            return Err(self.error(start, "there are multiple root elements"));
        }
        self.position += "<".len();
        let name = self.name()?;

        // The attributes as they are written. Namespaces are worked out when
        // all of them are known, because a declaration can follow its use.
        let mut written: Vec<(&'a str, String, usize)> = Vec::new();
        let empty = loop {
            let had_space = self.skip_space();
            let rest = self.rest();
            if rest.starts_with("/>") {
                self.position += 2;
                break true;
            }
            if rest.starts_with('>') {
                self.position += 1;
                break false;
            }
            if rest.is_empty() {
                return Err(self.error(start, format!("the tag <{name}> is not closed")));
            }
            if !had_space {
                return Err(self.error(
                    self.position,
                    format!("unexpected character in the tag <{name}>"),
                ));
            }
            let attribute_start = self.position;
            let attribute = self.name()?;
            self.skip_space();
            self.expect("=", "after the name of an attribute")?;
            self.skip_space();
            let value = self.attribute_value()?;
            if written.iter().any(|(other, _, _)| *other == attribute) {
                return Err(self.error(
                    attribute_start,
                    format!("\"{attribute}\" is a duplicate attribute name"),
                ));
            }
            written.push((attribute, value, attribute_start));
        };

        let bindings_before = self.bindings.len();
        for (attribute, value, position) in &written {
            let prefix = if *attribute == "xmlns" {
                ""
            } else if let Some(prefix) = attribute.strip_prefix("xmlns:") {
                if value.is_empty() || matches!(prefix, "xml" | "xmlns") {
                    return Err(self.error(
                        *position,
                        format!("the namespace declaration \"{attribute}\" is not valid"),
                    ));
                }
                prefix
            } else {
                continue;
            };
            self.bindings.push((prefix, value.clone()));
        }

        let (prefix, local) = self.split_name(name, start)?;
        let default_namespace = self.resolve("").filter(|uri| !uri.is_empty());
        let namespace = match prefix {
            Some(prefix) => Some(self.resolve_prefix(prefix, start)?),
            None => default_namespace.clone(),
        };

        let mut attributes: Vec<Attribute<'a>> = Vec::with_capacity(written.len());
        for (attribute, value, position) in written {
            if attribute == "xmlns" || attribute.starts_with("xmlns:") {
                continue;
            }
            let (prefix, local) = self.split_name(attribute, position)?;
            // An attribute without a prefix is in no namespace, whatever the
            // default namespace is.
            let namespace = match prefix {
                Some(prefix) => Some(self.resolve_prefix(prefix, position)?),
                None => None,
            };
            if attributes
                .iter()
                .any(|other| other.local == local && other.namespace == namespace)
            {
                return Err(self.error(
                    position,
                    format!("\"{attribute}\" is a duplicate attribute name"),
                ));
            }
            attributes.push(Attribute {
                local,
                namespace,
                value,
            });
        }

        let inherited = self.open.last().is_some_and(|open| open.preserve_space);
        let preserve_space = match attributes
            .iter()
            .find(|attribute| {
                attribute.namespace.as_deref() == Some(XML_NAMESPACE) && attribute.local == "space"
            })
            .map(|attribute| attribute.value.as_str())
        {
            None => inherited,
            Some("preserve") => true,
            Some("default") => false,
            Some(other) => {
                return Err(self.error(start, format!("\"{other}\" is an invalid xml:space value")));
            }
        };

        self.seen_root = true;
        if empty {
            self.bindings.truncate(bindings_before);
        } else {
            self.open.push(Open {
                name,
                bindings: bindings_before,
                preserve_space,
            });
        }
        Ok(Element {
            local,
            namespace,
            attributes,
            empty,
            preserve_space,
            default_namespace,
            position: start,
        })
    }

    /// Splits `prefix:local`.
    fn split_name(&self, name: &'a str, position: usize) -> Result<(Option<&'a str>, &'a str)> {
        match name.split_once(':') {
            None => Ok((None, name)),
            Some((prefix, local))
                if !prefix.is_empty() && !local.is_empty() && !local.contains(':') =>
            {
                Ok((Some(prefix), local))
            }
            Some(_) => Err(self.error(position, format!("\"{name}\" is not a valid name"))),
        }
    }

    /// The namespace that a prefix stands for at this point, if it is bound.
    fn resolve(&self, prefix: &str) -> Option<String> {
        self.bindings
            .iter()
            .rev()
            .find(|(bound, _)| *bound == prefix)
            .map(|(_, uri)| uri.clone())
    }

    fn resolve_prefix(&self, prefix: &str, position: usize) -> Result<String> {
        match prefix {
            "xml" => Ok(XML_NAMESPACE.to_owned()),
            "xmlns" => Ok(XMLNS_NAMESPACE.to_owned()),
            _ => self.resolve(prefix).ok_or_else(|| {
                self.error(position, format!("\"{prefix}\" is an undeclared prefix"))
            }),
        }
    }

    /// Reads a quoted attribute value. White space characters in it come out
    /// as spaces, as XML asks.
    fn attribute_value(&mut self) -> Result<String> {
        let quote = match self.peek() {
            Some(quote @ ('"' | '\'')) => quote,
            _ => {
                return Err(
                    self.error(self.position, "the value of an attribute must be in quotes")
                );
            }
        };
        self.position += 1;
        let mut value = String::new();
        loop {
            let rest = self.rest();
            let Some(character) = rest.chars().next() else {
                return Err(self.error(self.position, "the value of an attribute is not closed"));
            };
            match character {
                _ if character == quote => {
                    self.position += 1;
                    return Ok(value);
                }
                '<' => {
                    return Err(self.error(
                        self.position,
                        "\"<\" is not allowed in the value of an attribute",
                    ));
                }
                '&' => self.reference(&mut value, true)?,
                '\r' => {
                    self.position += if rest.starts_with("\r\n") { 2 } else { 1 };
                    value.push(' ');
                }
                '\n' | '\t' => {
                    self.position += 1;
                    value.push(' ');
                }
                _ => {
                    if !is_xml_character(character) {
                        return Err(self.error(
                            self.position,
                            format!("U+{:04X} is an invalid character", u32::from(character)),
                        ));
                    }
                    self.position += character.len_utf8();
                    value.push(character);
                }
            }
        }
    }

    /// Reads `&name;`, `&#123;` or `&#x7B;` and adds what it stands for to
    /// `value`. In the value of an attribute the white space of the text of
    /// an entity comes out as spaces.
    fn reference(&mut self, value: &mut String, in_attribute: bool) -> Result<()> {
        /// More than this from entities is taken for an attack on memory, as
        /// the XML reader of .NET takes it.
        const MAXIMUM_ENTITY_CHARACTERS: usize = 10_000_000;

        let start = self.position;
        let rest = &self.rest()["&".len()..];
        let Some(end) = rest.find(';') else {
            return Err(self.error(start, "a reference must end with \";\""));
        };
        let body = &rest[..end];
        let declared = self
            .entities
            .iter()
            .find(|(name, _)| *name == body)
            .map(|(_, text)| text.as_deref());
        if !matches!(body, "lt" | "gt" | "amp" | "apos" | "quot")
            && let Some(text) = declared
        {
            let Some(text) = text else {
                return Err(self.error(
                    start,
                    format!(
                        "the entity \"{body}\" is external or holds markup, which is not read here"
                    ),
                ));
            };
            self.entity_characters += text.chars().count();
            if self.entity_characters > MAXIMUM_ENTITY_CHARACTERS {
                return Err(self.error(
                    start,
                    "the entities of the document expand to too much text",
                ));
            }
            if in_attribute {
                value.extend(
                    text.chars()
                        .map(|character| if is_space(character) { ' ' } else { character }),
                );
            } else {
                value.push_str(text);
            }
            self.position = start + "&".len() + end + ";".len();
            return Ok(());
        }
        let character = if let Some(number) = body.strip_prefix('#') {
            let (digits, radix) = match number.strip_prefix('x') {
                Some(hex) => (hex, 16),
                None => (number, 10),
            };
            // from_str_radix would take a sign.
            if digits.is_empty() || !digits.chars().all(|digit| digit.is_digit(radix)) {
                return Err(self.error(start, "a numeric character reference is not valid"));
            }
            u32::from_str_radix(digits, radix)
                .ok()
                .and_then(char::from_u32)
                .filter(|&character| is_xml_character(character))
                .ok_or_else(|| {
                    self.error(
                        start,
                        format!("&{body}; refers to a character that is not allowed"),
                    )
                })?
        } else {
            match body {
                "lt" => '<',
                "gt" => '>',
                "amp" => '&',
                "apos" => '\'',
                "quot" => '"',
                _ => {
                    // Without a ; nearby the & was most likely meant as text.
                    let shown: String = body.chars().take(20).collect();
                    return Err(self.error(
                        start,
                        format!("reference to the undeclared entity \"{shown}\""),
                    ));
                }
            }
        };
        self.position = start + "&".len() + end + ";".len();
        value.push(character);
        Ok(())
    }

    /// Reads the text up to the next `<`. Returns `None` for white space
    /// outside of the root element, which is not part of the document.
    fn text(&mut self) -> Result<Option<String>> {
        let start = self.position;
        let mut value = String::new();
        loop {
            let rest = self.rest();
            let Some(character) = rest.chars().next() else {
                break;
            };
            match character {
                '<' => break,
                '&' => {
                    if self.open.is_empty() {
                        return Err(self.error(self.position, "data at the root level is invalid"));
                    }
                    self.reference(&mut value, false)?;
                }
                '\r' => {
                    // A line end is one line feed, however it is written. A
                    // carriage return that is written as a reference stays.
                    self.position += if rest.starts_with("\r\n") { 2 } else { 1 };
                    value.push('\n');
                }
                ']' if rest.starts_with("]]>") => {
                    return Err(
                        self.error(self.position, "\"]]>\" is not allowed in character data")
                    );
                }
                _ => {
                    if !is_xml_character(character) {
                        return Err(self.error(
                            self.position,
                            format!("U+{:04X} is an invalid character", u32::from(character)),
                        ));
                    }
                    self.position += character.len_utf8();
                    value.push(character);
                }
            }
        }
        if self.open.is_empty() {
            if value.chars().all(is_space) {
                return Ok(None);
            }
            return Err(self.error(start, "data at the root level is invalid"));
        }
        Ok(Some(value))
    }

    /// Reads up to the root element and returns its start tag.
    pub(crate) fn root(&mut self) -> Result<Element<'a>> {
        loop {
            match self.next()? {
                Node::Start(element) => return Ok(element),
                Node::Eof => return Err(self.error(self.position, "the root element is missing")),
                // Text and CDATA outside of the root are refused by next().
                Node::Other | Node::Text(_) | Node::CData(_) | Node::End => {}
            }
        }
    }

    /// What `XmlSerializer` does when it is done with the root element.
    ///
    /// After the end tag of the root it reads nothing more, so that anything
    /// can follow. After a root that is written as one empty tag it reads one
    /// more piece, which must be a comment, a processing instruction or the
    /// end of the document.
    pub(crate) fn finish_like_serializer(&mut self, root: &Element<'a>) -> Result<()> {
        if root.empty {
            self.next()?;
        }
        Ok(())
    }

    /// Returns the next child of the element that is being read, or `None`
    /// at its end tag. Text, comments and processing instructions between the
    /// children are skipped.
    pub(crate) fn next_child(&mut self) -> Result<Option<Element<'a>>> {
        loop {
            match self.next()? {
                Node::Start(element) => return Ok(Some(element)),
                Node::End => return Ok(None),
                Node::Eof => return Err(self.error(self.position, "the document ends too early")),
                Node::Text(_) | Node::CData(_) | Node::Other => {}
            }
        }
    }

    /// Skips the content and the end tag of an element. The content must be
    /// well-formed all the same.
    pub(crate) fn skip(&mut self, element: &Element<'a>) -> Result<()> {
        if element.empty {
            return Ok(());
        }
        let mut depth = 1usize;
        while depth > 0 {
            match self.next()? {
                Node::Start(child) if !child.empty => depth += 1,
                Node::End => depth -= 1,
                Node::Eof => return Err(self.error(self.position, "the document ends too early")),
                _ => {}
            }
        }
        Ok(())
    }

    /// Reads the content of an element as one text, the way
    /// `XmlReader.ReadElementContentAsString` gives it.
    ///
    /// Text and CDATA sections are joined; comments and processing
    /// instructions are left out. A piece of text that is white space only is
    /// dropped, unless `xml:space="preserve"` holds: that is why the C# reads
    /// back an empty text where it wrote spaces.
    pub(crate) fn read_text(&mut self, element: &Element<'a>) -> Result<String> {
        let mut value = String::new();
        if element.empty {
            return Ok(value);
        }
        loop {
            match self.next()? {
                Node::Text(text) => {
                    if element.preserve_space || !text.chars().all(is_space) {
                        value.push_str(&text);
                    }
                }
                Node::CData(text) => value.push_str(&text),
                Node::Other => {}
                Node::End => return Ok(value),
                Node::Start(child) => {
                    return Err(self.error(
                        child.position,
                        format!(
                            "<{}> holds the element <{}> where only text is expected",
                            element.local, child.local
                        ),
                    ));
                }
                Node::Eof => return Err(self.error(self.position, "the document ends too early")),
            }
        }
    }

    /// Whether the element says with `xsi:nil="true"` that it stands for no
    /// value.
    pub(crate) fn is_nil(&self, element: &Element<'a>) -> Result<bool> {
        let value = element
            .attribute_in(XSI, "nil")
            .or_else(|| element.attribute_in(XSI, "null"))
            .or_else(|| {
                XSI_OLDER
                    .iter()
                    .find_map(|namespace| element.attribute_in(namespace, "null"))
            });
        match value.map(|value| value.trim_matches(is_space)) {
            None | Some("false" | "0") => Ok(false),
            Some("true" | "1") => Ok(true),
            Some(other) => Err(self.error(
                element.position,
                format!("\"{other}\" is not a valid Boolean value"),
            )),
        }
    }

    /// Checks `xsi:type`, when the element has it: it must name the type that
    /// is read here anyway.
    pub(crate) fn check_type(&self, element: &Element<'a>, expected: &str) -> Result<()> {
        let Some(value) = element
            .attribute_in(XSI, "type")
            .or_else(|| {
                XSI_OLDER
                    .iter()
                    .find_map(|namespace| element.attribute_in(namespace, "type"))
            })
            .map(|value| value.trim_matches(is_space))
        else {
            return Ok(());
        };
        // The value is a name that can have a prefix. The types of the model
        // are in no namespace.
        let in_no_namespace = match value.split_once(':') {
            Some(_) => false,
            None => element.default_namespace.is_none(),
        };
        if in_no_namespace && value == expected {
            Ok(())
        } else {
            Err(self.error(
                element.position,
                format!(
                    "the type \"{value}\" was not recognized at <{}>",
                    element.local
                ),
            ))
        }
    }
}

/// The encoding of the bytes that a document was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Family {
    /// UTF-8.
    Utf8,
    /// UTF-16, in either byte order.
    Utf16,
    /// ASCII, named in the XML declaration. A byte above 0x7F is `?`, as
    /// the ASCII decoder of .NET makes it.
    Ascii,
    /// ISO 8859-1, named in the XML declaration.
    Latin1,
}

/// The names under which .NET knows ASCII.
const ASCII_NAMES: &[&str] = &[
    "us-ascii",
    "ascii",
    "us",
    "ansi_x3.4-1968",
    "ansi_x3.4-1986",
    "cp367",
    "csascii",
    "ibm367",
    "iso-ir-6",
    "iso646-us",
    "iso_646.irv:1991",
];

/// The names under which .NET knows ISO 8859-1.
const LATIN1_NAMES: &[&str] = &[
    "iso-8859-1",
    "latin1",
    "l1",
    "cp819",
    "csisolatin1",
    "ibm819",
    "iso-ir-100",
    "iso8859-1",
    "iso_8859-1",
    "iso_8859-1:1987",
];

fn is_one_of(name: &str, names: &[&str]) -> bool {
    names.iter().any(|known| name.eq_ignore_ascii_case(known))
}

/// The single-byte encoding that the XML declaration at the start of `bytes`
/// names, if it names one that .NET knows.
///
/// The XML reader of .NET reads the declaration, which is ASCII, and goes on
/// in the encoding it names. For a single-byte encoding that is the same as
/// reading the whole file in it.
fn declared_single_byte(bytes: &[u8]) -> Option<Family> {
    let end = bytes.windows(2).position(|pair| pair == b"?>")?;
    let head = std::str::from_utf8(&bytes[..end + 2]).ok()?;
    let reader = Reader::new(head, true).ok()?;
    let declared = reader.declared_encoding()?;
    if is_one_of(declared, ASCII_NAMES) {
        Some(Family::Ascii)
    } else if is_one_of(declared, LATIN1_NAMES) {
        Some(Family::Latin1)
    } else {
        None
    }
}

/// Makes text of the bytes of a file the way `File.ReadAllText` does it: a
/// byte order mark decides between UTF-8, UTF-16 and UTF-32, without one it
/// is UTF-8, and what is not valid in that encoding becomes U+FFFD.
pub(crate) fn decode_lenient(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8_lossy(rest).into_owned()
    } else if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE, 0x00, 0x00]) {
        decode_utf32(rest, u32::from_le_bytes)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        decode_utf16(rest, u16::from_le_bytes, false).unwrap_or_default()
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        decode_utf16(rest, u16::from_be_bytes, false).unwrap_or_default()
    } else if let Some(rest) = bytes.strip_prefix(&[0x00, 0x00, 0xFE, 0xFF]) {
        decode_utf32(rest, u32::from_be_bytes)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// Makes text of the bytes of an XML file the way the XML reader of .NET
/// does it when it is given the file itself: a byte order mark decides, and
/// without one UTF-16 is recognised by the `<` at the start. Otherwise the
/// encoding that the XML declaration names is taken, and without one it is
/// UTF-8. Bytes that are not valid in the encoding are an error. Of the
/// encodings that .NET knows, UTF-8, UTF-16, ASCII and ISO 8859-1 are read
/// here.
pub(crate) fn decode_strict(bytes: &[u8]) -> Result<(String, Family)> {
    let invalid = |encoding: &str| {
        Error::Encoding(format!(
            "the file holds bytes that are not valid {encoding}"
        ))
    };
    let utf8 = |bytes: &[u8]| match std::str::from_utf8(bytes) {
        Ok(text) => Ok((text.to_owned(), Family::Utf8)),
        Err(_) => Err(invalid("UTF-8")),
    };
    let utf16 = |bytes: &[u8], unit: fn([u8; 2]) -> u16| {
        decode_utf16(bytes, unit, true)
            .map(|text| (text, Family::Utf16))
            .ok_or_else(|| invalid("UTF-16"))
    };
    match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] => utf8(rest),
        [0xFF, 0xFE, 0x00, 0x00, ..] | [0x00, 0x00, 0xFE, 0xFF, ..] => {
            Err(Error::Encoding("UTF-32 is not read".to_owned()))
        }
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [0x3C, 0x00, third, fourth, ..] if (*third, *fourth) != (0, 0) => {
            utf16(bytes, u16::from_le_bytes)
        }
        [0x00, 0x3C, third, fourth, ..] if (*third, *fourth) != (0, 0) => {
            utf16(bytes, u16::from_be_bytes)
        }
        _ => match declared_single_byte(bytes) {
            Some(Family::Latin1) => Ok((
                bytes.iter().copied().map(char::from).collect(),
                Family::Latin1,
            )),
            Some(Family::Ascii) => {
                let text = bytes
                    .iter()
                    .map(|&byte| {
                        if byte.is_ascii() {
                            char::from(byte)
                        } else {
                            '?'
                        }
                    })
                    .collect();
                Ok((text, Family::Ascii))
            }
            _ => utf8(bytes),
        },
    }
}

/// Decodes UTF-16. With `strict`, a half character or an odd byte at the end
/// gives `None`; without, they become U+FFFD.
fn decode_utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16, strict: bool) -> Option<String> {
    let (pairs, odd) = bytes.as_chunks::<2>();
    let odd_byte = !odd.is_empty();
    let units = pairs.iter().map(|&pair| unit(pair));
    let mut text = String::with_capacity(bytes.len() / 2);
    for character in char::decode_utf16(units) {
        match character {
            Ok(character) => text.push(character),
            Err(_) if strict => return None,
            Err(_) => text.push(char::REPLACEMENT_CHARACTER),
        }
    }
    if odd_byte {
        if strict {
            return None;
        }
        text.push(char::REPLACEMENT_CHARACTER);
    }
    Some(text)
}

fn decode_utf32(bytes: &[u8], unit: fn([u8; 4]) -> u32) -> String {
    let (groups, rest) = bytes.as_chunks::<4>();
    let cut_short = !rest.is_empty();
    let mut text: String = groups
        .iter()
        .map(|&group| char::from_u32(unit(group)).unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect();
    if cut_short {
        text.push(char::REPLACEMENT_CHARACTER);
    }
    text
}

/// Checks that the encoding that the XML declaration names is the one the
/// bytes were read in.
///
/// The reader of .NET goes on in the declared encoding from the declaration
/// on, so that a wrong name makes the rest unreadable, and it refuses
/// `utf-16` for bytes that are not UTF-16. Here a declaration that does not
/// name the encoding the bytes were read in is refused.
pub(crate) fn check_declared_encoding(reader: &Reader<'_>, family: Family) -> Result<()> {
    let Some(declared) = reader.declared_encoding() else {
        return Ok(());
    };
    let is = |name: &str| declared.eq_ignore_ascii_case(name);
    let fits = match family {
        Family::Utf8 => is("utf-8"),
        Family::Utf16 => is("utf-16") || is("ucs-2") || is("iso-10646-ucs-2"),
        Family::Ascii => is_one_of(declared, ASCII_NAMES),
        Family::Latin1 => is_one_of(declared, LATIN1_NAMES),
    };
    if fits {
        Ok(())
    } else {
        Err(Error::Encoding(format!(
            "the XML declaration names the encoding \"{declared}\", which is not the encoding of the file or is not read"
        )))
    }
}

/// [`check_declared_encoding`] for text that was UTF-8, or was made UTF-8
/// before the XML reader of .NET saw it.
pub(crate) fn require_utf8_declaration(reader: &Reader<'_>) -> Result<()> {
    check_declared_encoding(reader, Family::Utf8)
}

/// Turns `\r\n` and a lone `\r` into `\n`.
fn normalize_line_ends(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Writes a document the way `XmlSerializer` does with an indenting writer:
/// two spaces per level, `\r\n` line ends, no line end after the root.
#[derive(Debug)]
pub(crate) struct Writer {
    out: String,
    depth: usize,
}

impl Writer {
    /// Starts a document with the XML declaration.
    pub(crate) fn new() -> Self {
        Self {
            out: String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>"),
            depth: 0,
        }
    }

    /// The finished document.
    pub(crate) fn finish(self) -> String {
        self.out
    }

    fn line(&mut self) {
        self.out.push_str("\r\n");
        for _ in 0..self.depth {
            self.out.push_str("  ");
        }
    }

    /// Writes an element whose content is written by `content`. Without
    /// content it comes out as `<name />`.
    pub(crate) fn element(
        &mut self,
        name: &str,
        content: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        self.line();
        self.out.push('<');
        self.out.push_str(name);
        self.out.push('>');
        let after_start_tag = self.out.len();
        self.depth += 1;
        content(self)?;
        self.depth -= 1;
        if self.out.len() == after_start_tag {
            self.out.pop();
            self.out.push_str(" />");
        } else {
            self.line();
            self.out.push_str("</");
            self.out.push_str(name);
            self.out.push('>');
        }
        Ok(())
    }

    /// Writes an element with a text, or nothing at all when there is no
    /// text: `XmlSerializer` leaves out a member that is `null`.
    pub(crate) fn text(&mut self, name: &str, value: Option<&str>) -> Result<()> {
        let Some(value) = value else {
            return Ok(());
        };
        self.line();
        self.out.push('<');
        self.out.push_str(name);
        if value.is_empty() {
            self.out.push_str(" />");
            return Ok(());
        }
        self.out.push('>');
        let mut characters = value.chars().peekable();
        while let Some(character) = characters.next() {
            match character {
                '&' => self.out.push_str("&amp;"),
                '<' => self.out.push_str("&lt;"),
                '>' => self.out.push_str("&gt;"),
                // The writer of .NET replaces every line end by the line end
                // of the document.
                '\r' => {
                    if characters.peek() == Some(&'\n') {
                        characters.next();
                    }
                    self.out.push_str("\r\n");
                }
                '\n' => self.out.push_str("\r\n"),
                _ if is_xml_character(character) => self.out.push(character),
                _ => {
                    return Err(Error::UnwritableCharacter {
                        text: value.to_owned(),
                        character: u32::from(character),
                    });
                }
            }
        }
        self.out.push_str("</");
        self.out.push_str(name);
        self.out.push('>');
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(xml: &str) -> Result<Vec<String>> {
        let mut reader = Reader::new(xml, true)?;
        let root = reader.root()?;
        let mut values = Vec::new();
        while !root.empty
            && let Some(child) = reader.next_child()?
        {
            values.push(reader.read_text(&child)?);
        }
        reader.finish_like_serializer(&root)?;
        Ok(values)
    }

    #[test]
    fn text_is_joined_and_white_space_pieces_are_dropped() {
        let values = texts(concat!(
            "<r><a> x <!--c--> <![CDATA[ <y> ]]>&amp;&#x41;</a><a>  </a><a/>",
            "<a xml:space='preserve'>  </a><a>\r\nb\r</a><a>&#32;</a><a>&#xD;z</a></r>"
        ))
        .unwrap();
        assert_eq!(values, [" x  <y> &A", "", "", "  ", "\nb\n", "", "\rz"]);
    }

    #[test]
    fn what_follows_the_root_is_only_read_after_an_empty_root_tag() {
        assert!(texts("<r></r>garbage <<< \u{1}").is_ok());
        assert!(texts("<r/><!-- c -->garbage").is_ok());
        assert!(texts("<r/> ").is_ok());
        assert!(texts("<r/>garbage").is_err());
        assert!(texts("<r/><r/>").is_err());
    }

    #[test]
    fn documents_that_are_not_well_formed_are_refused() {
        for xml in [
            "",
            "  ",
            "<r>",
            "<r></s>",
            "<r><a></r>",
            "text<r/>",
            "<r a='1' a='2'/>",
            "<r><x:a/></r>",
            "<r>&foo;</r>",
            "<r>a & b</r>",
            "<r>&#0;</r>",
            "<r>&#xFFFE;</r>",
            "<r>&#xD800;</r>",
            "<r>&#x110000;</r>",
            "<r>&#;</r>",
            "<r>&#x-1;</r>",
            "<r>\u{1}</r>",
            "<r>]]></r>",
            "<!DOCTYPE r><r/>",
            " <?xml version='1.0'?><r/>",
            "<?xml version='1.1'?><r/>",
            "<?xml encoding='utf-8'?><r/>",
            "<?xml version='1.0' bogus='1'?><r/>",
            "<?xml version='1.0' standalone='maybe'?><r/>",
            "<?XML version='1.0'?><r/>",
            "<r><?xml version='1.0'?></r>",
            "<r a=1/>",
            "<r a='<'/>",
            "<r><a xml:space='keep'/></r>",
            "<r><!-- a -- b --></r>",
            "<1r/>",
        ] {
            assert!(texts(xml).is_err(), "{xml:?} was accepted");
        }
        for xml in [
            "<r/>",
            "\u{FEFF}<?xml version=\"1.0\" encoding=\"utf-8\" standalone=\"yes\"?>\r\n<!-- c --><?pi x?><r></r>",
            "<?xml version='1.0'?><r a='x&lt;y' b=\"'\">a>b\"c'</r>",
            "<p:r xmlns:p='urn:p'><p:a p:b='1'/></p:r>",
            "<?xml-stylesheet href='x'?><r/>",
        ] {
            assert!(texts(xml).is_ok(), "{xml:?} was refused");
        }
    }

    #[test]
    fn namespaces_and_instance_attributes() {
        let xml = concat!(
            "<r xmlns:i='http://www.w3.org/2001/XMLSchema-instance' xmlns:d='urn:d'>",
            "<a i:nil=' true '/><a i:nil='0'/><a nil='true'/><d:a/><a xmlns='urn:x'/>",
            "<a i:type='T'/><a i:type='d:T'/><a i:nil='yes'/></r>"
        );
        let mut reader = Reader::new(xml, true).unwrap();
        reader.root().unwrap();
        let mut seen = Vec::new();
        while let Some(child) = reader.next_child().unwrap() {
            seen.push((
                child.is("a"),
                reader.is_nil(&child).ok(),
                reader.check_type(&child, "T").is_ok(),
            ));
        }
        assert_eq!(
            seen,
            [
                (true, Some(true), true),
                (true, Some(false), true),
                (true, Some(false), true),
                (false, Some(false), true),
                (false, Some(false), true),
                (true, Some(false), true),
                (true, Some(false), false),
                (true, None, true),
            ]
        );
    }

    #[test]
    fn writer_escapes_and_indents_like_dotnet() {
        let mut writer = Writer::new();
        writer
            .element("Root", |writer| {
                writer.element("Empty", |_| Ok(()))?;
                writer.element("List", |writer| {
                    writer.text("A", Some("a<b>&\"'\tc"))?;
                    writer.text("B", Some(""))?;
                    writer.text("C", None)?;
                    writer.text("D", Some("1\n2\r3\r\n4"))
                })
            })
            .unwrap();
        assert_eq!(
            writer.finish(),
            concat!(
                "<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<Root>\r\n  <Empty />\r\n  <List>\r\n",
                "    <A>a&lt;b&gt;&amp;\"'\tc</A>\r\n    <B />\r\n    <D>1\r\n2\r\n3\r\n4</D>\r\n",
                "  </List>\r\n</Root>"
            )
        );

        let mut writer = Writer::new();
        let error = writer.text("A", Some("a\u{1}")).unwrap_err();
        assert!(matches!(
            error,
            Error::UnwritableCharacter { character: 1, .. }
        ));
    }
}
