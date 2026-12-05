//! The firmware of the device, which has none of its own: it is loaded into
//! the RAM of its FX2 after every plug-in (section 3).

/// The version of the images below. A device tells the version of what it
/// runs as its `bcdDevice`.
pub const VERSION: u16 = 0x0210;

/// From https://github.com/Ho-Ro/Hantek6022API, GPL: byte for byte those of
/// its tag 2.10.9, where their sources are.
pub const DSO6022BE: &str = include_str!("../firmware/dso6022be-firmware.hex");
pub const DSO6022BL: &str = include_str!("../firmware/dso6022bl-firmware.hex");

/// Bytes to write at an address of the RAM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub address: u16,
    pub data: Vec<u8>,
}

fn byte(line: &str, at: usize) -> Option<u8> {
    u8::from_str_radix(line.get(at..at + 2)?, 16).ok()
}

/// The data records of an Intel HEX file, up to its end record.
///
/// A line is `:LLAAAATT<data>CC`: the length of the data, the address, the
/// type, and a checksum that makes the sum of all bytes zero.
pub fn parse(hex: &str) -> Result<Vec<Record>, String> {
    let mut records = Vec::new();
    for (number, line) in hex.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let bad = |what: &str| format!("line {}: {}", number + 1, what);
        let digits = line.strip_prefix(':').ok_or_else(|| bad("no colon"))?;
        if digits.len() % 2 != 0 {
            return Err(bad("half a byte"));
        }
        let bytes = (0..digits.len() / 2)
            .map(|at| byte(digits, at * 2))
            .collect::<Option<Vec<u8>>>()
            .ok_or_else(|| bad("not hexadecimal"))?;
        if bytes.len() < 5 || bytes.len() != bytes[0] as usize + 5 {
            return Err(bad("wrong length"));
        }
        if bytes.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)) != 0 {
            return Err(bad("wrong checksum"));
        }
        match bytes[3] {
            0 => records.push(Record {
                address: u16::from_be_bytes([bytes[1], bytes[2]]),
                data: bytes[4..bytes.len() - 1].to_vec(),
            }),
            1 => return Ok(records),
            // The images of the 6022 are all within 64 kB and have no others.
            _ => return Err(bad("record type not known")),
        }
    }
    Err("no end record".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records() {
        let records = parse(":040000000200C63202\n:01000B0032C2\n:00000001FF\n").unwrap();
        assert_eq!(
            records,
            vec![
                Record {
                    address: 0,
                    data: vec![0x02, 0x00, 0xc6, 0x32]
                },
                Record {
                    address: 0x0b,
                    data: vec![0x32]
                },
            ]
        );
    }

    #[test]
    fn broken() {
        assert!(parse(":040000000200C63203\n:00000001FF\n").is_err());
        assert!(parse(":040000000200C63202\n").is_err());
        assert!(parse("040000000200C63202\n:00000001FF\n").is_err());
        assert!(parse(":0400000002\n:00000001FF\n").is_err());
        assert!(parse(":020000040000FA\n:00000001FF\n").is_err());
    }

    /// The images are for the RAM of the FX2, which ends at 0x3fff.
    #[test]
    fn images() {
        for image in [DSO6022BE, DSO6022BL] {
            let records = parse(image).unwrap();
            assert!(records.len() > 100);
            for record in records {
                assert!(record.address as usize + record.data.len() <= 0x4000);
            }
        }
    }
}
