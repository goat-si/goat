//! Content-based compiled binary structural validation for `outbound_upload_guard`.
//!
//! Security invariants:
//! - Format classification is driven strictly by validated content structure, never by filename or
//!   extension (so renaming a text secret to `.apk`, `.so`, or `.dex` never weakens scanning).
//! - Every compiled binary validator returns exact sorted, merged `binary_ranges` covered by
//!   validated binary structures; EVERY byte outside those ranges (both unreferenced interior gaps
//!   and trailing overlay bytes) is scanned with full text rules to defeat interior-gap and
//!   appended-data polyglots.
//! - DEX validation verifies the Adler-32 checksum, header size, endian tag, section table bounds,
//!   and `map_list` structure so minimal crafted headers cannot disguise text payloads.
//! - Wasm validation only places standard binary sections (IDs `1..=12`) into `binary_ranges`,
//!   leaving custom sections (`id == 0`) to full-text scanning.

/// Validated byte ranges covered by a recognized compiled binary structure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CompiledBinaryLayout {
    /// Sorted, merged half-open byte intervals `[start, end)` covered by validated binary
    /// structures. Bytes inside these ranges undergo `HighConfidenceOnly` scanning; every byte
    /// outside these ranges (interior gaps or trailing bytes) undergoes `AllText` scanning.
    pub(crate) binary_ranges: Vec<(usize, usize)>,
}

/// Quick prefix check indicating whether bytes start with a ZIP local header or empty-ZIP EOCD.
pub(crate) fn has_zip_magic(prefix: &[u8]) -> bool {
    prefix.starts_with(b"PK\x03\x04") || prefix.starts_with(b"PK\x05\x06")
}

/// Quick prefix check indicating whether an on-disk file may be a standalone compiled binary
/// worth structurally validating.
pub(crate) fn has_compiled_binary_magic(prefix: &[u8]) -> bool {
    if prefix.len() < 4 {
        return false;
    }
    prefix.starts_with(b"\x7fELF")
        || prefix.starts_with(b"dex\n")
        || prefix.starts_with(b"\0asm")
        || prefix.starts_with(b"MZ")
        || matches!(
            &prefix[0..4],
            [0xFE, 0xED, 0xFA, 0xCE]
                | [0xCE, 0xFA, 0xED, 0xFE]
                | [0xFE, 0xED, 0xFA, 0xCF]
                | [0xCF, 0xFA, 0xED, 0xFE]
                | [0xCA, 0xFE, 0xBA, 0xBE]
                | [0xCA, 0xFE, 0xBA, 0xBF]
                | [0x03, 0x00, 0x08, 0x00]
                | [0x02, 0x00, 0x0C, 0x00]
        )
}

/// Structurally validates whether `bytes` begins with a recognized compiled binary format.
/// Never consults filenames or extensions.
pub(crate) fn detect_compiled_binary(bytes: &[u8]) -> Option<CompiledBinaryLayout> {
    validate_dex(bytes)
        .or_else(|| validate_elf(bytes))
        .or_else(|| validate_macho(bytes))
        .or_else(|| validate_pe(bytes))
        .or_else(|| validate_wasm(bytes))
        .or_else(|| validate_android_res(bytes))
}

pub(crate) fn read_u16(bytes: &[u8], off: usize, le: bool) -> Option<u16> {
    let arr: [u8; 2] = bytes.get(off..off + 2)?.try_into().ok()?;
    Some(if le {
        u16::from_le_bytes(arr)
    } else {
        u16::from_be_bytes(arr)
    })
}

pub(crate) fn read_u32(bytes: &[u8], off: usize, le: bool) -> Option<u32> {
    let arr: [u8; 4] = bytes.get(off..off + 4)?.try_into().ok()?;
    Some(if le {
        u32::from_le_bytes(arr)
    } else {
        u32::from_be_bytes(arr)
    })
}

pub(crate) fn read_u64(bytes: &[u8], off: usize, le: bool) -> Option<u64> {
    let arr: [u8; 8] = bytes.get(off..off + 8)?.try_into().ok()?;
    Some(if le {
        u64::from_le_bytes(arr)
    } else {
        u64::from_be_bytes(arr)
    })
}

