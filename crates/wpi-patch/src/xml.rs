//! Reading `PatchDefinitions.xml`.
//!
//! The C# reads the file with `XmlSerializer` into its model classes. This
//! reader accepts the same documents the same way where that matters:
//! elements are found by their exact name, elements and attributes that the
//! model does not know are skipped, and a list that is written twice in one
//! parent is read as one list.
//!
//! It differs from the C# in three points. The first two are on purpose,
//! because a definition that is read wrong is written wrong to a phone:
//!
//! - every attribute of the model must be present. `XmlSerializer` leaves a
//!   missing one at `null` or 0, after which the C# never matches the file,
//!   writes at offset 0 or fails halfway through a patch;
//! - a hex field with a character that is not a hex digit is an error (see
//!   [`wpi_bytes::hex::decode`]). The C# makes a wrong byte of it;
//! - the C# turns the text into ASCII bytes before it reads them, so that
//!   every other character becomes `?`. Here the text is read as it is, and
//!   the encoding that the XML declaration names is ignored.
//!
//! A document type declaration is refused, as it is by the C#.

use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::ResolveResult;
use quick_xml::reader::NsReader;
use wpi_bytes::hex;

use crate::{Error, Patch, PatchDefinition, Result, TargetFile, TargetVersion};

/// Deepest nesting of `<Obsolete>` lists that is read. The file uses one level.
const MAX_OBSOLETE_DEPTH: usize = 16;

/// Reads the patch definitions from the text of `PatchDefinitions.xml`.
pub(crate) fn parse(xml: &str) -> Result<Vec<PatchDefinition>> {
    // .NET removes the byte order mark while it reads the file. Rust keeps it.
    let xml = xml.strip_prefix('\u{FEFF}').unwrap_or(xml);
    Parser {
        xml,
        reader: NsReader::from_str(xml),
    }
    .document()
}

/// The start tag of an element.
struct Element<'i> {
    start: BytesStart<'i>,
    /// Written as `<a/>`: there is no content and no end tag to read.
    empty: bool,
    /// Whether the element is in no namespace, as all elements of the model are.
    plain: bool,
    /// Offset of the tag in the document.
    position: u64,
}

impl Element<'_> {
    fn is(&self, name: &str) -> bool {
        self.plain && self.start.name().0 == name
    }
}

struct Parser<'i> {
    xml: &'i str,
    reader: NsReader<&'i [u8]>,
}

impl<'i> Parser<'i> {
    fn error(&self, position: u64, message: impl Into<String>) -> Error {
        let end = usize::try_from(position)
            .unwrap_or(usize::MAX)
            .min(self.xml.len());
        let line = self.xml.as_bytes()[..end]
            .iter()
            .filter(|&&byte| byte == b'\n')
            .count()
            + 1;
        Error::Xml {
            line,
            message: message.into(),
        }
    }

    /// Reads the next event. Returns its offset and whether it is an element
    /// in no namespace.
    fn next(&mut self) -> Result<(u64, bool, Event<'i>)> {
        let position = self.reader.buffer_position();
        let read = self
            .reader
            .read_resolved_event()
            .map(|(namespace, event)| match namespace {
                ResolveResult::Unbound => (Ok(true), event),
                ResolveResult::Bound(_) => (Ok(false), event),
                ResolveResult::Unknown(prefix) => (Err(prefix), event),
            });
        match read {
            Ok((Ok(plain), event)) => Ok((position, plain, event)),
            Ok((Err(prefix), _)) => Err(self.error(
                position,
                format!("the namespace prefix \"{prefix}\" is not declared"),
            )),
            Err(error) => Err(self.error(self.reader.error_position(), error.to_string())),
        }
    }

