//! AirDrop protocol message models.
//!
//! These structs represent the plist-encoded request and response bodies
//! exchanged over the AirDrop HTTPS endpoints:
//!
//! - POST /Discover  -- sender announces itself, receiver decides visibility
//! - POST /Ask       -- sender requests permission to send files
//! - POST /Upload    -- sender streams CPIO archive of files (no plist body)
//!
//! All plists use Apple's binary plist format. The `plist` crate handles
//! both binary and XML plist serialization via serde.
//!
//! Reference: opendrop (https://github.com/seemoo-lab/opendrop)

use plist::Data;
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// /Discover
// ---------------------------------------------------------------------------

/// Body of a POST /Discover request.
///
/// The sender provides its record data (a PKCS7-signed plist containing a
/// vCard with contact hashes) so the receiver can decide whether to reveal
/// itself.
///
/// Plist field names match Apple's protocol exactly.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoverRequest {
    /// PKCS7-signed CMS blob containing a plist with the sender's vCard.
    /// The vCard includes hashed contact identifiers.
    /// Optional: omitted when the receiver is set to "Everyone".
    #[serde(rename = "SenderRecordData")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender_record_data: Option<Data>,
}

/// Body of a POST /Discover response.
///
/// If the receiver is willing to be discovered, it returns its display name,
/// model, and media capabilities.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoverResponse {
    /// Human-readable device name (e.g. "John's MacBook Pro").
    #[serde(rename = "ReceiverComputerName")]
    pub receiver_computer_name: String,

    /// Apple model identifier (e.g. "MacBookPro18,1").
    #[serde(rename = "ReceiverModelName")]
    pub receiver_model_name: String,

    /// JSON-encoded media capabilities (what formats the receiver supports).
    /// Encoded as raw bytes in the plist.
    #[serde(rename = "ReceiverMediaCapabilities")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receiver_media_capabilities: Option<Data>,

    /// Receiver's own signed record data (returned when contacts-only mode
    /// and the receiver recognizes the sender).
    #[serde(rename = "ReceiverRecordData")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receiver_record_data: Option<Data>,
}

// ---------------------------------------------------------------------------
// /Ask
// ---------------------------------------------------------------------------

/// Metadata about a single file in the transfer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileMetadata {
    /// Display name of the file (e.g. "photo.jpg").
    #[serde(rename = "FileName")]
    pub file_name: String,

    /// Apple Uniform Type Identifier (e.g. "public.jpeg").
    #[serde(rename = "FileType")]
    pub file_type: String,

    /// Path inside the CPIO BOM archive (e.g. "./photo.jpg").
    #[serde(rename = "FileBomPath")]
    pub file_bom_path: String,

    /// Whether this entry is a directory.
    #[serde(rename = "FileIsDirectory")]
    pub file_is_directory: bool,

    /// Whether to convert media formats during transfer.
    #[serde(rename = "ConvertMediaFormats")]
    pub convert_media_formats: bool,
}

/// Body of a POST /Ask request.
///
/// The sender tells the receiver what it wants to send and asks for
/// permission.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AskRequest {
    /// Sender's display name.
    #[serde(rename = "SenderComputerName")]
    pub sender_computer_name: String,

    /// Bundle ID of the sending application (e.g. "com.apple.finder").
    #[serde(rename = "BundleID")]
    pub bundle_id: String,

    /// Sender's model identifier.
    #[serde(rename = "SenderModelName")]
    pub sender_model_name: String,

    /// Sender's mDNS service identifier.
    #[serde(rename = "SenderID")]
    pub sender_id: String,

    /// Whether to convert media formats.
    #[serde(rename = "ConvertMediaFormats")]
    pub convert_media_formats: bool,

    /// Sender's PKCS7-signed record data (optional).
    #[serde(rename = "SenderRecordData")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender_record_data: Option<Data>,

    /// List of files to be transferred.
    #[serde(rename = "Files")]
    pub files: Vec<FileMetadata>,

    /// JPEG2000-encoded file icon for the transfer prompt (optional).
    #[serde(rename = "FileIcon")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_icon: Option<Data>,
}

/// Body of a POST /Ask response.
///
/// The receiver either accepts or rejects the transfer. On acceptance,
/// the sender proceeds to /Upload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AskResponse {
    /// Receiver's display name.
    #[serde(rename = "ReceiverComputerName")]
    pub receiver_computer_name: String,

    /// Receiver's model identifier.
    #[serde(rename = "ReceiverModelName")]
    pub receiver_model_name: String,
}

