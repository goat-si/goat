use super::*;
use std::io::Cursor;

#[test]
fn oversized_stream_consumes_only_limit_plus_one() {
    let mut input = Cursor::new(vec![0; 100_000]);
    let blob = BlobRef {
        path: "blobs/test.txt".into(),
        size_bytes: 1,
    };
    assert!(matches!(
        read_bounded(&mut input, &blob, 32),
        Err(StoreError::PayloadTooLarge(_))
    ));
    assert_eq!(input.position(), 33);
}
