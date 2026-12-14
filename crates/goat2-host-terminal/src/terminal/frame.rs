//! herdr-core framed mode: `[channel u32 LE][kind u8][len u32 LE][payload]`, payload at most 16 MiB
//! (herdr-core `schema/README.md` "Framed mode", @c0a21b9).

use tokio::io::{AsyncRead, AsyncReadExt};

pub const DATA: u8 = 0;
pub const CREDIT: u8 = 1;
pub const CLOSE: u8 = 2;
pub const RESIZE: u8 = 3;
pub const FOCUS: u8 = 4;
pub const FACTS: u8 = 5;
/// herdr-core 0.1.22 automatic input frame kind.
pub const AUTOMATIC_INPUT: u8 = 6;
pub const SIZE_CONTROL: u8 = 7;

/// Collaborative terminal framed transport kinds (host <-> client, disjoint from herdr-core 0..=7).
pub const PANE_INPUT: u8 = 0x80;
pub const INPUT_ACK: u8 = 0x81;
pub const INPUT_REJECTED: u8 = 0x82;
pub const LEASE_HOLDER_CHANGED: u8 = 0x83;

/// Writer-side fate of a single outbound frame, tracked via [`WriteFateGuard`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameWriteFate {
    NotWrittenRejected,
    NotWrittenClosed,
    NotWrittenBrainDeadline,
    Written,
    OutcomeUnknown,
}

/// Drop-guarded fate tracker owned by an outbound frame. Ensures every queued frame records an
/// exact outcome even if the writer task is aborted mid-write or the caller future is cancelled.
pub struct WriteFateGuard {
    started: bool,
    on_fate: Option<Box<dyn FnOnce(FrameWriteFate) + Send>>,
}

impl WriteFateGuard {
    pub fn new(on_fate: impl FnOnce(FrameWriteFate) + Send + 'static) -> Self {
        Self {
            started: false,
            on_fate: Some(Box::new(on_fate)),
        }
    }

    pub fn mark_started(&mut self) {
        self.started = true;
    }

    pub fn resolve(mut self, fate: FrameWriteFate) {
        if let Some(cb) = self.on_fate.take() {
            cb(fate);
        }
    }
}

impl Drop for WriteFateGuard {
    fn drop(&mut self) {
        if let Some(cb) = self.on_fate.take() {
            let fate = if self.started {
                FrameWriteFate::OutcomeUnknown
            } else {
                FrameWriteFate::NotWrittenClosed
            };
            cb(fate);
        }
    }
}

/// The largest payload the core accepts.
pub const MAX_PAYLOAD: usize = 16 << 20;
/// The credit a stream starts with; a viewer returns credit for bytes it has consumed.
pub const INITIAL_CREDIT: usize = 256 << 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub channel: u32,
    pub kind: u8,
    pub payload: Vec<u8>,
}

pub fn encode(channel: u32, kind: u8, payload: &[u8]) -> Vec<u8> {
    debug_assert!(payload.len() <= MAX_PAYLOAD);
    let mut out = Vec::with_capacity(9 + payload.len());
    out.extend_from_slice(&channel.to_le_bytes());
    out.push(kind);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

pub fn resize_payload(cols: u16, rows: u16) -> [u8; 4] {
    let mut out = [0u8; 4];
    out[..2].copy_from_slice(&cols.to_le_bytes());
    out[2..].copy_from_slice(&rows.to_le_bytes());
    out
}

pub fn parse_resize(payload: &[u8]) -> Option<(u16, u16)> {
    (payload.len() == 4).then(|| {
        (
            u16::from_le_bytes([payload[0], payload[1]]),
            u16::from_le_bytes([payload[2], payload[3]]),
        )
    })
}

pub fn parse_size_control(payload: &[u8]) -> Option<(u16, u16, bool)> {
    let (&leads, grid) = payload.split_last()?;
    let (cols, rows) = parse_resize(grid)?;
    (leads <= 1 && cols != 0 && rows != 0).then_some((cols, rows, leads == 1))
}

/// Reads one frame; `Ok(None)` on a clean end of stream between frames.
pub async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> std::io::Result<Option<Frame>> {
    let mut header = [0u8; 9];
    let mut filled = 0;
    while filled < header.len() {
        let n = reader.read(&mut header[filled..]).await?;
        if n == 0 {
            return if filled == 0 {
                Ok(None)
            } else {
                Err(std::io::ErrorKind::UnexpectedEof.into())
            };
        }
        filled += n;
    }
    let channel = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let kind = header[4];
    let len = u32::from_le_bytes([header[5], header[6], header[7], header[8]]) as usize;
    if len > MAX_PAYLOAD {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("frame payload of {len} bytes is over the 16 MiB limit"),
        ));
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload).await?;
    Ok(Some(Frame {
        channel,
        kind,
        payload,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_control_requires_exact_grid_and_boolean() {
        assert_eq!(parse_size_control(&[0, 1, 24, 0, 1]), Some((256, 24, true)));
        for invalid in [
            &[80, 0, 24, 0][..],
            &[80, 0, 24, 0, 2],
            &[0, 0, 24, 0, 1],
            &[80, 0, 24, 0, 1, 0],
        ] {
            assert_eq!(parse_size_control(invalid), None);
        }
    }

    #[tokio::test]
    async fn frames_round_trip_and_reject_oversize() {
        let mut bytes = encode(7, DATA, b"hello");
        bytes.extend(encode(0, RESIZE, &resize_payload(120, 40)));
        let mut reader = bytes.as_slice();
        let first = read_frame(&mut reader).await.unwrap().unwrap();
        assert_eq!(
            (first.channel, first.kind, first.payload.as_slice()),
            (7, DATA, &b"hello"[..])
        );
        let second = read_frame(&mut reader).await.unwrap().unwrap();
        assert_eq!(parse_resize(&second.payload), Some((120, 40)));
        assert!(read_frame(&mut reader).await.unwrap().is_none());

        let mut big = 1u32.to_le_bytes().to_vec();
        big.push(DATA);
        big.extend(((MAX_PAYLOAD + 1) as u32).to_le_bytes());
        assert!(read_frame(&mut big.as_slice()).await.is_err());
        assert!(read_frame(&mut &encode(1, DATA, b"x")[..5]).await.is_err());
    }
}