    /// Returns the next child of the element that is being read, or `None`
    /// at its end tag. Text, comments and processing instructions between the
    /// children are skipped.
    fn next_child(&mut self) -> Result<Option<Element<'i>>> {
        loop {
            let (position, plain, event) = self.next()?;
            let (start, empty) = match event {
                Event::Start(start) => (start, false),
                Event::Empty(start) => (start, true),
                Event::End(_) => return Ok(None),
                Event::Eof => return Err(self.error(position, "the document ends too early")),
                Event::DocType(_) => return Err(self.doctype(position)),
                _ => continue,
            };
            return Ok(Some(Element {
                start,
                empty,
                plain,
                position,
            }));
        }
    }

    fn doctype(&self, position: u64) -> Error {
        self.error(position, "a document type declaration is not accepted")
    }

    /// Skips the content and the end tag of an element.
    fn skip(&mut self, element: &Element<'i>) -> Result<()> {
        if element.empty {
            return Ok(());
        }
        match self.reader.read_to_end(element.start.name()) {
            Ok(_) => Ok(()),
            Err(error) => Err(self.error(self.reader.error_position(), error.to_string())),
        }
    }

    /// Reads the attributes `names` of an element. All of them are required.
    /// Other attributes are skipped.
    fn attributes<const N: usize>(
        &self,
        element: &Element<'i>,
        names: [&str; N],
    ) -> Result<[String; N]> {
        let mut values: [Option<String>; N] = std::array::from_fn(|_| None);
        for attribute in element.start.attributes() {
            let attribute =
                attribute.map_err(|error| self.error(element.position, error.to_string()))?;
            let value = attribute
                .normalized_value(XmlVersion::Implicit1_0)
                .map_err(|error| self.error(element.position, error.to_string()))?;
            if let Some(index) = names.iter().position(|name| *name == attribute.key.0) {
                values[index] = Some(value.into_owned());
            }
        }

        let mut result: [String; N] = std::array::from_fn(|_| String::new());
        for (index, value) in values.into_iter().enumerate() {
            result[index] = value.ok_or_else(|| {
                self.error(
                    element.position,
                    format!(
                        "<{}> has no {} attribute",
                        element.start.name().0,
                        names[index]
                    ),
                )
            })?;
        }
        Ok(result)
    }

    /// Reads the items named `item_name` of a list element into `items`.
    /// Other children are skipped.
    fn list<T>(
        &mut self,
        list: &Element<'i>,
        item_name: &str,
        items: &mut Vec<T>,
        mut read: impl FnMut(&mut Self, &Element<'i>) -> Result<T>,
    ) -> Result<()> {
        if list.empty {
            return Ok(());
        }
        while let Some(child) = self.next_child()? {
            if child.is(item_name) {
                items.push(read(self, &child)?);
            } else {
                self.skip(&child)?;
            }
        }
        Ok(())
    }

    fn hex(&self, element: &Element<'i>, name: &str, text: &str) -> Result<Vec<u8>> {
        hex::decode(text).map_err(|_| {
            self.error(
                element.position,
                format!("{name} is not a string of hex digit pairs: \"{text}\""),
            )
        })
    }

    fn document(mut self) -> Result<Vec<PatchDefinition>> {
        let root = loop {
            let (position, plain, event) = self.next()?;
            let (start, empty) = match event {
                Event::Start(start) => (start, false),
                Event::Empty(start) => (start, true),
                Event::Eof => return Err(self.error(position, "there is no root element")),
                Event::DocType(_) => return Err(self.doctype(position)),
                Event::Text(text) if is_xml_whitespace(&text) => continue,
                Event::Text(_) | Event::CData(_) | Event::GeneralRef(_) => {
                    return Err(self.error(position, "text before the root element"));
                }
                _ => continue,
            };
            break Element {
                start,
                empty,
                plain,
                position,
            };
        };
        if !root.is("PatchDefinitions") {
            return Err(self.error(root.position, "the root element is not <PatchDefinitions>"));
        }

        // Like XmlSerializer, stop at the end tag of the root element.
        let mut definitions = Vec::new();
        self.list(&root, "PatchDefinition", &mut definitions, Self::definition)?;
        Ok(definitions)
    }

    fn definition(&mut self, element: &Element<'i>) -> Result<PatchDefinition> {
        let [name] = self.attributes(element, ["Name"])?;
        let mut target_versions = Vec::new();
        if !element.empty {
            while let Some(child) = self.next_child()? {
                if child.is("TargetVersions") {
                    self.list(&child, "TargetVersion", &mut target_versions, Self::version)?;
                } else {
                    self.skip(&child)?;
                }
            }
        }
        Ok(PatchDefinition {
            name,
            target_versions,
        })
    }

    fn version(&mut self, element: &Element<'i>) -> Result<TargetVersion> {
        let [description] = self.attributes(element, ["Description"])?;
        let mut target_files = Vec::new();
        if !element.empty {
            while let Some(child) = self.next_child()? {
                if child.is("TargetFiles") {
                    self.list(&child, "TargetFile", &mut target_files, |parser, file| {
                        parser.target_file(file, 0)
                    })?;
                } else {
                    self.skip(&child)?;
                }
            }
        }
        Ok(TargetVersion {
            description,
            target_files,
        })
    }

    fn target_file(&mut self, element: &Element<'i>, depth: usize) -> Result<TargetFile> {
        if depth > MAX_OBSOLETE_DEPTH {
            return Err(self.error(element.position, "<Obsolete> is nested too deep"));
        }
        let [path, hash_original, hash_patched] =
            self.attributes(element, ["Path", "HashOriginal", "HashPatched"])?;
        let hash_original = self.hex(element, "HashOriginal", &hash_original)?;
        let hash_patched = self.hex(element, "HashPatched", &hash_patched)?;

        let mut patches = Vec::new();
        let mut obsolete = Vec::new();
        if !element.empty {
            while let Some(child) = self.next_child()? {
                if child.is("Patches") {
                    self.list(&child, "Patch", &mut patches, Self::patch)?;
                } else if child.is("Obsolete") {
                    self.list(&child, "TargetFile", &mut obsolete, |parser, file| {
                        parser.target_file(file, depth + 1)
                    })?;
                } else {
                    self.skip(&child)?;
                }
            }
        }
        Ok(TargetFile {
            // TargetFile.Path: _Path = value.TrimStart(['\\'])
            path: path.trim_start_matches('\\').to_owned(),
            hash_original,
            hash_patched,
            patches,
            obsolete,
        })
    }

    fn patch(&mut self, element: &Element<'i>) -> Result<Patch> {
        let [address, original_bytes, patched_bytes] =
            self.attributes(element, ["Address", "OriginalBytes", "PatchedBytes"])?;
        let patch = Patch {
            address: parse_address(&address).ok_or_else(|| {
                self.error(
                    element.position,
                    format!("Address is not a 32-bit hex number: \"{address}\""),
                )
            })?,
            original_bytes: self.hex(element, "OriginalBytes", &original_bytes)?,
            patched_bytes: self.hex(element, "PatchedBytes", &patched_bytes)?,
        };
        self.skip(element)?;
        Ok(patch)
    }
}

