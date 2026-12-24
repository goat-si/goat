use goat2_state_kernels::ws_z1_codec::*;

fn frame(header: [u8; 8], payload: &[u8]) -> Vec<u8> {
    [&header[..], payload].concat()
}

#[test]
fn a_header_round_trips_with_its_payload() {
    assert_eq!(
        encode_header(Tag::ZstdDict, 0x0001_0203),
        Ok(*b"Z1\x02\x00\x00\x01\x02\x03")
    );
    for (tag, len) in [
        (Tag::Identity, 3),
        (Tag::ZstdRaw, 900),
        (Tag::ZstdDict, FRAME_CAP),
    ] {
        let bytes = frame(encode_header(tag, len).expect("within the cap"), b"abc");
        let (header, payload) = parse_header(&bytes, Mode::Dict, FRAME_CAP).expect("parses");
        assert_eq!(
            (header.tag, header.decoded_len, payload),
            (tag, len, &b"abc"[..])
        );
    }
    assert_eq!(
        encode_header(Tag::Identity, FRAME_CAP + 1),
        Err(DecodeError::TooLarge)
    );
}

#[test]
fn malformed_headers_are_refused() {
    let parse = |bytes: &[u8], mode| parse_header(bytes, mode, 100).err();
    assert_eq!(parse(b"Z1", Mode::Raw), Some(DecodeError::Truncated));
    assert_eq!(parse(b"Z1", Mode::Off), Some(DecodeError::NotNegotiated));
    assert_eq!(parse(b"", Mode::Off), Some(DecodeError::Truncated));
    assert_eq!(
        parse(b"Z2\0\0\0\0\0\0", Mode::Off),
        Some(DecodeError::InvalidHeader)
    );
    assert_eq!(
        parse(b"Z1\0\0\0\0\0\0", Mode::Off),
        Some(DecodeError::NotNegotiated)
    );
    assert_eq!(
        parse(b"Z1\0\x01\0\0\0\0", Mode::Raw),
        Some(DecodeError::InvalidHeader)
    );
    assert_eq!(
        parse(b"Z1\x09\0\0\0\0\0", Mode::Raw),
        Some(DecodeError::InvalidHeader)
    );
    assert_eq!(
        parse(b"Z1\x02\0\0\0\0\0", Mode::Raw),
        Some(DecodeError::NotNegotiated)
    );
    assert_eq!(
        parse(b"Z1\x01\0\0\0\0\x65", Mode::Raw),
        Some(DecodeError::TooLarge)
    );
    assert_eq!(
        parse(b"Z1\0\0\0\0\0\x02a", Mode::Raw),
        Some(DecodeError::InvalidHeader)
    );
    // The caller's limit cannot raise the frame cap.
    assert_eq!(
        parse_header(b"Z1\x01\0\xff\xff\xff\xff", Mode::Raw, usize::MAX).err(),
        Some(DecodeError::TooLarge)
    );
}

#[test]
fn decoded_output_stops_at_the_declared_size() {
    let mut b = DecodeBudget::new(10);
    assert_eq!(b.read_limit(), 11);
    assert_eq!(b.accept(10), Ok(()));
    assert_eq!(b.finish(), Ok(()));
    assert_eq!(b.accept(1), Err(DecodeError::BadCompression));
    // A refused chunk is final, even if the total would fit again.
    assert_eq!(b.finish(), Err(DecodeError::BadCompression));
    assert_eq!(b.accept(0), Err(DecodeError::BadCompression));
    let mut short = DecodeBudget::new(10);
    assert_eq!(short.accept(9), Ok(()));
    assert_eq!(short.finish(), Err(DecodeError::BadCompression));
    // A refused end is final too: the missing byte comes too late.
    assert_eq!(short.accept(1), Err(DecodeError::BadCompression));
    assert!(short.failed());
    assert_eq!(
        DecodeBudget::new(10).accept(usize::MAX),
        Err(DecodeError::BadCompression)
    );
}

#[test]
fn only_an_allowed_smaller_frame_goes_out_compressed() {
    assert_eq!(outbound_tag(Mode::Raw, true, 512, 503), Some(Tag::ZstdRaw));
    assert_eq!(outbound_tag(Mode::Dict, true, 64, 55), Some(Tag::ZstdDict));
    assert_eq!(outbound_tag(Mode::Raw, true, 512, 504), None);
    assert_eq!(outbound_tag(Mode::Raw, true, 511, 1), None);
    assert_eq!(outbound_tag(Mode::Dict, false, 9_000, 10), None);
    assert_eq!(outbound_tag(Mode::Off, true, 9_000, 10), None);
    assert_eq!(outbound_tag(Mode::Dict, true, FRAME_CAP + 1, 10), None);
    assert_eq!(outbound_tag(Mode::Dict, true, FRAME_CAP, usize::MAX), None);
}