fn merge_ranges(mut ranges: Vec<(usize, usize)>, limit: usize) -> Vec<(usize, usize)> {
    ranges.retain(|&(s, e)| s < e && e <= limit);
    if ranges.is_empty() {
        return ranges;
    }
    ranges.sort_unstable_by_key(|&(s, _)| s);
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        if let Some(last) = merged.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
            continue;
        }
        merged.push((start, end));
    }
    merged
}

/// Computes standard RFC 1950 Adler-32 checksum (used in Android DEX header bytes 8..12).
pub(crate) fn adler32(bytes: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65_521;
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for chunk in bytes.chunks(5552) {
        for &byte in chunk {
            a += u32::from(byte);
            b += a;
        }
        a %= MOD_ADLER;
        b %= MOD_ADLER;
    }
    (b << 16) | a
}

fn validate_dex(bytes: &[u8]) -> Option<CompiledBinaryLayout> {
    const DEX_HEADER_SIZE: usize = 0x70;
    if bytes.len() < DEX_HEADER_SIZE
        || !bytes.starts_with(b"dex\n")
        || !bytes[4..7].iter().all(u8::is_ascii_digit)
        || bytes[7] != 0
    {
        return None;
    }
    let endian_raw = read_u32(bytes, 40, true)?;
    let le = match endian_raw {
        0x1234_5678 => true,
        0x7856_3412 => false,
        _ => return None,
    };
    let header_size = read_u32(bytes, 36, le)? as usize;
    if header_size != DEX_HEADER_SIZE {
        return None;
    }
    let file_size = read_u32(bytes, 32, le)? as usize;
    if file_size < DEX_HEADER_SIZE || file_size > bytes.len() {
        return None;
    }
    // Verify mandatory DEX Adler-32 checksum over bytes[12..file_size].
    let expected_checksum = read_u32(bytes, 8, le)?;
    if adler32(&bytes[12..file_size]) != expected_checksum {
        return None;
    }

    let mut ranges = vec![(0, DEX_HEADER_SIZE)];

    // Verify mandatory DEX map_list (offset, item count, header item, and map_list self-entry).
    let map_off = read_u32(bytes, 52, le)? as usize;
    if map_off < DEX_HEADER_SIZE || map_off.checked_add(4)? > file_size {
        return None;
    }
    let map_size = read_u32(bytes, map_off, le)? as usize;
    if !(2..=64).contains(&map_size) {
        return None;
    }
    let map_end = map_off
        .checked_add(4)?
        .checked_add(map_size.checked_mul(12)?)?;
    if map_end > file_size {
        return None;
    }
    let mut saw_header_item = false;
    let mut saw_map_list = false;
    for i in 0..map_size {
        let entry_off = map_off + 4 + i * 12;
        let item_type = read_u16(bytes, entry_off, le)?;
        let item_count = read_u32(bytes, entry_off + 4, le)?;
        let item_offset = read_u32(bytes, entry_off + 8, le)? as usize;
        if item_offset >= file_size {
            return None;
        }
        if item_type == 0x0000 && item_count == 1 && item_offset == 0 {
            saw_header_item = true;
        }
        if item_type == 0x1000 && item_count == 1 && item_offset == map_off {
            saw_map_list = true;
        }
    }
    if !saw_header_item || !saw_map_list {
        return None;
    }
    ranges.push((map_off, map_end));

    for (count_off, table_off, entry_size) in [
        (56, 60, 4usize),
        (64, 68, 4usize),
        (72, 76, 12usize),
        (80, 84, 8usize),
        (88, 92, 8usize),
        (96, 100, 32usize),
    ] {
        let count = read_u32(bytes, count_off, le)? as usize;
        let off = read_u32(bytes, table_off, le)? as usize;
        if count > 0 {
            let end = off.checked_add(count.checked_mul(entry_size)?)?;
            if off < DEX_HEADER_SIZE || end > file_size {
                return None;
            }
            ranges.push((off, end));
        }
    }
    let link_size = read_u32(bytes, 44, le)? as usize;
    let link_off = read_u32(bytes, 48, le)? as usize;
    if link_size > 0 {
        let end = link_off.checked_add(link_size)?;
        if link_off < DEX_HEADER_SIZE || end > file_size {
            return None;
        }
        ranges.push((link_off, end));
    }
    let data_size = read_u32(bytes, 104, le)? as usize;
    let data_off = read_u32(bytes, 108, le)? as usize;
    if data_size == 0 {
        return None;
    }
    let data_end = data_off.checked_add(data_size)?;
    if data_off < DEX_HEADER_SIZE || data_end > file_size {
        return None;
    }
    ranges.push((data_off, data_end));

    Some(CompiledBinaryLayout {
        binary_ranges: merge_ranges(ranges, file_size),
    })
}

