//! The `Partitions.xml` format of WPinternals.
//!
//! The writer produces the same bytes as the C# `XmlSerializer` did on
//! Windows, so files written by either tool compare equal.

use quick_xml::Reader;
use quick_xml::events::Event;
use serde::Deserialize;
use wpi_bytes::Guid;

use crate::{Error, Partition, Result};

#[derive(Deserialize)]
struct XmlPartitions {
    #[serde(rename = "Partition", default)]
    partitions: Vec<XmlPartition>,
}

#[derive(Deserialize)]
struct XmlPartition {
    #[serde(rename = "Name")]
    name: Option<String>,
    #[serde(rename = "PartitionTypeGuid")]
    partition_type_guid: Option<String>,
    #[serde(rename = "PartitionGuid")]
    partition_guid: Option<String>,
    #[serde(rename = "FirstSector")]
    first_sector: Option<String>,
    #[serde(rename = "LastSector")]
    last_sector: Option<String>,
    #[serde(rename = "Attributes")]
    attributes: Option<String>,
}

fn parse_sector(field: &str, value: Option<&str>) -> Result<u64> {
    let Some(value) = value else {
        return Ok(0);
    };
    let text = value.trim();
    let digits = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Xml(format!(
            "{field} is not a hex number: {value:?}"
        )));
    }
    u64::from_str_radix(digits, 16)
        .map_err(|_| Error::Xml(format!("{field} does not fit in 64 bits: {value:?}")))
}

fn parse_guid(field: &str, value: Option<&str>) -> Result<Guid> {
    match value {
        None => Ok(Guid::EMPTY),
        Some(text) => text
            .parse()
            .map_err(|_| Error::Xml(format!("{field} is not a GUID: {text:?}"))),
    }
}

fn check_root(xml: &str) -> Result<()> {
    let mut reader = Reader::from_str(xml);
    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) | Ok(Event::Empty(element)) => {
                return if element.name().into_inner() == "Partitions" {
                    Ok(())
                } else {
                    Err(Error::Xml(
                        "the root element is not <Partitions>".to_owned(),
                    ))
                };
            }
            Ok(Event::Eof) => return Err(Error::Xml("the document is empty".to_owned())),
            Ok(_) => {}
            Err(e) => return Err(Error::Xml(e.to_string())),
        }
    }
}

/// Reads a partition list from `Partitions.xml` text.
///
/// Elements may come in any order. A missing sector or attribute reads as
/// zero and a missing GUID as the empty GUID, which the merge treats as
/// "not specified".
pub fn partitions_from_xml(xml: &str) -> Result<Vec<Partition>> {
    check_root(xml)?;
    let parsed: XmlPartitions =
        quick_xml::de::from_str(xml).map_err(|e| Error::Xml(e.to_string()))?;

    parsed
        .partitions
        .into_iter()
        .map(|entry| {
            let mut partition = Partition::named(entry.name.unwrap_or_default());
            partition.partition_type_guid =
                parse_guid("PartitionTypeGuid", entry.partition_type_guid.as_deref())?;
            partition.partition_guid =
                parse_guid("PartitionGuid", entry.partition_guid.as_deref())?;
            partition.set_first_sector(parse_sector("FirstSector", entry.first_sector.as_deref())?);
            partition.set_last_sector(parse_sector("LastSector", entry.last_sector.as_deref())?);
            partition.attributes = parse_sector("Attributes", entry.attributes.as_deref())?;
            Ok(partition)
        })
        .collect()
}

fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
}

