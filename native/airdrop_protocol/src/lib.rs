//! AirDrop application-layer protocol library.
//!
//! Implements the HTTPS-level protocol used by Apple AirDrop:
//! - Contact hashing (SHA-256 truncated to 2 bytes)
//! - Discovery, Ask, and Upload request/response models (Apple plist)
//! - CPIO archive creation and extraction (used for /Upload)
//! - BLE advertisement payload construction (Continuity type 0x05)
//!
//! This crate is transport-agnostic: it does not depend on AWDL, BLE, or
//! any particular HTTP server/client.

pub mod ble;
pub mod contact;
pub mod cpio_util;
pub mod models;