fn validate_elf(bytes: &[u8]) -> Option<CompiledBinaryLayout> {
    if bytes.len() < 52 || !bytes.starts_with(b"\x7fELF") {
        return None;
    }
    let class = bytes[4];
    let le = match bytes[5] {
        1 => true,
        2 => false,
        _ => return None,
    };
    if bytes[6] != 1 {
        return None;
    }
    let e_type = read_u16(bytes, 16, le)?;
    let e_machine = read_u16(bytes, 18, le)?;
    let e_version = read_u32(bytes, 20, le)?;
    if !(1..=4).contains(&e_type) || e_machine == 0 || e_version != 1 {
        return None;
    }

    let (
        expected_ehsize,
        min_phentsize,
        min_shentsize,
        e_phoff,
        e_shoff,
        e_ehsize,
        e_phentsize,
        e_phnum,
        e_shentsize,
        e_shnum,
    ) = match class {
        1 => (
            52usize,
            32usize,
            40usize,
            usize::try_from(read_u32(bytes, 28, le)?).ok()?,
            usize::try_from(read_u32(bytes, 32, le)?).ok()?,
            read_u16(bytes, 40, le)? as usize,
            read_u16(bytes, 42, le)? as usize,
            read_u16(bytes, 44, le)? as usize,
            read_u16(bytes, 46, le)? as usize,
            read_u16(bytes, 48, le)? as usize,
        ),
        2 => {
            if bytes.len() < 64 {
                return None;
            }
            (
                64usize,
                56usize,
                64usize,
                usize::try_from(read_u64(bytes, 32, le)?).ok()?,
                usize::try_from(read_u64(bytes, 40, le)?).ok()?,
                read_u16(bytes, 52, le)? as usize,
                read_u16(bytes, 54, le)? as usize,
                read_u16(bytes, 56, le)? as usize,
                read_u16(bytes, 58, le)? as usize,
                read_u16(bytes, 60, le)? as usize,
            )
        }
        _ => return None,
    };

    if e_ehsize != expected_ehsize || (e_phnum == 0 && e_shnum == 0) {
        return None;
    }

    let mut ranges = vec![(0, expected_ehsize)];
    if e_phnum > 0 {
        if e_phentsize < min_phentsize {
            return None;
        }
        let ph_end = e_phoff.checked_add(e_phnum.checked_mul(e_phentsize)?)?;
        if ph_end > bytes.len() {
            return None;
        }
        ranges.push((e_phoff, ph_end));
        for i in 0..e_phnum {
            let base = e_phoff + i * e_phentsize;
            let (p_offset, p_filesz) = if class == 1 {
                (
                    read_u32(bytes, base + 4, le)? as usize,
                    read_u32(bytes, base + 16, le)? as usize,
                )
            } else {
                (
                    usize::try_from(read_u64(bytes, base + 8, le)?).ok()?,
                    usize::try_from(read_u64(bytes, base + 32, le)?).ok()?,
                )
            };
            let seg_end = p_offset.checked_add(p_filesz)?;
            if seg_end > bytes.len() {
                return None;
            }
            if p_filesz > 0 {
                ranges.push((p_offset, seg_end));
            }
        }
    }

    if e_shnum > 0 {
        if e_shentsize < min_shentsize {
            return None;
        }
        let sh_end = e_shoff.checked_add(e_shnum.checked_mul(e_shentsize)?)?;
        if sh_end > bytes.len() {
            return None;
        }
        ranges.push((e_shoff, sh_end));
        for i in 0..e_shnum {
            let base = e_shoff + i * e_shentsize;
            let sh_type = read_u32(bytes, base + 4, le)?;
            if sh_type == 8 {
                continue;
            }
            let (sh_offset, sh_size) = if class == 1 {
                (
                    read_u32(bytes, base + 16, le)? as usize,
                    read_u32(bytes, base + 20, le)? as usize,
                )
            } else {
                (
                    usize::try_from(read_u64(bytes, base + 24, le)?).ok()?,
                    usize::try_from(read_u64(bytes, base + 32, le)?).ok()?,
                )
            };
            let sec_end = sh_offset.checked_add(sh_size)?;
            if sec_end > bytes.len() {
                return None;
            }
            if sh_size > 0 {
                ranges.push((sh_offset, sec_end));
            }
        }
    }

    Some(CompiledBinaryLayout {
        binary_ranges: merge_ranges(ranges, bytes.len()),
    })
}