// ---------------------------------------------------------------------------
// Receiver capability flags (advertised via mDNS TXT record)
// ---------------------------------------------------------------------------

/// Bitmask flags from opendrop's AirDropReceiverFlags.
///
/// These are advertised in the mDNS TXT record `flags` field and tell the
/// sender what the receiver supports.
#[allow(dead_code)]
pub mod receiver_flags {
    pub const SUPPORTS_URL: u32 = 0x01;
    pub const SUPPORTS_DVZIP: u32 = 0x02;
    pub const SUPPORTS_PIPELINING: u32 = 0x04;
    pub const SUPPORTS_MIXED_TYPES: u32 = 0x08;
    pub const SUPPORTS_UNKNOWN1: u32 = 0x10;
    pub const SUPPORTS_UNKNOWN2: u32 = 0x20;
    pub const SUPPORTS_IRIS: u32 = 0x40;
    pub const SUPPORTS_DISCOVER_MAYBE: u32 = 0x80;
    pub const SUPPORTS_UNKNOWN3: u32 = 0x100;
    pub const SUPPORTS_ASSET_BUNDLE: u32 = 0x200;

    /// Default flags as used by macOS sharingd.
    pub const DEFAULT: u32 = 0x3fb;
}

// ---------------------------------------------------------------------------
// Serialization helpers
// ---------------------------------------------------------------------------

/// Serialize a model to Apple binary plist format.
pub fn to_binary_plist<T: Serialize>(value: &T) -> Result<Vec<u8>, plist::Error> {
    let mut buf = Vec::new();
    plist::to_writer_binary(&mut buf, value)?;
    Ok(buf)
}

/// Deserialize a model from plist data (binary or XML).
pub fn from_plist<T: for<'de> Deserialize<'de>>(data: &[u8]) -> Result<T, plist::Error> {
    plist::from_bytes(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_discover_request_roundtrip() {
        let req = DiscoverRequest {
            sender_record_data: Some(Data::new(vec![0xDE, 0xAD, 0xBE, 0xEF])),
        };
        let bytes = to_binary_plist(&req).unwrap();
        let decoded: DiscoverRequest = from_plist(&bytes).unwrap();
        assert_eq!(
            decoded.sender_record_data.as_ref().unwrap().as_ref(),
            &[0xDE, 0xAD, 0xBE, 0xEF]
        );
    }

    #[test]
    fn test_discover_response_roundtrip() {
        let resp = DiscoverResponse {
            receiver_computer_name: "Test Mac".into(),
            receiver_model_name: "MacBookPro18,1".into(),
            receiver_media_capabilities: None,
            receiver_record_data: None,
        };
        let bytes = to_binary_plist(&resp).unwrap();
        let decoded: DiscoverResponse = from_plist(&bytes).unwrap();
        assert_eq!(decoded.receiver_computer_name, "Test Mac");
        assert_eq!(decoded.receiver_model_name, "MacBookPro18,1");
    }

    #[test]
    fn test_ask_request_roundtrip() {
        let req = AskRequest {
            sender_computer_name: "Sender Mac".into(),
            bundle_id: "com.apple.finder".into(),
            sender_model_name: "MacBookPro18,1".into(),
            sender_id: "aabbccddee".into(),
            convert_media_formats: false,
            sender_record_data: None,
            files: vec![FileMetadata {
                file_name: "photo.jpg".into(),
                file_type: "public.jpeg".into(),
                file_bom_path: "./photo.jpg".into(),
                file_is_directory: false,
                convert_media_formats: false,
            }],
            file_icon: None,
        };
        let bytes = to_binary_plist(&req).unwrap();
        let decoded: AskRequest = from_plist(&bytes).unwrap();
        assert_eq!(decoded.sender_computer_name, "Sender Mac");
        assert_eq!(decoded.files.len(), 1);
        assert_eq!(decoded.files[0].file_name, "photo.jpg");
    }

    #[test]
    fn test_ask_response_roundtrip() {
        let resp = AskResponse {
            receiver_computer_name: "Receiver Mac".into(),
            receiver_model_name: "iMac21,1".into(),
        };
        let bytes = to_binary_plist(&resp).unwrap();
        let decoded: AskResponse = from_plist(&bytes).unwrap();
        assert_eq!(decoded.receiver_computer_name, "Receiver Mac");
    }

    #[test]
    fn test_binary_plist_magic() {
        let req = DiscoverRequest {
            sender_record_data: None,
        };
        let bytes = to_binary_plist(&req).unwrap();
        // Apple binary plist starts with "bplist"
        assert!(bytes.starts_with(b"bplist"), "Expected binary plist magic");
    }
}
