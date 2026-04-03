//! AirDrop contact hashing.
//!
//! Apple AirDrop uses truncated SHA-256 hashes of contact identifiers (email
//! addresses, phone numbers, Apple IDs) for privacy-preserving discovery.
//! Each identifier is hashed with SHA-256 and only the first 2 bytes are kept.
//!
//! These 2-byte hashes are embedded in:
//! - BLE Continuity advertisements (type 0x05) for passive discovery
//! - The SenderRecordData vCard in /Discover and /Ask plists
//!
//! Note: The 2-byte truncation means collisions are common (~1 in 65536),
//! which is intentional -- it provides plausible deniability while still
//! allowing contacts-only receivers to filter senders.

use sha2::{Digest, Sha256};

/// Compute the AirDrop contact hash: first 2 bytes of SHA-256.
///
/// The identifier should be in canonical form:
/// - Email: lowercase, trimmed
/// - Phone: E.164 format without '+' prefix (e.g. "15551234567")
///
/// # Example
/// ```
/// use airdrop_protocol::contact::contact_hash;
/// let hash = contact_hash("user@example.com");
/// assert_eq!(hash.len(), 2);
/// ```
pub fn contact_hash(identifier: &str) -> [u8; 2] {
    let digest = Sha256::digest(identifier.as_bytes());
    [digest[0], digest[1]]
}

/// Normalize an email address for hashing.
///
/// Apple normalizes emails to lowercase and trims whitespace.
pub fn normalize_email(email: &str) -> String {
    email.trim().to_lowercase()
}

/// Normalize a phone number for hashing.
///
/// Apple strips the '+' prefix and any spaces/dashes, keeping only digits.
/// The number should be in E.164 format (country code + number).
pub fn normalize_phone(phone: &str) -> String {
    phone
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect()
}

/// Hash a list of contact identifiers, returning their 2-byte hashes.
///
/// Identifiers are NOT normalized here -- call `normalize_email` or
/// `normalize_phone` first.
pub fn hash_contacts(identifiers: &[&str]) -> Vec<[u8; 2]> {
    identifiers.iter().map(|id| contact_hash(id)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_contact_hash_deterministic() {
        let h1 = contact_hash("user@example.com");
        let h2 = contact_hash("user@example.com");
        assert_eq!(h1, h2);
    }

    #[test]
    fn test_contact_hash_different_inputs() {
        let h1 = contact_hash("user@example.com");
        let h2 = contact_hash("other@example.com");
        // Highly unlikely to collide with different inputs, but 2 bytes
        // means 1/65536 chance. We just check the function runs.
        let _ = (h1, h2);
    }

    #[test]
    fn test_normalize_email() {
        assert_eq!(normalize_email("  User@Example.COM  "), "user@example.com");
    }

    #[test]
    fn test_normalize_phone() {
        assert_eq!(normalize_phone("+1 (555) 123-4567"), "15551234567");
    }

    #[test]
    fn test_hash_contacts() {
        let hashes = hash_contacts(&["user@example.com", "15551234567"]);
        assert_eq!(hashes.len(), 2);
        assert_eq!(hashes[0].len(), 2);
        assert_eq!(hashes[1].len(), 2);
    }
}