fn validate_macho(bytes: &[u8]) -> Option<CompiledBinaryLayout> {
    if bytes.len() < 28 {
        return None;
    }
    let magic_be = read_u32(bytes, 0, false)?;
    if magic_be == 0xCAFE_BABE || magic_be == 0xCAFE_BABF {
        return validate_fat_macho(bytes, magic_be == 0xCAFE_BABF);
    }
    validate_single_macho(bytes)
}

fn validate_fat_macho(bytes: &[u8], is_64: bool) -> Option<CompiledBinaryLayout> {
    let nfat_arch = read_u32(bytes, 4, false)? as usize;
    if !(1..=20).contains(&nfat_arch) {
        return None;
    }
    let entry_size = if is_64 { 32usize } else { 20usize };
    let header_end = 8usize.checked_add(nfat_arch.checked_mul(entry_size)?)?;
    if header_end > bytes.len() {
        return None;
    }
    let mut ranges = vec![(0, header_end)];
    for i in 0..nfat_arch {
        let base = 8 + i * entry_size;
        let (off, size) = if is_64 {
            (
                usize::try_from(read_u64(bytes, base + 8, false)?).ok()?,
                usize::try_from(read_u64(bytes, base + 16, false)?).ok()?,
            )
        } else {
            (
                read_u32(bytes, base + 8, false)? as usize,
                read_u32(bytes, base + 12, false)? as usize,
            )
        };
        let end = off.checked_add(size)?;
        if off < header_end || end > bytes.len() {
            return None;
        }
        let slice_layout = validate_single_macho(&bytes[off..end])?;
        for (s, e) in slice_layout.binary_ranges {
            ranges.push((off + s, off + e));
        }
    }
    Some(CompiledBinaryLayout {
        binary_ranges: merge_ranges(ranges, bytes.len()),
    })
}

