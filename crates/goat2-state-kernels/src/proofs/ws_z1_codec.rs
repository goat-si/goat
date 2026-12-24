//! The header proofs cover every header and payloads up to 4 bytes. The budget proofs take one step from any state.
use super::*;

fn any_mode() -> Mode {
    match kani::any::<u8>() % 3 {
        0 => Mode::Off,
        1 => Mode::Raw,
        _ => Mode::Dict,
    }
}

fn any_tag() -> Tag {
    match kani::any::<u8>() % 3 {
        0 => Tag::Identity,
        1 => Tag::ZstdRaw,
        _ => Tag::ZstdDict,
    }
}

#[kani::proof]
#[kani::unwind(14)]
fn any_input_is_parsed_within_both_caps_or_refused() {
    let buffer: [u8; 12] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= buffer.len());
    let bytes = buffer.get(..len).unwrap_or_default();
    let (mode, max): (Mode, usize) = (any_mode(), kani::any());
    let out = parse_header(bytes, mode, max);
    if let Ok((header, payload)) = out {
        assert!(mode != Mode::Off && len >= HEADER_LEN);
        assert!(buffer[0] == b'Z' && buffer[1] == b'1' && buffer[3] == 0);
        assert!(header.decoded_len <= max && header.decoded_len <= FRAME_CAP);
        assert_eq!(payload.len(), len - HEADER_LEN);
        assert!(header.tag != Tag::ZstdDict || mode == Mode::Dict);
        assert!(header.tag != Tag::Identity || payload.len() == header.decoded_len);
        kani::cover!(header.tag == Tag::ZstdDict);
        kani::cover!(header.tag == Tag::Identity && header.decoded_len == 4);
    }
    kani::cover!(out == Err(DecodeError::TooLarge));
}

#[kani::proof]
#[kani::unwind(14)]
fn encode_then_parse_gives_the_same_frame() {
    let (tag, len, payload): (Tag, usize, [u8; 4]) = (any_tag(), kani::any(), kani::any());
    let encoded = encode_header(tag, len);
    assert_eq!(encoded.is_ok(), len <= FRAME_CAP);
    let Ok([a, b, c, d, e, f, g, h]) = encoded else {
        return;
    };
    let [w, x, y, z] = payload;
    let frame = [a, b, c, d, e, f, g, h, w, x, y, z];
    let out = parse_header(&frame, Mode::Dict, FRAME_CAP);
    if tag == Tag::Identity && len != payload.len() {
        assert_eq!(out, Err(DecodeError::InvalidHeader));
    } else {
        assert_eq!(
            out,
            Ok((
                Header {
                    tag,
                    decoded_len: len
                },
                &payload[..]
            ))
        );
    }
    kani::cover!(out.is_ok() && len == FRAME_CAP);
}

#[kani::proof]
fn output_never_passes_the_declared_size() {
    let mut b = DecodeBudget {
        declared: kani::any(),
        produced: kani::any(),
        failed: kani::any(),
    };
    kani::assume(b.produced <= b.declared);
    let before = b.clone();
    let n: usize = kani::any();
    let out = b.accept(n);
    assert!(b.produced <= b.declared && b.produced < b.read_limit() || b.declared == usize::MAX);
    match out {
        Ok(()) => assert!(!before.failed && b.produced - before.produced == n),
        // Final: the frame can no longer finish.
        Err(_) => assert!(b.finish().is_err() && b.accept(kani::any()).is_err()),
    }
    let done = b.finish();
    assert_eq!(done.is_ok(), out.is_ok() && b.produced == b.declared);
    if done.is_err() {
        assert!(b.failed && b.accept(kani::any()).is_err() && b.finish().is_err());
    }
    kani::cover!(out.is_ok() && done.is_ok() && n > 0);
    kani::cover!(out.is_err() && !before.failed);
    kani::cover!(out.is_ok() && done.is_err());
}

#[kani::proof]
fn a_forbidden_or_larger_frame_is_never_compressed() {
    let (mode, compressible, raw, packed): (Mode, bool, usize, usize) =
        (any_mode(), kani::any(), kani::any(), kani::any());
    let tag = outbound_tag(mode, compressible, raw, packed);
    if let Some(tag) = tag {
        assert!(compressible && mode != Mode::Off && tag != Tag::Identity);
        assert!(raw <= FRAME_CAP && packed < raw && raw - packed > HEADER_LEN);
        assert!(tag != Tag::ZstdDict || mode == Mode::Dict);
        assert!(encode_header(tag, raw).is_ok());
    }
    kani::cover!(tag == Some(Tag::ZstdRaw));
    kani::cover!(tag == Some(Tag::ZstdDict));
}
