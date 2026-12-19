//! Content-based compiled binary structural validation for `outbound_upload_guard`.
//!
//! Security invariants:
//! - Format classification is driven strictly by validated content structure, never by filename or
//!   extension (so renaming a text secret to `.apk`, `.so`, or `.dex` never weakens scanning).
//! - Every compiled binary validator computes the exact `parsed_end` covered by validated binary
//!   structures; any unparsed trailing bytes (`parsed_end..len`) are scanned with full text rules
//!   to defeat appended-data polyglots.

/// Validated byte range of a compiled binary format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CompiledBinarySpan {
    /// End offset of the structurally validated binary; bytes in `parsed_end..bytes.len()` are
    /// unparsed trailing data and must be scanned with full text rules.
    pub(crate) parsed_end: usize,
}

/// Quick prefix check indicating whether bytes start with a ZIP local header or empty-ZIP EOCD.
/// Prepended-data polyglots (`secret + zip`) intentionally fail this check and undergo full-text
/// scanning.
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
pub(crate) fn detect_compiled_binary(bytes: &[u8]) -> Option<CompiledBinarySpan> {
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

fn validate_dex(bytes: &[u8]) -> Option<CompiledBinarySpan> {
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
    // Validate table offsets referenced in the DEX header stay within `0x70..file_size`.
    let map_off = read_u32(bytes, 52, le)? as usize;
    if map_off != 0 && (map_off < DEX_HEADER_SIZE || map_off >= file_size) {
        return None;
    }
    for (count_off, table_off, entry_size) in [
        (56, 60, 4usize),   // string_ids
        (64, 68, 4usize),   // type_ids
        (72, 76, 12usize),  // proto_ids
        (80, 84, 8usize),   // field_ids
        (88, 92, 8usize),   // method_ids
        (96, 100, 32usize), // class_defs
    ] {
        let count = read_u32(bytes, count_off, le)? as usize;
        let off = read_u32(bytes, table_off, le)? as usize;
        if count > 0 {
            let end = off.checked_add(count.checked_mul(entry_size)?)?;
            if off < DEX_HEADER_SIZE || end > file_size {
                return None;
            }
        }
    }
    let data_size = read_u32(bytes, 104, le)? as usize;
    let data_off = read_u32(bytes, 108, le)? as usize;
    if data_size > 0 {
        let end = data_off.checked_add(data_size)?;
        if data_off < DEX_HEADER_SIZE || end > file_size {
            return None;
        }
    }
    Some(CompiledBinarySpan {
        parsed_end: file_size,
    })
}

fn validate_elf(bytes: &[u8]) -> Option<CompiledBinarySpan> {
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

    let mut max_end = expected_ehsize;
    if e_phnum > 0 {
        if e_phentsize < min_phentsize {
            return None;
        }
        let ph_end = e_phoff.checked_add(e_phnum.checked_mul(e_phentsize)?)?;
        if ph_end > bytes.len() {
            return None;
        }
        max_end = max_end.max(ph_end);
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
            max_end = max_end.max(seg_end);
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
        max_end = max_end.max(sh_end);
        for i in 0..e_shnum {
            let base = e_shoff + i * e_shentsize;
            let sh_type = read_u32(bytes, base + 4, le)?;
            if sh_type == 8 {
                // SHT_NOBITS occupies no bytes in the file.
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
            max_end = max_end.max(sec_end);
        }
    }

    Some(CompiledBinarySpan {
        parsed_end: max_end,
    })
}

fn validate_macho(bytes: &[u8]) -> Option<CompiledBinarySpan> {
    if bytes.len() < 28 {
        return None;
    }
    let magic_be = read_u32(bytes, 0, false)?;
    if magic_be == 0xCAFE_BABE || magic_be == 0xCAFE_BABF {
        return validate_fat_macho(bytes, magic_be == 0xCAFE_BABF);
    }
    validate_single_macho(bytes)
}

fn validate_fat_macho(bytes: &[u8], is_64: bool) -> Option<CompiledBinarySpan> {
    let nfat_arch = read_u32(bytes, 4, false)? as usize;
    // Distinguishes Mach-O universal binaries (small arch count) from Java .class files
    // (where bytes[6..8] holds major_version >= 45).
    if !(1..=20).contains(&nfat_arch) {
        return None;
    }
    let entry_size = if is_64 { 32usize } else { 20usize };
    let header_end = 8usize.checked_add(nfat_arch.checked_mul(entry_size)?)?;
    if header_end > bytes.len() {
        return None;
    }
    let mut max_end = header_end;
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
        let slice_span = validate_single_macho(&bytes[off..end])?;
        if slice_span.parsed_end != size {
            return None;
        }
        max_end = max_end.max(end);
    }
    Some(CompiledBinarySpan {
        parsed_end: max_end,
    })
}

fn validate_single_macho(bytes: &[u8]) -> Option<CompiledBinarySpan> {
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
    let mut max_end = cmds_end;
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
                // LC_SEGMENT
                let off = read_u32(bytes, cursor + 32, le)? as usize;
                let sz = read_u32(bytes, cursor + 36, le)? as usize;
                let end = off.checked_add(sz)?;
                if end > bytes.len() {
                    return None;
                }
                max_end = max_end.max(end);
            }
            0x19 if cmdsize >= 56 => {
                // LC_SEGMENT_64
                let off = usize::try_from(read_u64(bytes, cursor + 40, le)?).ok()?;
                let sz = usize::try_from(read_u64(bytes, cursor + 48, le)?).ok()?;
                let end = off.checked_add(sz)?;
                if end > bytes.len() {
                    return None;
                }
                max_end = max_end.max(end);
            }
            0x2 if cmdsize >= 24 => {
                // LC_SYMTAB
                let stroff = read_u32(bytes, cursor + 16, le)? as usize;
                let strsize = read_u32(bytes, cursor + 20, le)? as usize;
                let end = stroff.checked_add(strsize)?;
                if end > bytes.len() {
                    return None;
                }
                max_end = max_end.max(end);
            }
            0x1D | 0x26 | 0x29 | 0x2B | 0x2E | 0x8000_0033 | 0x8000_0034 if cmdsize >= 16 => {
                // linkedit_data_command (code signature, function starts, chained fixups, etc.)
                let off = read_u32(bytes, cursor + 8, le)? as usize;
                let sz = read_u32(bytes, cursor + 12, le)? as usize;
                let end = off.checked_add(sz)?;
                if end > bytes.len() {
                    return None;
                }
                max_end = max_end.max(end);
            }
            _ => {}
        }
        cursor += cmdsize;
    }
    if cursor != cmds_end {
        return None;
    }
    Some(CompiledBinarySpan {
        parsed_end: max_end,
    })
}