fn validate_single_macho(bytes: &[u8]) -> Option<CompiledBinaryLayout> {
    if bytes.len() < 28 {
        return None;
    }
    let magic_be = read_u32(bytes, 0, false)?;
    let (is_64, le) = match magic_be {
        0xFEED_FACE => (false, false),
        0xCEFA_EDFE => (false, true),
        0xFEED_FACF => (true, false),
        0xCFFA_EDFE => (true, true),
        _ => return None,
    };
    let header_size = if is_64 { 32usize } else { 28usize };
    if bytes.len() < header_size {
        return None;
    }
    let filetype = read_u32(bytes, 12, le)?;
    if !(1..=12).contains(&filetype) {
        return None;
    }
    let ncmds = read_u32(bytes, 16, le)? as usize;
    let sizeofcmds = read_u32(bytes, 20, le)? as usize;
    let cmds_end = header_size.checked_add(sizeofcmds)?;
    if ncmds == 0 || cmds_end > bytes.len() {
        return None;
    }
    let mut cursor = header_size;
    let mut ranges = vec![(0, cmds_end)];
    for _ in 0..ncmds {
        if cursor.checked_add(8)? > cmds_end {
            return None;
        }
        let cmd = read_u32(bytes, cursor, le)?;
        let cmdsize = read_u32(bytes, cursor + 4, le)? as usize;
        if cmdsize < 8 || cursor.checked_add(cmdsize)? > cmds_end {
            return None;
        }
        match cmd {
            0x1 if cmdsize >= 40 => {
                let off = read_u32(bytes, cursor + 32, le)? as usize;
                let sz = read_u32(bytes, cursor + 36, le)? as usize;
                let end = off.checked_add(sz)?;
                if end > bytes.len() {
                    return None;
                }
                if sz > 0 {
                    ranges.push((off, end));
                }
            }
            0x19 if cmdsize >= 56 => {
                let off = usize::try_from(read_u64(bytes, cursor + 40, le)?).ok()?;
                let sz = usize::try_from(read_u64(bytes, cursor + 48, le)?).ok()?;
                let end = off.checked_add(sz)?;
                if end > bytes.len() {
                    return None;
                }
                if sz > 0 {
                    ranges.push((off, end));
                }
            }
            0x2 if cmdsize >= 24 => {
                let symoff = read_u32(bytes, cursor + 8, le)? as usize;
                let nsyms = read_u32(bytes, cursor + 12, le)? as usize;
                let sym_entry_size = if is_64 { 16usize } else { 12usize };
                if nsyms > 0 {
                    let sym_end = symoff.checked_add(nsyms.checked_mul(sym_entry_size)?)?;
                    if sym_end > bytes.len() {
                        return None;
                    }
                    ranges.push((symoff, sym_end));
                }
                let stroff = read_u32(bytes, cursor + 16, le)? as usize;
                let strsize = read_u32(bytes, cursor + 20, le)? as usize;
                let end = stroff.checked_add(strsize)?;
                if end > bytes.len() {
                    return None;
                }
                if strsize > 0 {
                    ranges.push((stroff, end));
                }
            }
            0x1D | 0x26 | 0x29 | 0x2B | 0x2E | 0x8000_0033 | 0x8000_0034 if cmdsize >= 16 => {
                let off = read_u32(bytes, cursor + 8, le)? as usize;
                let sz = read_u32(bytes, cursor + 12, le)? as usize;
                let end = off.checked_add(sz)?;
                if end > bytes.len() {
                    return None;
                }
                if sz > 0 {
                    ranges.push((off, end));
                }
            }
            _ => {}
        }
        cursor += cmdsize;
    }
    if cursor != cmds_end {
        return None;
    }
    Some(CompiledBinaryLayout {
        binary_ranges: merge_ranges(ranges, bytes.len()),
    })
}

fn validate_pe(bytes: &[u8]) -> Option<CompiledBinaryLayout> {
    if bytes.len() < 64 || !bytes.starts_with(b"MZ") {
        return None;
    }
    let e_lfanew = read_u32(bytes, 0x3C, true)? as usize;
    if e_lfanew < 64 || e_lfanew.checked_add(24)? > bytes.len() {
        return None;
    }
    if &bytes[e_lfanew..e_lfanew + 4] != b"PE\0\0" {
        return None;
    }
    let num_sections = read_u16(bytes, e_lfanew + 6, true)? as usize;
    let opt_size = read_u16(bytes, e_lfanew + 20, true)? as usize;
    if num_sections == 0 {
        return None;
    }
    let opt_start = e_lfanew + 24;
    let sec_table_start = opt_start.checked_add(opt_size)?;
    let sec_table_end = sec_table_start.checked_add(num_sections.checked_mul(40)?)?;
    if sec_table_end > bytes.len() {
        return None;
    }
    // Keep only the fixed 64-byte DOS header and the PE/COFF/section headers in `binary_ranges`
    // (leaving any oversized DOS stub gap between 64..e_lfanew to AllText scanning).
    let mut ranges = vec![(0, 64), (e_lfanew, sec_table_end)];
    for i in 0..num_sections {
        let base = sec_table_start + i * 40;
        let raw_size = read_u32(bytes, base + 16, true)? as usize;
        let raw_ptr = read_u32(bytes, base + 20, true)? as usize;
        if raw_size > 0 {
            let end = raw_ptr.checked_add(raw_size)?;
            if end > bytes.len() {
                return None;
            }
            ranges.push((raw_ptr, end));
        }
    }
    if opt_size >= 2 {
        let opt_magic = read_u16(bytes, opt_start, true)?;
        let cert_dir_off = match opt_magic {
            0x010B if opt_size >= 136 => Some(opt_start + 128),
            0x020B if opt_size >= 152 => Some(opt_start + 144),
            _ => None,
        };
        if let Some(off) = cert_dir_off {
            let cert_file_off = read_u32(bytes, off, true)? as usize;
            let cert_size = read_u32(bytes, off + 4, true)? as usize;
            if cert_file_off > 0 && cert_size > 0 {
                let end = cert_file_off.checked_add(cert_size)?;
                if end > bytes.len() {
                    return None;
                }
                ranges.push((cert_file_off, end));
            }
        }
    }
    Some(CompiledBinaryLayout {
        binary_ranges: merge_ranges(ranges, bytes.len()),
    })
}

