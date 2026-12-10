//! The blobs zip Azure answers a batch read with (`azureDevOpsBlobZip.ts`). Azure streams entries with data
//! descriptors, so sizes come from the central directory; an archive this cannot read is `None` and the
//! caller falls back to per-file reads. Stored entries are copied, deflated ones raw-inflated (as
//! Node's `inflateRawSync`, without a CRC check); any other method, or an entry past the bounds, is
//! left out.

use std::io::Read;

use super::json::ItemContent;

const END_OF_CENTRAL_DIRECTORY: u32 = 0x0605_4b50;
const CENTRAL_DIRECTORY_ENTRY: u32 = 0x0201_4b50;
const LOCAL_FILE_HEADER: u32 = 0x0403_4b50;
const STORED: u16 = 0;
const DEFLATED: u16 = 8;
const ZIP64_MARKER: u32 = 0xffff_ffff;

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// `readBlobZip`: entries by lowercase name, in archive order (a repeated name keeps the last).
pub(super) fn read_blob_zip(
    zip: &[u8],
    max_entry: u64,
    max_total: u64,
) -> Option<Vec<(String, Vec<u8>)>> {
    // The end record is 22 bytes followed by a comment of at most 65,535.
    let last = zip.len().checked_sub(22)?;
    let lowest = last.saturating_sub(0xffff);
    let end = (lowest..=last)
        .rev()
        .find(|at| u32_at(zip, *at) == Some(END_OF_CENTRAL_DIRECTORY))?;
    let count = u16_at(zip, end + 10)?;
    let directory = u32_at(zip, end + 16)?;
    if count == 0xffff || directory == ZIP64_MARKER {
        return None;
    }
    let mut at = directory as usize;
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut total: u64 = 0;
    for _ in 0..usize::from(count) {
        if at + 46 > zip.len() || u32_at(zip, at)? != CENTRAL_DIRECTORY_ENTRY {
            return None;
        }
        let method = u16_at(zip, at + 10)?;
        let compressed = u32_at(zip, at + 20)?;
        let size = u32_at(zip, at + 24)?;
        let name_length = usize::from(u16_at(zip, at + 28)?);
        let local = u32_at(zip, at + 42)?;
        let name_bytes = zip.get(at + 46..at + 46 + name_length)?;
        let name = String::from_utf8_lossy(name_bytes).to_lowercase();
        at += 46
            + name_length
            + usize::from(u16_at(zip, at + 30)?)
            + usize::from(u16_at(zip, at + 32)?);
        if compressed == ZIP64_MARKER || size == ZIP64_MARKER || local == ZIP64_MARKER {
            return None;
        }
        let local = local as usize;
        if local + 30 > zip.len() || u32_at(zip, local)? != LOCAL_FILE_HEADER {
            return None;
        }
        let start = local
            + 30
            + usize::from(u16_at(zip, local + 26)?)
            + usize::from(u16_at(zip, local + 28)?);
        if start + compressed as usize > zip.len() {
            return None;
        }
        let size = u64::from(size);
        if size > max_entry || total + size > max_total {
            continue;
        }
        let data = &zip[start..start + compressed as usize];
        let bytes = match method {
            STORED => {
                if u64::from(compressed) != size {
                    return None;
                }
                data.to_vec()
            }
            DEFLATED => {
                let mut inflated = Vec::new();
                flate2::read::DeflateDecoder::new(data)
                    .take(max_entry + 1)
                    .read_to_end(&mut inflated)
                    .ok()?;
                if inflated.len() as u64 != size {
                    return None;
                }
                inflated
            }
            _ => continue,
        };
        total += size;
        entries.retain(|(held, _)| *held != name);
        entries.push((name, bytes));
    }
    Some(entries)
}

/// `blobContent`: the text an item read would give, or `None` where Azure decodes the bytes itself
/// (UTF-16, or text that is not UTF-8) and only that read is faithful.
pub(super) fn blob_content(bytes: &[u8]) -> Option<ItemContent> {
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        return None;
    }
    if bytes.contains(&0) {
        return Some(ItemContent {
            contents: String::new(),
            is_binary: true,
        });
    }
    let text = std::str::from_utf8(bytes).ok()?;
    Some(ItemContent {
        // TextDecoder drops a leading byte order mark.
        contents: text.strip_prefix('\u{feff}').unwrap_or(text).to_owned(),
        is_binary: false,
    })
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn archive(entries: &[(&str, &[u8], zip::CompressionMethod)]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, bytes, method) in entries {
            writer
                .start_file(
                    *name,
                    zip::write::SimpleFileOptions::default().compression_method(*method),
                )
                .unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn stored_and_deflated_entries_are_read_within_bounds() {
        let zip = archive(&[
            ("AAAA", b"hello\n", zip::CompressionMethod::Stored),
            ("bbbb", &b"x".repeat(1000), zip::CompressionMethod::Deflated),
            ("cccc", &b"y".repeat(50), zip::CompressionMethod::Stored),
        ]);
        let entries = read_blob_zip(&zip, 1000, 1010).unwrap();
        let names: Vec<&str> = entries.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["aaaa", "bbbb"]);
        assert_eq!(entries[1].1.len(), 1000);
        assert!(read_blob_zip(b"not a zip at all, definitely not", 10, 10).is_none());
    }

    #[test]
    fn blob_text_follows_azure() {
        assert_eq!(blob_content(&[0xff, 0xfe, 0x41, 0]), None);
        assert_eq!(blob_content(b"a\0b").map(|c| c.is_binary), Some(true));
        assert_eq!(blob_content(&[0xc3]), None);
        assert_eq!(
            blob_content("\u{feff}hi".as_bytes()).map(|c| c.contents),
            Some("hi".to_owned())
        );
    }
}
