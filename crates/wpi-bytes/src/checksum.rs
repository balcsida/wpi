//! Checksums and CRCs used by the image formats and the Qualcomm framing.

/// Two's-complement 8-bit checksum: the value that makes the byte sum zero.
/// Mirrors `ByteOperations.CalculateChecksum8`.
pub fn checksum8(data: &[u8]) -> u8 {
    let sum = data.iter().fold(0u8, |acc, &b| acc.wrapping_add(b));
    0u8.wrapping_sub(sum)
}

/// Two's-complement 16-bit checksum over little-endian words. A trailing odd
/// byte is ignored, as in `ByteOperations.CalculateChecksum16`.
pub fn checksum16(data: &[u8]) -> u16 {
    let sum = data.as_chunks::<2>().0.iter().fold(0u16, |acc, pair| {
        acc.wrapping_add(u16::from_le_bytes(*pair))
    });
    0u16.wrapping_sub(sum)
}

const fn crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

const CRC32_TABLE: [u32; 256] = crc32_table();

/// CRC-32 as used by GPT (reflected polynomial 0xEDB88320, initial value and
/// final XOR of all ones). Mirrors `ByteOperations.CRC32`.
pub fn crc32(data: &[u8]) -> u32 {
    let crc = data.iter().fold(u32::MAX, |crc, &b| {
        (crc >> 8) ^ CRC32_TABLE[((crc ^ u32::from(b)) & 0xFF) as usize]
    });
    !crc
}

const fn crc16_table() -> [u16; 256] {
    let mut table = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u16;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0x8408
            } else {
                crc >> 1
            };
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

const CRC16_TABLE: [u16; 256] = crc16_table();

/// The CRC-16 of Qualcomm's HDLC-style framing: reflected polynomial 0x8408,
/// initial value 0xFFFF, final XOR 0xFFFF (CRC-16/X-25).
///
/// `QualcommSerial.cs` builds its `CRC16` with these parameters and a
/// hard-coded table; the table generated here is identical.
pub fn crc16_x25(data: &[u8]) -> u16 {
    let crc = data.iter().fold(0xFFFFu16, |crc, &b| {
        (crc >> 8) ^ CRC16_TABLE[usize::from((crc ^ u16::from(b)) & 0xFF)]
    });
    crc ^ 0xFFFF
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksum8_makes_the_sum_zero() {
        assert_eq!(checksum8(&[]), 0);
        assert_eq!(checksum8(&[0x01, 0x02, 0x03]), 0xFA);
        let data = [0x12, 0xF0, 0xAB, 0x99];
        let sum = data
            .iter()
            .fold(checksum8(&data), |acc, &b| acc.wrapping_add(b));
        assert_eq!(sum, 0);
    }

    #[test]
    fn checksum16_ignores_a_trailing_byte() {
        assert_eq!(checksum16(&[]), 0);
        assert_eq!(checksum16(&[0x01, 0x00, 0x02, 0x00]), 0xFFFD);
        assert_eq!(checksum16(&[0x01, 0x00, 0x02, 0x00, 0x55]), 0xFFFD);
        assert_eq!(checksum16(&[0xFF, 0xFF, 0x02, 0x00]), 0xFFFF);
    }

    #[test]
    fn crc32_matches_the_standard_check_value() {
        assert_eq!(crc32(b""), 0);
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        // First and last entries of the table in ByteOperations.cs.
        assert_eq!(CRC32_TABLE[1], 0x7707_3096);
        assert_eq!(CRC32_TABLE[255], 0x2D02_EF8D);
    }

    #[test]
    fn crc16_matches_the_qualcomm_table() {
        // Entries of the table in QualcommSerial.cs.
        assert_eq!(CRC16_TABLE[1], 0x1189);
        assert_eq!(CRC16_TABLE[2], 0x2312);
        assert_eq!(CRC16_TABLE[128], 0x8408);
        assert_eq!(CRC16_TABLE[255], 0x0F78);
        assert_eq!(crc16_x25(b"123456789"), 0x906E);
    }

    #[test]
    fn crc16_frames_the_known_reset_packet() {
        // MassStorage.cs sends the pre-framed packet 7E 0A 00 00 B6 B5 7E:
        // payload 0A 00 00 followed by its CRC, low byte first.
        assert_eq!(crc16_x25(&[0x0A, 0x00, 0x00]), 0xB5B6);
    }
}
