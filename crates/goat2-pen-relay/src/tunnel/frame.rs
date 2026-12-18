//! Tunnel frames: the client's frames as `onTunnelFrame` reads them (`tunnel.go:98-132`), the close codes a stream
//! ends with on each side, the frames the relay writes toward the tunnel and toward the uplink, and the DATA frame the
//! tunnel's queue builds (`offerTunnelFrame`, `offerTunnelFrameWith`, `outq.go:284-298`; the queue is P3-A's).
//!
//! A tunnel frame is the uplink's mux frame (`goat2_pen_proto::wire::MuxFrame`, Go's `wire.Frame`): `type(u8) ||
//! sid(u32 LE) || payload`, with the client's own SID. [`decode`] keeps Go's `wire.DecodeFrame` rules and borrows the
//! payload, so a DATA frame of up to a relay message is not copied before the room forwards it.

use goat2_pen_proto::wire::{FRAME_CLOSE, FRAME_DATA, FRAME_OPEN, HEADER_LEN, MuxFrame};

/// Wire bytes of a session's CLOSE frame (`closeFrameWire`, `relayserver.go:1641-1644`).
pub const CLOSE_FRAME_WIRE: u64 = HEADER_LEN as u64 + 2;
/// Wire bytes of a session's OPEN and CLOSE frames toward the uplink (`sessionFrameWire`).
pub const SESSION_FRAME_WIRE: u64 = HEADER_LEN as u64 + CLOSE_FRAME_WIRE;

/// One frame a tunnel client sent, as `onTunnelFrame` dispatches it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inbound<'a> {
    /// `FrameOpen` for a client SID (0 included: [`crate::tunnel::on_frame`] refuses it).
    Open { client_sid: u32 },
    /// `FrameData` for a client SID.
    Data { client_sid: u32, payload: &'a [u8] },
    /// `FrameClose` for a client SID with the code it carries, as sent.
    Close { client_sid: u32, code: u16 },
    /// Anything `wire.DecodeFrame` refuses: shorter than a header, OPEN with a payload, CLOSE without exactly two
    /// payload bytes, a reserved type (4-7) or an unknown one. The tunnel closes 4402.
    Malformed,
}

/// Go's `wire.DecodeFrame` over a tunnel message, borrowing the payload.
pub fn decode(b: &[u8]) -> Inbound<'_> {
    if b.len() < HEADER_LEN {
        return Inbound::Malformed;
    }
    let client_sid = u32::from_le_bytes([b[1], b[2], b[3], b[4]]);
    let payload = &b[HEADER_LEN..];
    match b[0] {
        FRAME_OPEN if payload.is_empty() => Inbound::Open { client_sid },
        FRAME_DATA => Inbound::Data {
            client_sid,
            payload,
        },
        FRAME_CLOSE if payload.len() == 2 => Inbound::Close {
            client_sid,
            code: u16::from_le_bytes([payload[0], payload[1]]),
        },
        _ => Inbound::Malformed,
    }
}

/// Go's `sendable` (`relayserver.go:2140-2145`): a code a close frame may carry, else 1000.
pub const fn sendable(code: u16) -> u16 {
    if code == 1000 || (code >= 3000 && code <= 4999) {
        code
    } else {
        1000
    }
}

/// The code the uplink's CLOSE carries when a tunnel client ends a stream or its tunnel (`tunnel.go:123-125`,
/// `relayserver.go:2119-2122`): the client's code when it is in 1000-4999, else 1000.
pub const fn uplink_code(code: u16) -> u16 {
    if code < 1000 || code > 4999 {
        1000
    } else {
        code
    }
}

/// The CLOSE frame for a stream (`wire.CloseFrame(sid, code).Encode()`): toward the tunnel with its client SID, toward
/// the uplink with its room SID.
pub fn close_frame(sid: u32, code: u16) -> Vec<u8> {
    MuxFrame::close(sid, code).encode()
}

/// The OPEN frame the uplink gets for a new stream, with its room SID (`tunnel.go:208`).
pub fn open_frame(room_sid: u32) -> Vec<u8> {
    MuxFrame::open(room_sid).encode()
}