fn validate_pe(bytes: &[u8]) -> Option<CompiledBinarySpan> {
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
    let mut max_end = sec_table_end;
    for i in 0..num_sections {
        let base = sec_table_start + i * 40;
        let raw_size = read_u32(bytes, base + 16, true)? as usize;
        let raw_ptr = read_u32(bytes, base + 20, true)? as usize;
        if raw_size > 0 {
            let end = raw_ptr.checked_add(raw_size)?;
            if end > bytes.len() {
                return None;
            }
            max_end = max_end.max(end);
        }
    }
    // Account for Authenticode certificate table (DataDirectory[4]) if present.
    if opt_size >= 2 {
        let opt_magic = read_u16(bytes, opt_start, true)?;
        let cert_dir_off = match opt_magic {
            0x010B if opt_size >= 136 => Some(opt_start + 128), // PE32
            0x020B if opt_size >= 152 => Some(opt_start + 144), // PE32+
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
                max_end = max_end.max(end);
            }
        }
    }
    Some(CompiledBinarySpan {
        parsed_end: max_end,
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

fn validate_wasm(bytes: &[u8]) -> Option<CompiledBinarySpan> {
    if bytes.len() < 8 || !bytes.starts_with(b"\0asm\x01\x00\x00\x00") {
        return None;
    }
    let mut cursor = 8usize;
    let mut sections = 0usize;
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
        cursor = end;
        sections += 1;
    }
    if sections == 0 {
        return None;
    }
    Some(CompiledBinarySpan { parsed_end: cursor })
}

fn validate_android_res(bytes: &[u8]) -> Option<CompiledBinarySpan> {
    if bytes.len() < 12 {
        return None;
    }
    let chunk_type = read_u16(bytes, 0, true)?;
    let header_size = read_u16(bytes, 2, true)? as usize;
    let chunk_size = read_u32(bytes, 4, true)? as usize;
    let valid_root = match chunk_type {
        0x0003 => header_size == 0x0008, // RES_XML_TYPE (AndroidManifest.xml / compiled res XML)
        0x0002 => {
            // RES_TABLE_TYPE (resources.arsc)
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
        let child_hdr = read_u16(bytes, cursor + 2, true)? as usize;
        let child_size = read_u32(bytes, cursor + 4, true)? as usize;
        if child_hdr < 8 || child_size < child_hdr || cursor.checked_add(child_size)? > chunk_size {
            return None;
        }
        cursor += child_size;
        inner_chunks += 1;
    }
    if inner_chunks == 0 || cursor != chunk_size {
        return None;
    }
    Some(CompiledBinarySpan {
        parsed_end: chunk_size,
    })
}
