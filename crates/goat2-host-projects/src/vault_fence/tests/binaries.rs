//! Small programs and libraries for the tests, as bytes: only what a loader reads to find libraries.

use std::path::Path;

use super::file;

/// What a program or library names. The fields for the other system are left out of the bytes.
#[derive(Debug, Clone, Default)]
pub struct Binary<'a> {
    pub needed: &'a [&'a str],
    /// Names that may be missing. Linux has no such thing.
    pub weak: &'a [&'a str],
    /// LC_RPATH, or DT_RPATH.
    pub rpaths: &'a [&'a str],
    /// DT_RUNPATH.
    pub runpaths: &'a [&'a str],
    /// On Linux a library can have a loader too.
    pub is_library: bool,
    /// For Linux: another kind of processor than this machine's.
    pub is_for_another_processor: bool,
    /// DT_AUDIT.
    pub audits: &'a [&'a str],
    /// The loader of a program for Linux.
    pub interpreter: Option<&'a str>,
}

pub const LOAD: u32 = 0xc;
pub const LOAD_WEAK: u32 = 0x8000_0018;
pub const RPATH: u32 = 0x8000_001c;

impl Binary<'_> {
    /// In the format of this system.
    pub fn bytes(&self) -> Vec<u8> {
        if cfg!(target_os = "macos") {
            self.macho()
        } else {
            self.elf()
        }
    }

    pub fn write(&self, path: &Path) {
        file(path, "");
        std::fs::write(path, self.bytes()).unwrap();
    }

    pub fn macho(&self) -> Vec<u8> {
        let of = |command, names: &[&str]| -> Vec<(u32, String)> {
            (names.iter())
                .map(|name| (command, (*name).to_owned()))
                .collect()
        };
        let mut commands = of(LOAD, self.needed);
        commands.extend(of(LOAD_WEAK, self.weak));
        commands.extend(of(RPATH, self.rpaths));
        let mut out = macho(&commands);
        if self.is_library {
            out[12] = 6;
        }
        out
    }

    pub fn elf(&self) -> Vec<u8> {
        const HEADER: usize = 64;
        const SEGMENT: usize = 56;
        let mut strings = vec![0u8];
        let mut entries: Vec<(u64, u64)> = Vec::new();
        let mut add = |tag: u64, text: &str| {
            entries.push((tag, strings.len() as u64));
            strings.extend(text.as_bytes());
            strings.push(0);
        };
        for name in self.needed {
            add(1, name);
        }
        if !self.rpaths.is_empty() {
            add(15, &self.rpaths.join(":"));
        }
        if !self.runpaths.is_empty() {
            add(29, &self.runpaths.join(":"));
        }
        if !self.audits.is_empty() {
            add(0x6fff_fefc, &self.audits.join(":"));
        }
        if self.interpreter.is_some() && !self.is_library {
            // As the linker marks a program that can lie at any address.
            entries.push((0x6fff_fffb, 0x0800_0000));
        }
        let segments = 2 + usize::from(self.interpreter.is_some());
        let start = HEADER + segments * SEGMENT;
        // Another address than in the file, as in real ones.
        let address = 0x40_0000u64;
        entries.push((5, address + start as u64));
        entries.push((10, strings.len() as u64));
        entries.push((0, 0));
        while strings.len() % 8 != 0 {
            strings.push(0);
        }
        let dynamic = start + strings.len();
        let interpreter = dynamic + entries.len() * 16;
        let name = self.interpreter.map(|name| format!("{name}\0"));
        let end = interpreter + name.as_ref().map_or(0, String::len);

        let mut out = vec![0x7f, b'E', b'L', b'F', 2, 1, 1, 0];
        out.resize(16, 0);
        let machine: u16 = if cfg!(target_arch = "aarch64") {
            183
        } else {
            62
        };
        let machine = if self.is_for_another_processor {
            8
        } else {
            machine
        };
        for half in [3u16, machine] {
            out.extend(half.to_le_bytes());
        }
        out.extend(1u32.to_le_bytes());
        for word in [0u64, HEADER as u64, 0] {
            out.extend(word.to_le_bytes());
        }
        out.extend(0u32.to_le_bytes());
        for half in [HEADER as u16, SEGMENT as u16, segments as u16, 0, 0, 0] {
            out.extend(half.to_le_bytes());
        }
        let mut segment = |kind: u32, offset: usize, size: usize| {
            out.extend(kind.to_le_bytes());
            out.extend(4u32.to_le_bytes());
            let at = address + offset as u64;
            for word in [offset as u64, at, at, size as u64, size as u64, 8] {
                out.extend(word.to_le_bytes());
            }
        };
        segment(1, 0, end);
        segment(2, dynamic, entries.len() * 16);
        if let Some(name) = &name {
            segment(3, interpreter, name.len());
        }
        assert_eq!(out.len(), start);
        out.extend(strings);
        for (tag, value) in entries {
            out.extend(tag.to_le_bytes());
            out.extend(value.to_le_bytes());
        }
        out.extend(name.unwrap_or_default().bytes());
        out
    }
}

/// A thin file for this processor's kind with these commands, each with a text.
pub fn macho(commands: &[(u32, String)]) -> Vec<u8> {
    let mut body = Vec::new();
    for (command, text) in commands {
        let start: usize = if *command == RPATH { 12 } else { 24 };
        let size = (start + text.len() + 1).next_multiple_of(8);
        let mut one = Vec::new();
        for word in [*command, size as u32, start as u32] {
            one.extend(word.to_le_bytes());
        }
        one.resize(start, 0);
        one.extend(text.as_bytes());
        one.resize(size, 0);
        body.extend(one);
    }
    let mut out = Vec::new();
    let count = commands.len() as u32;
    for word in [
        0xfeed_facf,
        0x0100_000c,
        0,
        2,
        count,
        body.len() as u32,
        0,
        0,
    ] {
        out.extend(u32::to_le_bytes(word));
    }
    out.extend(body);
    out
}

/// A universal file. Each part has its kind of processor.
pub fn universal(parts: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(0xcafe_babe_u32.to_be_bytes());
    out.extend((parts.len() as u32).to_be_bytes());
    let mut offset = 4096;
    for (processor, bytes) in parts {
        for word in [*processor, 0, offset as u32, bytes.len() as u32, 12] {
            out.extend(word.to_be_bytes());
        }
        offset += bytes.len().next_multiple_of(4096);
    }
    for (_, bytes) in parts {
        out.resize(out.len().next_multiple_of(4096), 0);
        out.extend(bytes);
    }
    out
}
