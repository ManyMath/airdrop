//! CPIO archive utilities for AirDrop /Upload.
//!
//! AirDrop sends files via HTTP POST to /Upload with Content-Type
//! `application/x-cpio`. The archive uses the ODIN/newc (SVR4) CPIO format,
//! optionally gzip-compressed (when the receiver does not set SUPPORTS_DVZIP).
//!
//! This module wraps the `cpio` crate to provide simple archive
//! creation and extraction for AirDrop file transfers.

use std::io::{self, Cursor, Read, Write};

/// A file entry extracted from a CPIO archive.
#[derive(Debug, Clone)]
pub struct CpioEntry {
    /// Path of the file inside the archive (e.g. "./photo.jpg").
    pub path: String,
    /// File contents.
    pub data: Vec<u8>,
}

/// Create a CPIO archive (newc/SVR4 format) from a list of named files.
///
/// Each entry is a `(path, data)` pair. Paths should be relative with "./"
/// prefix to match Apple's convention (e.g. "./photo.jpg").
///
/// Returns the raw CPIO archive bytes (not gzip-compressed).
pub fn create_cpio_archive(entries: &[(&str, &[u8])]) -> io::Result<Vec<u8>> {
    let mut output = Vec::new();

    for (path, data) in entries {
        let builder = cpio::NewcBuilder::new(path)
            .mode(0o100644) // regular file
            .nlink(1);
        let writer = builder.write(&mut output, data.len() as u32);
        let mut writer = writer;
        writer.write_all(data)?;
        writer.finish()?;
    }

    // Write the CPIO trailer (marks end of archive).
    let trailer = cpio::NewcBuilder::new("TRAILER!!!")
        .nlink(1);
    let writer = trailer.write(&mut output, 0);
    writer.finish()?;

    Ok(output)
}

/// Extract all file entries from a CPIO archive (newc/SVR4 format).
///
/// Reads the archive and returns each non-trailer entry.
pub fn extract_cpio_archive(archive_data: &[u8]) -> io::Result<Vec<CpioEntry>> {
    let mut entries = Vec::new();
    let mut cursor = Cursor::new(archive_data);

    loop {
        // Try to read next entry; if we hit EOF or trailer, stop.
        let reader = match cpio::NewcReader::new(cursor) {
            Ok(r) => r,
            Err(e) => {
                // End of archive or parse error.
                let msg = format!("{}", e);
                if msg.contains("unexpected end") || msg.contains("EOF") {
                    break;
                }
                return Err(io::Error::new(io::ErrorKind::InvalidData, e));
            }
        };

        let name = reader.entry().name().to_string();

        // TRAILER!!! marks end of CPIO archive.
        if name == "TRAILER!!!" {
            break;
        }

        let mut data = Vec::new();
        let mut reader = reader;
        reader.read_to_end(&mut data)?;

        // finish() returns the underlying reader, positioned after this entry
        // (including any padding), ready to read the next entry.
        cursor = reader.finish()?;

        entries.push(CpioEntry {
            path: name,
            data,
        });
    }

    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_roundtrip_single_file() {
        let content = b"Hello, AirDrop!";
        let archive = create_cpio_archive(&[("./hello.txt", content.as_slice())]).unwrap();

        let entries = extract_cpio_archive(&archive).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, "./hello.txt");
        assert_eq!(entries[0].data, content);
    }

    #[test]
    fn test_roundtrip_multiple_files() {
        let files: Vec<(&str, &[u8])> = vec![
            ("./photo.jpg", b"fake-jpeg-data"),
            ("./document.pdf", b"fake-pdf-data"),
            ("./notes.txt", b"some text content"),
        ];
        let archive = create_cpio_archive(&files).unwrap();

        let entries = extract_cpio_archive(&archive).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].path, "./photo.jpg");
        assert_eq!(entries[0].data, b"fake-jpeg-data");
        assert_eq!(entries[1].path, "./document.pdf");
        assert_eq!(entries[2].path, "./notes.txt");
        assert_eq!(entries[2].data, b"some text content");
    }

    #[test]
    fn test_empty_archive() {
        let archive = create_cpio_archive(&[]).unwrap();
        let entries = extract_cpio_archive(&archive).unwrap();
        assert_eq!(entries.len(), 0);
    }
}