/// Writes a partition list as `Partitions.xml` text: UTF-8, two-space
/// indentation, CRLF line ends and no trailing line break.
pub fn partitions_to_xml(partitions: &[Partition]) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n");
    if partitions.is_empty() {
        out.push_str("<Partitions />");
        return out;
    }

    out.push_str("<Partitions>\r\n");
    for partition in partitions {
        out.push_str("  <Partition>\r\n    <Name>");
        escape(&partition.name, &mut out);
        out.push_str("</Name>\r\n");
        out.push_str(&format!(
            "    <PartitionTypeGuid>{}</PartitionTypeGuid>\r\n",
            partition.partition_type_guid
        ));
        out.push_str(&format!(
            "    <PartitionGuid>{}</PartitionGuid>\r\n",
            partition.partition_guid
        ));
        out.push_str(&format!(
            "    <FirstSector>0x{:016X}</FirstSector>\r\n",
            partition.first_sector()
        ));
        out.push_str(&format!(
            "    <LastSector>0x{:016X}</LastSector>\r\n",
            partition.last_sector()
        ));
        out.push_str(&format!(
            "    <Attributes>0x{:016X}</Attributes>\r\n",
            partition.attributes
        ));
        out.push_str("  </Partition>\r\n");
    }
    out.push_str("</Partitions>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<Partition> {
        let mut dpp = Partition::with_sectors("DPP", 0x1000, 0x4FFF);
        dpp.partition_type_guid = "ebd0a0a2-b9e5-4433-87c0-68b6b72699c7".parse().unwrap();
        dpp.partition_guid = "4bee03d0-361a-4501-80fb-373d8a346f7b".parse().unwrap();
        dpp.attributes = 0x8000_0000_0000_0000;
        let mut fsg = Partition::with_sectors("MODEM_FSG", 0x5000, 0x5BFF);
        fsg.partition_type_guid = "638ff8e2-22c9-e33b-8f5d-0e81686a68cb".parse().unwrap();
        fsg.partition_guid = "33336b8a-3383-4757-9ffe-ff694b29c4b4".parse().unwrap();
        vec![dpp, fsg]
    }

    #[test]
    fn writes_the_format_of_the_original_tool() {
        let expected = concat!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n",
            "<Partitions>\r\n",
            "  <Partition>\r\n",
            "    <Name>DPP</Name>\r\n",
            "    <PartitionTypeGuid>ebd0a0a2-b9e5-4433-87c0-68b6b72699c7</PartitionTypeGuid>\r\n",
            "    <PartitionGuid>4bee03d0-361a-4501-80fb-373d8a346f7b</PartitionGuid>\r\n",
            "    <FirstSector>0x0000000000001000</FirstSector>\r\n",
            "    <LastSector>0x0000000000004FFF</LastSector>\r\n",
            "    <Attributes>0x8000000000000000</Attributes>\r\n",
            "  </Partition>\r\n",
            "  <Partition>\r\n",
            "    <Name>MODEM_FSG</Name>\r\n",
            "    <PartitionTypeGuid>638ff8e2-22c9-e33b-8f5d-0e81686a68cb</PartitionTypeGuid>\r\n",
            "    <PartitionGuid>33336b8a-3383-4757-9ffe-ff694b29c4b4</PartitionGuid>\r\n",
            "    <FirstSector>0x0000000000005000</FirstSector>\r\n",
            "    <LastSector>0x0000000000005BFF</LastSector>\r\n",
            "    <Attributes>0x0000000000000000</Attributes>\r\n",
            "  </Partition>\r\n",
            "</Partitions>"
        );
        assert_eq!(partitions_to_xml(&sample()), expected);
    }

    #[test]
    fn round_trips() {
        let partitions = sample();
        assert_eq!(
            partitions_from_xml(&partitions_to_xml(&partitions)).unwrap(),
            partitions
        );
        assert_eq!(
            partitions_from_xml(&partitions_to_xml(&[])).unwrap(),
            Vec::new()
        );
    }

    #[test]
    fn reads_partial_entries_in_any_order() {
        let xml = r#"<?xml version="1.0"?>
            <Partitions>
              <Partition>
                <LastSector>1FFF</LastSector>
                <Unknown>ignored</Unknown>
                <Name>A&amp;B</Name>
                <FirstSector>0X1000</FirstSector>
              </Partition>
              <Partition><Name>EFIESP</Name></Partition>
            </Partitions>"#;
        let partitions = partitions_from_xml(xml).unwrap();
        assert_eq!(partitions.len(), 2);
        assert_eq!(partitions[0].name, "A&B");
        assert_eq!(partitions[0].first_sector(), 0x1000);
        assert_eq!(partitions[0].last_sector(), 0x1FFF);
        assert!(partitions[0].partition_guid.is_empty());
        assert_eq!(partitions[1].name, "EFIESP");
        assert_eq!(partitions[1].last_sector(), 0);
    }

    #[test]
    fn escapes_names() {
        let xml = partitions_to_xml(&[Partition::named("A&B<C>")]);
        assert!(xml.contains("<Name>A&amp;B&lt;C&gt;</Name>"));
        assert_eq!(partitions_from_xml(&xml).unwrap()[0].name, "A&B<C>");
    }

    #[test]
    fn rejects_bad_documents() {
        for xml in [
            "",
            "not xml",
            "<Other><Partition><Name>X</Name></Partition></Other>",
            "<Partitions><Partition><FirstSector>xyz</FirstSector></Partition></Partitions>",
            "<Partitions><Partition><FirstSector>0x</FirstSector></Partition></Partitions>",
            "<Partitions><Partition><LastSector>0x10000000000000000</LastSector></Partition></Partitions>",
            "<Partitions><Partition><PartitionGuid>1234</PartitionGuid></Partition></Partitions>",
            "<Partitions><Partition>",
        ] {
            assert!(
                matches!(partitions_from_xml(xml), Err(Error::Xml(_))),
                "{xml:?}"
            );
        }
    }
}
