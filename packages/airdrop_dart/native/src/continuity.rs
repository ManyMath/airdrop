//! Apple Continuity protocol TLV parser.
//!
//! Apple BLE advertisements use manufacturer-specific data (company ID 0x004C)
//! encoded as a sequence of Type-Length-Value records. AirDrop uses type 0x05.

const AIRDROP_TYPE: u8 = 0x05;

pub struct ContinuityMessage {
    pub msg_type: u8,
    #[allow(dead_code)]
    pub payload: Vec<u8>,
}

/// Parses Apple Continuity TLV records from raw manufacturer data bytes.
/// The input should be the value bytes after the company ID (0x004C) has been
/// stripped by the BLE stack (btleplug already does this).
pub fn parse_tlv(data: &[u8]) -> Vec<ContinuityMessage> {
    let mut messages = Vec::new();
    let mut i = 0;
    while i + 1 < data.len() {
        let msg_type = data[i];
        let length = data[i + 1] as usize;
        i += 2;
        if i + length > data.len() {
            break;
        }
        messages.push(ContinuityMessage {
            msg_type,
            payload: data[i..i + length].to_vec(),
        });
        i += length;
    }
    messages
}

/// Returns `true` if the manufacturer data contains an AirDrop TLV (type 0x05).
pub fn contains_airdrop(data: &[u8]) -> bool {
    parse_tlv(data)
        .iter()
        .any(|m| m.msg_type == AIRDROP_TYPE && valid_airdrop_payload(&m.payload))
}

fn valid_airdrop_payload(payload: &[u8]) -> bool {
    if payload.len() < 18 || payload[17] != 0 {
        return false;
    }
    match payload[8] {
        1 => payload[..8].iter().all(|&byte| byte == 0),
        3 => payload[0] == 0x40 && payload[4..8].iter().all(|&byte| byte == 0),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_airdrop_tlv() {
        // type=0x05 len=0x12 followed by 18 bytes of AirDrop payload
        let mut data = vec![0x05, 0x12];
        let mut payload = [0u8; 18];
        payload[8] = 1;
        data.extend_from_slice(&payload);
        let msgs = parse_tlv(&data);
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].msg_type, AIRDROP_TYPE);
        assert_eq!(msgs[0].payload.len(), 18);
        assert!(contains_airdrop(&data));
    }

    #[test]
    fn non_airdrop_data() {
        // Nearby Info type=0x10 len=0x01 payload=0x03
        let data = vec![0x10, 0x01, 0x03];
        assert!(!contains_airdrop(&data));
    }

    #[test]
    fn empty_data() {
        assert!(!contains_airdrop(&[]));
    }

    #[test]
    fn truncated_tlv() {
        let data = vec![0x05, 0x12, 0x00, 0x00];
        let msgs = parse_tlv(&data);
        assert!(msgs.is_empty());
    }

    #[test]
    fn rejects_malformed_or_unknown_airdrop_layouts() {
        let mut data = vec![0x05, 0x12];
        data.extend_from_slice(&[0u8; 18]);
        assert!(!contains_airdrop(&data));

        data[2] = 0x40;
        data[10] = 3;
        data[19] = 1;
        assert!(!contains_airdrop(&data));
    }

    #[test]
    fn multiple_tlv_records() {
        // Nearby Info + AirDrop
        let mut data = vec![0x10, 0x01, 0x03]; // Nearby Info
        data.push(0x05);
        data.push(0x12);
        let mut payload = [0u8; 18];
        payload[8] = 1;
        data.extend_from_slice(&payload); // AirDrop
        assert!(contains_airdrop(&data));
        assert_eq!(parse_tlv(&data).len(), 2);
    }
}
