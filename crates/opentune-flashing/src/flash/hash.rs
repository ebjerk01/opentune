//! Tiny dependency-free hashing helpers.
//!
//! The resumable checkpoint stores a strong hash of the *intended* payload so a
//! resume can never apply a different image to a region than the one the
//! checkpoint was created for. SHA-256 is used for that guarantee; CRC-32 is
//! kept for the cheap integrity tag on the on-disk backup sidecar.

/// CRC-32 (IEEE), matching the vault sidecar tag.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

pub use opentune_core::hash::{hex, sha256, sha256_hex};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_vector() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }
}