/// The wire length of a DATA frame toward a tunnel client carrying `payload_len` bytes.
pub const fn data_frame_len(payload_len: usize) -> usize {
    HEADER_LEN + payload_len
}

/// Builds the DATA frame `offerTunnelFrameWith` queues toward a tunnel client into `buf`, which is exactly
/// [`data_frame_len`] bytes: the header carries the client's SID while the queue keys its accounting and the traffic
/// tally by the room SID.
///
/// # Panics
///
/// If `buf` is not [`data_frame_len`]`(payload.len())` bytes long.
pub fn write_data_frame(buf: &mut [u8], client_sid: u32, payload: &[u8]) {
    assert_eq!(
        buf.len(),
        data_frame_len(payload.len()),
        "tunnel DATA frame buffer"
    );
    buf[0] = FRAME_DATA;
    buf[1..HEADER_LEN].copy_from_slice(&client_sid.to_le_bytes());
    buf[HEADER_LEN..].copy_from_slice(payload);
}

/// What a written tunnel DATA frame of `wire_len` bytes adds to its session's `fromNode` bytes (`delivered`,
/// `outq.go:436-438`, the `itemTunnel` case): its payload, without the header.
pub const fn delivered_from_node(wire_len: usize) -> u64 {
    wire_len.saturating_sub(HEADER_LEN) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_keeps_the_go_rules_and_borrows_the_payload() {
        assert_eq!(decode(&[1, 7, 0, 0, 0]), Inbound::Open { client_sid: 7 });
        let data = [2, 1, 0, 0, 1, b'h', b'i'];
        assert_eq!(
            decode(&data),
            Inbound::Data {
                client_sid: 0x0100_0001,
                payload: b"hi"
            }
        );
        assert_eq!(
            decode(&[2, 9, 0, 0, 0]),
            Inbound::Data {
                client_sid: 9,
                payload: &[]
            }
        );
        assert_eq!(
            decode(&[3, 4, 0, 0, 0, 0xe8, 0x03]),
            Inbound::Close {
                client_sid: 4,
                code: 1000
            }
        );
        for bad in [
            &[][..],
            &[1, 2][..],
            &[1, 0, 0, 0][..],
            &[1, 1, 0, 0, 0, 0][..],
            &[3, 1, 0, 0, 0, 1][..],
            &[3, 1, 0, 0, 0, 1, 2, 3][..],
            &[4, 1, 0, 0, 0][..],
            &[7, 1, 0, 0, 0][..],
            &[0, 1, 0, 0, 0][..],
            &[9, 1, 0, 0, 0][..],
        ] {
            assert_eq!(decode(bad), Inbound::Malformed, "{bad:?}");
        }
    }

    #[test]
    fn codes_follow_sendable_and_the_uplink_range() {
        for (code, s, up) in [
            (0, 1000, 1000),
            (999, 1000, 1000),
            (1000, 1000, 1000),
            (1001, 1000, 1001),
            (1006, 1000, 1006),
            (2999, 1000, 2999),
            (3000, 3000, 3000),
            (4404, 4404, 4404),
            (4999, 4999, 4999),
            (5000, 1000, 1000),
            (u16::MAX, 1000, 1000),
        ] {
            assert_eq!((sendable(code), uplink_code(code)), (s, up), "{code}");
        }
    }

    #[test]
    fn frames_toward_the_tunnel_and_the_uplink() {
        assert_eq!(CLOSE_FRAME_WIRE, 7);
        assert_eq!(SESSION_FRAME_WIRE, 12);
        assert_eq!(close_frame(3, 4429), [3, 3, 0, 0, 0, 0x4d, 0x11]);
        assert_eq!(close_frame(3, 4429).len() as u64, CLOSE_FRAME_WIRE);
        assert_eq!(open_frame(0x0102_0304), [1, 4, 3, 2, 1]);
        let mut buf = vec![0; data_frame_len(3)];
        write_data_frame(&mut buf, 30, b"abc");
        assert_eq!(buf, MuxFrame::data(30, b"abc".to_vec()).encode());
        assert_eq!(delivered_from_node(buf.len()), 3);
    }
}