/// Returns whether `text` holds nothing but the white space of XML.
fn is_xml_whitespace(text: &str) -> bool {
    text.bytes()
        .all(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
}

fn strip_hex_prefix(text: &str) -> Option<&str> {
    text.strip_prefix("0x").or_else(|| text.strip_prefix("0X"))
}

/// Parses the `Address` of a patch as the C# does.
///
/// `Patch.AddressAsString` removes one leading `0x` and passes the rest to
/// `Convert.ToUInt32(text, 16)`. That function accepts a `+` sign and a `0x`
/// of its own before the digits, so `0x0x10` and `+10` are read as 0x10. It
/// accepts no white space, no `-` sign and no value above `FFFFFFFF`.
fn parse_address(text: &str) -> Option<u32> {
    let text = strip_hex_prefix(text).unwrap_or(text);
    let text = text.strip_prefix('+').unwrap_or(text);
    let digits = strip_hex_prefix(text).unwrap_or(text);
    // from_str_radix would accept a sign.
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<!-- a comment -->
<PatchDefinitions>
  <PatchDefinition Name="First">
    <TargetVersions>
      <TargetVersion Description="8.10.1">
        <TargetFiles>
          <TargetFile Path="\Windows\System32\a.dll" HashOriginal="00112233445566778899AABBCCDDEEFF00112233" HashPatched="ffeeddccbbaa99887766554433221100ffeeddcc">
            <Patches>
              <Patch Address="0x00000010" OriginalBytes="0102" PatchedBytes="A1B2" />
              <Patch Address="0x00000004" OriginalBytes="03" PatchedBytes="C3"></Patch>
            </Patches>
            <Obsolete>
              <TargetFile Path="Windows\System32\a.dll" HashOriginal="00" HashPatched="0A0B">
                <Patches>
                  <Patch Address="0x20" OriginalBytes="05" PatchedBytes="E5" />
                </Patches>
                <Obsolete />
              </TargetFile>
            </Obsolete>
          </TargetFile>
          <TargetFile Path="efi\boot\b.efi" HashOriginal="" HashPatched="">
            <Patches />
            <Obsolete />
          </TargetFile>
        </TargetFiles>
      </TargetVersion>
      <TargetVersion Description="8.10.2" />
    </TargetVersions>
  </PatchDefinition>
  <PatchDefinition Name="Second" />
</PatchDefinitions>
"#;

    fn message(result: Result<Vec<PatchDefinition>>) -> String {
        match result {
            Err(Error::Xml { message, .. }) => message,
            other => panic!("expected an XML error, got {other:?}"),
        }
    }

    #[test]
    fn reads_the_model() {
        let definitions = parse(SAMPLE).unwrap();
        assert_eq!(definitions.len(), 2);
        assert_eq!(definitions[1].name, "Second");
        assert!(definitions[1].target_versions.is_empty());

        let first = &definitions[0];
        assert_eq!(first.name, "First");
        assert_eq!(first.target_versions.len(), 2);
        assert_eq!(first.target_versions[1].description, "8.10.2");
        assert!(first.target_versions[1].target_files.is_empty());

        let version = &first.target_versions[0];
        assert_eq!(version.description, "8.10.1");
        assert_eq!(version.target_files.len(), 2);

        let file = &version.target_files[0];
        // The leading backslash is removed.
        assert_eq!(file.path, r"Windows\System32\a.dll");
        assert_eq!(file.hash_original[..4], [0x00, 0x11, 0x22, 0x33]);
        assert_eq!(file.hash_original.len(), 20);
        assert_eq!(file.hash_patched[..4], [0xFF, 0xEE, 0xDD, 0xCC]);
        // Patches keep the order of the document.
        assert_eq!(
            file.patches,
            [
                Patch {
                    address: 0x10,
                    original_bytes: vec![0x01, 0x02],
                    patched_bytes: vec![0xA1, 0xB2],
                },
                Patch {
                    address: 0x04,
                    original_bytes: vec![0x03],
                    patched_bytes: vec![0xC3],
                },
            ]
        );
        assert_eq!(file.obsolete.len(), 1);
        assert_eq!(file.obsolete[0].hash_patched, [0x0A, 0x0B]);
        assert_eq!(file.obsolete[0].patches[0].address, 0x20);
        assert!(file.obsolete[0].obsolete.is_empty());

        let empty = &version.target_files[1];
        assert_eq!(empty.path, r"efi\boot\b.efi");
        assert!(empty.hash_original.is_empty());
        assert!(empty.patches.is_empty());
        assert!(empty.obsolete.is_empty());
    }

    #[test]
    fn accepts_a_byte_order_mark() {
        let xml = format!("\u{FEFF}{SAMPLE}");
        assert_eq!(parse(&xml).unwrap().len(), 2);
    }

    #[test]
    fn skips_what_the_model_does_not_know() {
        let xml = r#"<PatchDefinitions Version="2">
  <Note>text <PatchDefinition Name="hidden" /></Note>
  <patchdefinition Name="wrong case" />
  <PatchDefinition Name="A" Extra="1">
    some text
    <Unknown><TargetVersions /></Unknown>
    <TargetVersions>
      <Other />
      <TargetVersion Description="1" Extra="x">
        <TargetFiles>
          <TargetFile Path="f" HashOriginal="00" HashPatched="01" Extra="&amp;">
            <Patches><Patch Address="0x1" OriginalBytes="00" PatchedBytes="01" Extra="y"><Inner /></Patch><Junk /></Patches>
          </TargetFile>
        </TargetFiles>
      </TargetVersion>
    </TargetVersions>
  </PatchDefinition>
</PatchDefinitions> trailing text is not read"#;
        let definitions = parse(xml).unwrap();
        assert_eq!(definitions.len(), 1);
        assert_eq!(definitions[0].name, "A");
        let file = &definitions[0].target_versions[0].target_files[0];
        assert_eq!(file.patches.len(), 1);
        assert!(file.obsolete.is_empty());
    }

    #[test]
    fn a_list_written_twice_is_one_list() {
        let xml = r#"<PatchDefinitions>
  <PatchDefinition Name="A">
    <TargetVersions><TargetVersion Description="1" /></TargetVersions>
    <TargetVersions><TargetVersion Description="2" /></TargetVersions>
  </PatchDefinition>
</PatchDefinitions>"#;
        let definitions = parse(xml).unwrap();
        let descriptions: Vec<&str> = definitions[0]
            .target_versions
            .iter()
            .map(|version| version.description.as_str())
            .collect();
        assert_eq!(descriptions, ["1", "2"]);
    }

    #[test]
    fn elements_in_a_namespace_are_not_the_model() {
        let xml = r#"<PatchDefinitions xmlns:x="urn:x">
  <x:PatchDefinition Name="A" />
  <PatchDefinition xmlns="urn:y" Name="B" />
  <PatchDefinition Name="C" />
</PatchDefinitions>"#;
        let definitions = parse(xml).unwrap();
        assert_eq!(definitions.len(), 1);
        assert_eq!(definitions[0].name, "C");

        let namespaced_root = r#"<PatchDefinitions xmlns="urn:x" />"#;
        assert!(message(parse(namespaced_root)).contains("root element"));
        let undeclared = r#"<PatchDefinitions><y:Note /></PatchDefinitions>"#;
        assert!(message(parse(undeclared)).contains("not declared"));
    }

    fn with_patch(attributes: &str) -> String {
        format!(
            r#"<PatchDefinitions><PatchDefinition Name="A"><TargetVersions><TargetVersion Description="1"><TargetFiles>
<TargetFile Path="f" HashOriginal="00" HashPatched="01"><Patches>
<Patch {attributes} />
</Patches></TargetFile></TargetFiles></TargetVersion></TargetVersions></PatchDefinition></PatchDefinitions>"#
        )
    }

    #[test]
    fn rejects_bad_fields() {
        let bad_digit = with_patch(r#"Address="0x1" OriginalBytes="0G" PatchedBytes="01""#);
        assert!(message(parse(&bad_digit)).contains("OriginalBytes"));
        let odd_length = with_patch(r#"Address="0x1" OriginalBytes="00" PatchedBytes="012""#);
        assert!(message(parse(&odd_length)).contains("PatchedBytes"));
        let bad_address = with_patch(r#"Address="0x1G" OriginalBytes="00" PatchedBytes="01""#);
        assert!(message(parse(&bad_address)).contains("Address"));
        let no_address = with_patch(r#"OriginalBytes="00" PatchedBytes="01""#);
        assert!(message(parse(&no_address)).contains("no Address attribute"));
        let no_bytes = with_patch(r#"Address="0x1" OriginalBytes="00""#);
        assert!(message(parse(&no_bytes)).contains("no PatchedBytes attribute"));

        let bad_hash = r#"<PatchDefinitions><PatchDefinition Name="A"><TargetVersions><TargetVersion Description="1"><TargetFiles>
<TargetFile Path="f" HashOriginal="0x00" HashPatched="01" />
</TargetFiles></TargetVersion></TargetVersions></PatchDefinition></PatchDefinitions>"#;
        match parse(bad_hash) {
            Err(Error::Xml { line, message }) => {
                assert_eq!(line, 2);
                assert!(message.contains("HashOriginal"));
            }
            other => panic!("expected an XML error, got {other:?}"),
        }

        let no_name = "<PatchDefinitions><PatchDefinition /></PatchDefinitions>";
        assert!(message(parse(no_name)).contains("no Name attribute"));
    }

    #[test]
    fn rejects_bad_documents() {
        assert!(message(parse("")).contains("no root element"));
        assert!(message(parse("<Other />")).contains("root element"));
        assert!(message(parse("text <PatchDefinitions />")).contains("before the root"));
        assert!(
            message(parse("<!DOCTYPE PatchDefinitions><PatchDefinitions />"))
                .contains("document type")
        );
        // Not well-formed.
        assert!(parse("<PatchDefinitions>").is_err());
        assert!(parse("<PatchDefinitions></Other>").is_err());
        assert!(
            parse("<PatchDefinitions><PatchDefinition Name=\"A\"></PatchDefinitions>").is_err()
        );
        assert!(
            parse("<PatchDefinitions><PatchDefinition Name=\"A\" Name=\"B\" /></PatchDefinitions>")
                .is_err()
        );
        assert!(parse("<PatchDefinitions><PatchDefinition Name=A /></PatchDefinitions>").is_err());
        assert!(
            parse("<PatchDefinitions><PatchDefinition Name=\"&unknown;\" /></PatchDefinitions>")
                .is_err()
        );
        assert!(parse("<PatchDefinitions").is_err());
    }

    #[test]
    fn rejects_deep_obsolete_nesting() {
        let mut xml = String::from(
            r#"<PatchDefinitions><PatchDefinition Name="A"><TargetVersions><TargetVersion Description="1"><TargetFiles>"#,
        );
        let depth = 5000;
        for _ in 0..depth {
            xml.push_str(r#"<TargetFile Path="f" HashOriginal="" HashPatched=""><Obsolete>"#);
        }
        for _ in 0..depth {
            xml.push_str("</Obsolete></TargetFile>");
        }
        xml.push_str(
            "</TargetFiles></TargetVersion></TargetVersions></PatchDefinition></PatchDefinitions>",
        );
        assert!(message(parse(&xml)).contains("nested too deep"));
    }

    #[test]
    fn parses_addresses_like_convert_to_uint32() {
        assert_eq!(parse_address("0x0023F0C4"), Some(0x0023_F0C4));
        assert_eq!(parse_address("0X1f"), Some(0x1F));
        assert_eq!(parse_address("10"), Some(0x10));
        assert_eq!(parse_address("FFFFFFFF"), Some(u32::MAX));
        assert_eq!(parse_address("0x00000000FFFFFFFF"), Some(u32::MAX));
        // Quirks of the C#: a second prefix and a plus sign are accepted.
        assert_eq!(parse_address("0x0x10"), Some(0x10));
        assert_eq!(parse_address("+10"), Some(0x10));
        assert_eq!(parse_address("0x+0x10"), Some(0x10));

        for bad in [
            "",
            "0x",
            "0x0x",
            "+",
            "-1",
            "0x-1",
            "++1",
            "0x0x0x10",
            " 10",
            "10 ",
            "1G",
            "100000000",
            "0x1_0",
        ] {
            assert_eq!(parse_address(bad), None, "{bad:?}");
        }
    }
}