fn read_leb128_u32(bytes: &[u8], cursor: &mut usize) -> Option<u32> {
    let mut result = 0u32;
    let mut shift = 0u32;
    for _ in 0..5 {
        let b = *bytes.get(*cursor)?;
        *cursor += 1;
        result |= u32::from(b & 0x7F).checked_shl(shift)?;
        if b & 0x80 == 0 {
            return Some(result);
        }
        shift += 7;
    }
    None
}

fn validate_wasm(bytes: &[u8]) -> Option<CompiledBinaryLayout> {
    if bytes.len() < 8 || !bytes.starts_with(b"\0asm\x01\x00\x00\x00") {
        return None;
    }
    let mut cursor = 8usize;
    let mut standard_sections = 0usize;
    let mut ranges = vec![(0, 8)];
    while cursor < bytes.len() {
        let id = bytes[cursor];
        if id > 12 {
            break;
        }
        let mut next = cursor + 1;
        let Some(size) = read_leb128_u32(bytes, &mut next) else {
            break;
        };
        let Some(end) = next.checked_add(size as usize) else {
            break;
        };
        if end > bytes.len() {
            break;
        }
        // Only standard binary Wasm sections (1..=12) qualify for HighConfidenceOnly; custom
        // sections (id == 0) remain outside `binary_ranges` so they undergo AllText scanning.
        if id != 0 {
            ranges.push((cursor, end));
            standard_sections += 1;
        }
        cursor = end;
    }
    if standard_sections == 0 {
        return None;
    }
    Some(CompiledBinaryLayout {
        binary_ranges: merge_ranges(ranges, bytes.len()),
    })
}

fn is_known_android_res_child_chunk(root_type: u16, child_type: u16) -> bool {
    match root_type {
        // RES_XML_TYPE children: string pool, resource map, XML namespace/element/cdata events.
        0x0003 => matches!(child_type, 0x0001 | 0x0100..=0x0104 | 0x0180),
        // RES_TABLE_TYPE children: string pool, package, type, type spec, library, overlayable.
        0x0002 => matches!(child_type, 0x0001 | 0x0200..=0x0206),
        _ => false,
    }
}

fn validate_android_res(bytes: &[u8]) -> Option<CompiledBinaryLayout> {
    if bytes.len() < 12 {
        return None;
    }
    let chunk_type = read_u16(bytes, 0, true)?;
    let header_size = read_u16(bytes, 2, true)? as usize;
    let chunk_size = read_u32(bytes, 4, true)? as usize;
    let valid_root = match chunk_type {
        0x0003 => header_size == 0x0008,
        0x0002 => {
            let package_count = read_u32(bytes, 8, true)?;
            header_size == 0x000C && (1..=64).contains(&package_count)
        }
        _ => false,
    };
    if !valid_root || chunk_size < header_size || chunk_size > bytes.len() {
        return None;
    }
    let mut cursor = header_size;
    let mut inner_chunks = 0usize;
    while cursor < chunk_size {
        if cursor.checked_add(8)? > chunk_size {
            return None;
        }
        let child_type = read_u16(bytes, cursor, true)?;
        let child_hdr = read_u16(bytes, cursor + 2, true)? as usize;
        let child_size = read_u32(bytes, cursor + 4, true)? as usize;
        if !is_known_android_res_child_chunk(chunk_type, child_type)
            || child_hdr < 8
            || child_size < child_hdr
            || cursor.checked_add(child_size)? > chunk_size
        {
            return None;
        }
        cursor += child_size;
        inner_chunks += 1;
    }
    if inner_chunks == 0 || cursor != chunk_size {
        return None;
    }
    Some(CompiledBinaryLayout {
        binary_ranges: vec![(0, chunk_size)],
    })
}
