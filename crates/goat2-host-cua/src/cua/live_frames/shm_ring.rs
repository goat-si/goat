//! Host side of the driver's shared frame file: pictures the driver leaves in an 8 MiB file in its private
//! state folder, so they need not travel over the socket as text.
//!
//! PROVISIONAL: the pinned driver has no such file. Check this layout against the driver's own before a
//! pin that advertises shm_ring_8mib/1.
//!
//! The driver maps the file; the host only reads it with ordinary reads, so a file that shrinks or holds
//! nonsense is an error here and never a fault. Header, little endian: magic, slot count, slot size.
//! Each slot: generation (odd while it is being written), length, CRC-32, then the picture. A frame counts only
//! when its generation is the one the reply named both before and after the picture was copied.

use std::fs::File;
use std::path::Path;

pub const RING_BYTES: u64 = 8 * 1024 * 1024;
pub const RING_FILE: &str = "frames.shm";
const MAGIC: &[u8; 8] = b"GOATSHM1";
const HEADER: u64 = 64;
const SLOT_HEADER: u64 = 32;
const MAX_SLOTS: u32 = 64;

/// Where a reply says its picture is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
pub struct FrameRef {
    pub slot: u32,
    pub generation: u64,
    pub len: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RingError {
    #[error("the shared frame file is not usable: {0}")]
    File(&'static str),
    #[error("the shared frame is out of range")]
    Bounds,
    #[error("the shared frame was replaced while it was read")]
    Torn,
    #[error("the shared frame does not match its checksum")]
    Checksum,
}

pub struct ShmRing {
    file: File,
    slots: u32,
    slot_size: u32,
}

const CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut bit = 0;
        while bit < 8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            bit += 1;
        }
        table[n] = c;
        n += 1;
    }
    table
};

fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |c, b| {
        CRC_TABLE[((c ^ u32::from(*b)) & 0xFF) as usize] ^ (c >> 8)
    })
}

fn read_at(file: &File, buf: &mut [u8], at: u64) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::FileExt::read_exact_at(file, buf, at)
    }
    #[cfg(windows)]
    {
        let mut done = 0;
        while done < buf.len() {
            let n =
                std::os::windows::fs::FileExt::seek_read(file, &mut buf[done..], at + done as u64)?;
            if n == 0 {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            }
            done += n;
        }
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (file, buf, at);
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    let mut word = [0; 4];
    word.copy_from_slice(&bytes[at..at + 4]);
    u32::from_le_bytes(word)
}

impl ShmRing {
    /// Opens the frame file in the driver's private state folder. It must be a plain file of exactly
    /// [RING_BYTES] that only this user can open.
    pub fn open(state_dir: &Path) -> Result<Self, RingError> {
        let path = state_dir.join(RING_FILE);
        let plain = std::fs::symlink_metadata(&path)
            .map_err(|_| RingError::File("missing"))?
            .file_type()
            .is_file();
        if !plain || !goat2_engine_api::private_fs::is_private(&path).unwrap_or(false) {
            return Err(RingError::File("not a private plain file"));
        }
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NOFOLLOW);
        let file = options
            .open(&path)
            .map_err(|_| RingError::File("cannot be opened"))?;
        if file.metadata().map_or(0, |m| m.len()) != RING_BYTES {
            return Err(RingError::File("wrong size"));
        }
        let mut header = [0u8; 16];
        read_at(&file, &mut header, 0).map_err(|_| RingError::File("unreadable"))?;
        let (slots, slot_size) = (u32_at(&header, 8), u32_at(&header, 12));
        let used = HEADER + u64::from(slots) * u64::from(slot_size);
        if &header[..8] != MAGIC
            || !(1..=MAX_SLOTS).contains(&slots)
            || u64::from(slot_size) <= SLOT_HEADER
            || used > RING_BYTES
        {
            return Err(RingError::File("unknown layout"));
        }
        Ok(Self {
            file,
            slots,
            slot_size,
        })
    }

    /// The picture frame names, copied out and checked.
    pub fn read(&self, frame: FrameRef) -> Result<Vec<u8>, RingError> {
        let room = u64::from(self.slot_size) - SLOT_HEADER;
        if frame.slot >= self.slots || frame.len == 0 || u64::from(frame.len) > room {
            return Err(RingError::Bounds);
        }
        let start = HEADER + u64::from(frame.slot) * u64::from(self.slot_size);
        let slot = || -> Result<(u64, u32, u32), RingError> {
            let mut head = [0u8; 16];
            read_at(&self.file, &mut head, start).map_err(|_| RingError::File("unreadable"))?;
            let generation = u64::from(u32_at(&head, 0)) | (u64::from(u32_at(&head, 4)) << 32);
            Ok((generation, u32_at(&head, 8), u32_at(&head, 12)))
        };
        let (generation, len, crc) = slot()?;
        if generation != frame.generation || generation % 2 == 1 {
            return Err(RingError::Torn);
        }
        if len != frame.len {
            return Err(RingError::Bounds);
        }
        let mut picture = vec![0u8; len as usize];
        read_at(&self.file, &mut picture, start + SLOT_HEADER)
            .map_err(|_| RingError::File("unreadable"))?;
        if slot()? != (generation, len, crc) {
            return Err(RingError::Torn);
        }
        if crc32(&picture) != crc {
            return Err(RingError::Checksum);
        }
        Ok(picture)
    }
}

