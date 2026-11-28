//! The checksum of a PNG's chunks and of a project file's entries: CRC-32 as both define it, counted a byte at a
//! time from a table.

use std::sync::OnceLock;

/// What each byte alone comes to: its bits through the polynomial, least significant first.
fn table() -> &'static [u32; 256] {
    static TABLE: OnceLock<[u32; 256]> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = [0u32; 256];
        for (byte, sum) in table.iter_mut().enumerate() {
            let mut value = byte as u32;
            for _ in 0..8 {
                value = if value & 1 == 0 {
                    value >> 1
                } else {
                    (value >> 1) ^ 0xEDB8_8320
                };
            }
            *sum = value;
        }
        table
    })
}

/// The checksum of `bytes` as PNG and ZIP define it: begun at all ones, each byte through the table, and taken
/// backwards at the end.
pub fn crc32(bytes: &[u8]) -> u32 {
    let table = table();
    let mut sum = 0xFFFF_FFFFu32;
    for &byte in bytes {
        sum = table[((sum ^ u32::from(byte)) & 0xFF) as usize] ^ (sum >> 8);
    }
    !sum
}

#[cfg(test)]
mod tests {
    use super::crc32;

    #[test]
    fn the_check_value_of_the_standard_is_what_it_comes_to() {
        // The sum the standard names for its ten digits, nothing's own sum, and thirty-two zero bytes': each
        // held against what Python's zlib says of the same bytes.
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(&[]), 0);
        assert_eq!(crc32(&[0; 32]), 0x190A_55AD);
    }

    #[test]
    fn every_byte_counts_where_it_stands() {
        let a = crc32(b"the same bytes");
        let b = crc32(b"the same byets");
        assert_ne!(a, b);
        assert_ne!(crc32(b"ab"), crc32(b"ba"));
    }
}
