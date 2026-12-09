//! Reading the icon names from an app bundle's Info.plist (XML or binary).

use super::*;

pub(super) fn read_info_plist_icon_names(
    contents_dir: &Path,
    allow_subprocess: bool,
) -> Vec<String> {
    let info_plist = contents_dir.join("Info.plist");
    let Ok(bytes) = read_bounded_no_follow(&info_plist, MAX_INFO_PLIST_BYTES) else {
        return Vec::new();
    };
    if bytes.starts_with(b"bplist00") {
        #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
        let mut names = parse_bplist_icon_names(&bytes);
        #[cfg(target_os = "macos")]
        if names.is_empty()
            && allow_subprocess
            && let Some(xml) = convert_plist_via_plutil(&info_plist)
        {
            names = parse_xml_plist_icon_names(&xml);
        }
        let _ = allow_subprocess;
        return names;
    }
    let xml = String::from_utf8_lossy(&bytes);
    parse_xml_plist_icon_names(&xml)
}

/// Extracts `CFBundleIconFile` and `CFBundleIconName` values from an XML `Info.plist`.
pub fn parse_xml_plist_icon_names(xml: &str) -> Vec<String> {
    let mut icon_file = None;
    let mut icon_name = None;

    let mut cursor = xml;
    while let Some(key_start) = cursor.find("<key>") {
        let after_key = &cursor[key_start + 5..];
        let Some(key_end) = after_key.find("</key>") else {
            break;
        };
        let key = unescape_xml_entities(after_key[..key_end].trim());
        let after_close = &after_key[key_end + 6..];
        cursor = after_close;

        if key != "CFBundleIconFile" && key != "CFBundleIconName" {
            continue;
        }
        let trimmed = after_close.trim_start();
        if let Some(rest) = trimmed.strip_prefix("<string>")
            && let Some(end) = rest.find("</string>")
        {
            let value = unescape_xml_entities(rest[..end].trim());
            if !value.is_empty() {
                if key == "CFBundleIconFile" && icon_file.is_none() {
                    icon_file = Some(value);
                } else if key == "CFBundleIconName" && icon_name.is_none() {
                    icon_name = Some(value);
                }
            }
        }
    }

    let mut out = Vec::new();
    if let Some(v) = icon_file {
        out.push(v);
    }
    if let Some(v) = icon_name
        && !out.contains(&v)
    {
        out.push(v);
    }
    out
}

pub(super) fn unescape_xml_entities(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_string();
    }
    raw.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

