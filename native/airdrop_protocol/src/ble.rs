//! AirDrop BLE advertisement payload builder.
//!
//! AirDrop uses Apple's Continuity protocol over BLE for passive discovery.
//! The advertisement is embedded in a Manufacturer Specific Data AD structure
//! (type 0xFF) with Apple's company ID (0x004C).
//!
//! Inside the manufacturer data, Apple uses a TLV (Type-Length-Value) format
//! for "Continuity messages". AirDrop is type 0x05.
//!
//! ## AirDrop TLV payload (18 bytes, length = 0x12):
//!
//! | Offset | Size | Field           | Description                        |
//! |--------|------|-----------------|------------------------------------|
//! | 0      | 8    | Zeros           | Fixed 0x00 padding                 |
//! | 8      | 1    | Version         | 0x01                               |
//! | 9      | 2    | AppleID hash    | First 2 bytes of SHA-256(AppleID)  |
//! | 11     | 2    | Phone hash      | First 2 bytes of SHA-256(Phone)    |
//! | 13     | 2    | Email hash      | First 2 bytes of SHA-256(Email)    |
//! | 15     | 2    | Email2 hash     | First 2 bytes of SHA-256(Email2)   |
//! | 17     | 1    | Zero            | Fixed 0x00 terminator              |
//!
//! Reference: https://github.com/furiousMAC/continuity/blob/master/messages/airdrop.md

use crate::contact::contact_hash;

/// Apple's Bluetooth company identifier (little-endian: 0x4C00).
pub const APPLE_COMPANY_ID: [u8; 2] = [0x4C, 0x00];

/// AirDrop Continuity message type.
pub const AIRDROP_TYPE: u8 = 0x05;

/// AirDrop Continuity message payload length.
pub const AIRDROP_LENGTH: u8 = 0x12;

/// AirDrop protocol version.
pub const AIRDROP_VERSION: u8 = 0x01;

/// Build the AirDrop portion of the BLE Continuity TLV payload.
///
/// `contacts` should contain 0-4 identifiers in this order:
///   [0] = Apple ID
///   [1] = Phone number
///   [2] = Email
///   [3] = Email 2
///
/// Missing slots are filled with zero hashes (0x0000).
///
/// Returns the complete Manufacturer Specific Data content (after the AD
/// type byte), including Apple company ID and the AirDrop TLV.
pub fn build_airdrop_ble_payload(contacts: &[&str]) -> Vec<u8> {
    // Compute hashes, padding with zeros for missing contacts.
    let mut hashes = [[0u8; 2]; 4];
    for (i, id) in contacts.iter().enumerate().take(4) {
        if !id.is_empty() {
            hashes[i] = contact_hash(id);
        }
    }

    let mut payload = Vec::with_capacity(2 + 2 + 18); // company_id + TLV header + data

    // Apple company identifier (little-endian).
    payload.extend_from_slice(&APPLE_COMPANY_ID);

    // Continuity TLV: Type + Length.
    payload.push(AIRDROP_TYPE);
    payload.push(AIRDROP_LENGTH);

    // 8 bytes of zeros (prefix padding).
    payload.extend_from_slice(&[0x00; 8]);

    // Version byte.
    payload.push(AIRDROP_VERSION);

    // Contact hashes: AppleID, Phone, Email, Email2.
    for hash in &hashes {
        payload.extend_from_slice(hash);
    }

    // Trailing zero byte.
    payload.push(0x00);

    payload
}

/// Build a complete BLE Advertising Data (AD) structure for AirDrop.
///
/// This returns the full AD element with:
/// - Length byte
/// - AD type 0xFF (Manufacturer Specific Data)
/// - Apple company ID + AirDrop TLV payload
///
/// This can be inserted directly into a BLE advertisement packet.
pub fn build_airdrop_ad_structure(contacts: &[&str]) -> Vec<u8> {
    let mfr_data = build_airdrop_ble_payload(contacts);

    let mut ad = Vec::with_capacity(2 + mfr_data.len());
    ad.push((1 + mfr_data.len()) as u8); // Length: AD type + data
    ad.push(0xFF); // AD type: Manufacturer Specific Data
    ad.extend_from_slice(&mfr_data);

    ad
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_payload_length() {
        let payload = build_airdrop_ble_payload(&[]);
        // 2 (company) + 2 (TLV header) + 18 (AirDrop data) = 22 bytes
        assert_eq!(payload.len(), 22);
    }

    #[test]
    fn test_payload_structure() {
        let payload = build_airdrop_ble_payload(&[]);

        // Apple company ID
        assert_eq!(payload[0], 0x4C);
        assert_eq!(payload[1], 0x00);

        // AirDrop TLV type and length
        assert_eq!(payload[2], 0x05);
        assert_eq!(payload[3], 0x12);

        // 8 zero bytes
        assert_eq!(&payload[4..12], &[0u8; 8]);

        // Version
        assert_eq!(payload[12], 0x01);

        // With no contacts, all hashes should be zero
        assert_eq!(&payload[13..21], &[0u8; 8]);

        // Trailing zero
        assert_eq!(payload[21], 0x00);
    }

    #[test]
    fn test_payload_with_contacts() {
        let payload = build_airdrop_ble_payload(&[
            "user@icloud.com",  // Apple ID
            "15551234567",      // Phone
            "user@example.com", // Email
        ]);

        // Hashes at offsets 13-14, 15-16, 17-18 should be non-zero
        let appleid_hash = &payload[13..15];
        let phone_hash = &payload[15..17];
        let email_hash = &payload[17..19];
        let email2_hash = &payload[19..21];

        // Apple ID, phone, and email hashes should be populated
        assert_ne!(appleid_hash, &[0u8; 2]);
        assert_ne!(phone_hash, &[0u8; 2]);
        assert_ne!(email_hash, &[0u8; 2]);

        // Email2 was not provided, should be zero
        assert_eq!(email2_hash, &[0u8; 2]);
    }

    #[test]
    fn test_ad_structure() {
        let ad = build_airdrop_ad_structure(&[]);
        // AD length byte + 0xFF type + 22 bytes payload = 24 total
        assert_eq!(ad.len(), 24);
        assert_eq!(ad[0], 23); // length = type + payload
        assert_eq!(ad[1], 0xFF); // Manufacturer Specific Data
    }
}