/// Writes a frame file the way a driver would (tests only).
#[cfg(test)]
pub(crate) fn write_test_ring(state_dir: &Path, generation: u64, picture: &[u8]) {
    let mut bytes = vec![0u8; RING_BYTES as usize];
    bytes[..8].copy_from_slice(MAGIC);
    bytes[8..12].copy_from_slice(&2u32.to_le_bytes());
    bytes[12..16].copy_from_slice(&4096u32.to_le_bytes());
    let at = HEADER as usize + 4096;
    bytes[at..at + 8].copy_from_slice(&generation.to_le_bytes());
    bytes[at + 8..at + 12].copy_from_slice(&(picture.len() as u32).to_le_bytes());
    bytes[at + 12..at + 16].copy_from_slice(&crc32(picture).to_le_bytes());
    let data = at + SLOT_HEADER as usize;
    bytes[data..data + picture.len()].copy_from_slice(picture);
    let path = state_dir.join(RING_FILE);
    std::fs::write(&path, bytes).unwrap();
    goat2_engine_api::private_fs::restrict_file(&path).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: FrameRef = FrameRef {
        slot: 1,
        generation: 4,
        len: 7,
    };

    fn ring(generation: u64) -> (tempfile::TempDir, ShmRing) {
        let dir = tempfile::tempdir().unwrap();
        write_test_ring(dir.path(), generation, b"picture");
        let ring = ShmRing::open(dir.path()).unwrap();
        (dir, ring)
    }

    #[test]
    fn reads_the_named_frame_and_refuses_every_other() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        let (_dir, ring) = ring(4);
        assert_eq!(ring.read(FRAME).unwrap(), b"picture");
        let read = |frame| ring.read(frame).unwrap_err();
        assert_eq!(read(FrameRef { slot: 2, ..FRAME }), RingError::Bounds);
        assert_eq!(read(FrameRef { len: 0, ..FRAME }), RingError::Bounds);
        assert_eq!(read(FrameRef { len: 4065, ..FRAME }), RingError::Bounds);
        assert_eq!(read(FrameRef { len: 6, ..FRAME }), RingError::Bounds);
        assert_eq!(
            read(FrameRef {
                generation: 6,
                ..FRAME
            }),
            RingError::Torn
        );
    }

    #[test]
    fn a_frame_still_being_written_or_damaged_is_refused() {
        let (_dir, writing) = ring(5);
        let frame = FrameRef {
            generation: 5,
            ..FRAME
        };
        assert_eq!(writing.read(frame).unwrap_err(), RingError::Torn);
        let (dir, damaged) = ring(4);
        let path = dir.path().join(RING_FILE);
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[64 + 4096 + 32] ^= 1;
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(damaged.read(FRAME).unwrap_err(), RingError::Checksum);
    }

    #[test]
    fn only_a_private_file_of_the_exact_size_and_layout_opens() {
        let dir = tempfile::tempdir().unwrap();
        assert!(ShmRing::open(dir.path()).is_err());
        write_test_ring(dir.path(), 4, b"picture");
        let path = dir.path().join(RING_FILE);
        let good = std::fs::read(&path).unwrap();
        for (at, value) in [(0, 0u8), (8, 0), (11, 1), (15, 1)] {
            let mut bad = good.clone();
            bad[at] = value;
            std::fs::write(&path, bad).unwrap();
            assert!(ShmRing::open(dir.path()).is_err(), "byte {at}");
        }
        std::fs::write(&path, &good[1..]).unwrap();
        assert!(ShmRing::open(dir.path()).is_err());
        std::fs::write(&path, &good).unwrap();
        assert!(ShmRing::open(dir.path()).is_ok());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(ShmRing::open(dir.path()).is_err());
            std::fs::remove_file(&path).unwrap();
            std::os::unix::fs::symlink("/dev/zero", &path).unwrap();
            assert!(ShmRing::open(dir.path()).is_err());
        }
    }
}