/// Pure-Rust bounds-checked `bplist00` top-level dictionary reader for `CFBundleIconFile` and
/// `CFBundleIconName`.
pub fn parse_bplist_icon_names(data: &[u8]) -> Vec<String> {
    if data.len() < 40 || !data.starts_with(b"bplist00") {
        return Vec::new();
    }
    let trailer = &data[data.len() - 32..];
    let offset_int_size = trailer[6] as usize;
    let object_ref_size = trailer[7] as usize;
    let num_objects = u64::from_be_bytes(trailer[8..16].try_into().unwrap_or([0; 8])) as usize;
    let top_object = u64::from_be_bytes(trailer[16..24].try_into().unwrap_or([0; 8])) as usize;
    let offset_table_offset =
        u64::from_be_bytes(trailer[24..32].try_into().unwrap_or([0; 8])) as usize;

    if !(1..=8).contains(&offset_int_size)
        || !(1..=8).contains(&object_ref_size)
        || num_objects == 0
        || num_objects > MAX_BPLIST_OBJECTS
        || top_object >= num_objects
    {
        return Vec::new();
    }
    let Some(table_bytes) = num_objects.checked_mul(offset_int_size) else {
        return Vec::new();
    };
    let Some(table_end) = offset_table_offset.checked_add(table_bytes) else {
        return Vec::new();
    };
    if table_end > data.len() - 32 || offset_table_offset < 8 {
        return Vec::new();
    }

    let read_be_usize = |slice: &[u8]| -> Option<usize> {
        let mut val: u64 = 0;
        for &b in slice {
            val = (val << 8) | u64::from(b);
        }
        usize::try_from(val).ok()
    };

    let object_offset = |idx: usize| -> Option<usize> {
        if idx >= num_objects {
            return None;
        }
        let start = offset_table_offset.checked_add(idx.checked_mul(offset_int_size)?)?;
        let end = start.checked_add(offset_int_size)?;
        let off = read_be_usize(data.get(start..end)?)?;
        if off < 8 || off >= offset_table_offset {
            return None;
        }
        Some(off)
    };

    let read_count = |mut pos: usize, low_nibble: u8| -> Option<(usize, usize)> {
        if low_nibble != 0x0F {
            return Some((usize::from(low_nibble), pos));
        }
        let int_marker = *data.get(pos)?;
        pos = pos.checked_add(1)?;
        if (int_marker & 0xF0) != 0x10 {
            return None;
        }
        let byte_count = 1usize.checked_shl(u32::from(int_marker & 0x0F))?;
        if byte_count > 8 {
            return None;
        }
        let end = pos.checked_add(byte_count)?;
        let n = read_be_usize(data.get(pos..end)?)?;
        Some((n, end))
    };

    let read_string = |idx: usize| -> Option<String> {
        let pos = object_offset(idx)?;
        let marker = *data.get(pos)?;
        let kind = marker & 0xF0;
        let (len, start) = read_count(pos.checked_add(1)?, marker & 0x0F)?;
        if len > 1024 {
            return None;
        }
        match kind {
            0x50 => {
                // ASCII string
                let end = start.checked_add(len)?;
                let raw = data.get(start..end)?;
                Some(String::from_utf8_lossy(raw).into_owned())
            }
            0x60 => {
                // UTF-16BE string
                let byte_len = len.checked_mul(2)?;
                let end = start.checked_add(byte_len)?;
                let raw = data.get(start..end)?;
                let units: Vec<u16> = raw
                    .chunks_exact(2)
                    .map(|c| u16::from_be_bytes([c[0], c[1]]))
                    .collect();
                String::from_utf16(&units).ok()
            }
            _ => None,
        }
    };

    let Some(top_pos) = object_offset(top_object) else {
        return Vec::new();
    };
    let Some(&top_marker) = data.get(top_pos) else {
        return Vec::new();
    };
    if (top_marker & 0xF0) != 0xD0 {
        return Vec::new();
    }
    let Some((pair_count, refs_start)) = read_count(top_pos + 1, top_marker & 0x0F) else {
        return Vec::new();
    };
    if pair_count > MAX_BPLIST_OBJECTS {
        return Vec::new();
    }
    let Some(vals_start) = pair_count
        .checked_mul(object_ref_size)
        .and_then(|n| refs_start.checked_add(n))
    else {
        return Vec::new();
    };

    let mut icon_file = None;
    let mut icon_name = None;
    for i in 0..pair_count {
        let Some(k_pos) = i
            .checked_mul(object_ref_size)
            .and_then(|n| refs_start.checked_add(n))
        else {
            break;
        };
        let Some(v_pos) = i
            .checked_mul(object_ref_size)
            .and_then(|n| vals_start.checked_add(n))
        else {
            break;
        };
        let Some(k_ref) = data
            .get(k_pos..k_pos + object_ref_size)
            .and_then(read_be_usize)
        else {
            break;
        };
        let Some(v_ref) = data
            .get(v_pos..v_pos + object_ref_size)
            .and_then(read_be_usize)
        else {
            break;
        };
        let Some(key) = read_string(k_ref) else {
            continue;
        };
        if key == "CFBundleIconFile" && icon_file.is_none() {
            icon_file = read_string(v_ref).filter(|s| !s.trim().is_empty());
        } else if key == "CFBundleIconName" && icon_name.is_none() {
            icon_name = read_string(v_ref).filter(|s| !s.trim().is_empty());
        }
    }

    let mut out = Vec::new();
    if let Some(v) = icon_file {
        out.push(v);
    }
    if let Some(v) = icon_name
        && !out.contains(&v)
    {
        out.push(v);
    }
    out
}
