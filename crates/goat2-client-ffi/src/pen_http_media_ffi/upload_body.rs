//! OPT-15 upload body validation, 64 KiB inline body cap, and UniFFI upload progress bridge.

use super::records::{PenHttpFailure, PenHttpFailureKind, invalid};
use super::requests::file_path;
use base64::Engine as _;
use goat2_mobile_transport::svc::http_pool::{UploadBody, UploadProgressCallback};
use hyper::body::Bytes;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Largest inline upload body allowed inside request JSON (`bodyBase64` decoded bytes or `bodyText` UTF-8 bytes).
pub const MAX_INLINE_UPLOAD_BODY_BYTES: usize = 64 * 1024;

/// Receives throttled upload progress updates (`bytes_sent`, `total_bytes`) while an upload streams.
#[uniffi::export(foreign)]
pub trait PenHttpUploadProgress: Send + Sync {
    fn on_progress(&self, bytes_sent: u64, total_bytes: u64);
}

pub(super) fn wrap_progress(
    progress: Option<Arc<dyn PenHttpUploadProgress>>,
    callback_faults: Arc<AtomicU64>,
) -> Option<UploadProgressCallback> {
    progress.map(|listener| {
        Arc::new(move |bytes_sent: u64, total_bytes: u64| {
            let call = std::panic::catch_unwind(AssertUnwindSafe(|| {
                listener.on_progress(bytes_sent, total_bytes);
            }));
            if call.is_err() {
                callback_faults.fetch_add(1, Ordering::Relaxed);
            }
        }) as UploadProgressCallback
    })
}

fn inline_too_large() -> PenHttpFailure {
    PenHttpFailure::new(
        PenHttpFailureKind::TooLarge,
        None,
        "inline upload body exceeds 64 KiB; use sourcePath or uploadBytes",
    )
}

/// Resolves an upload's body from either raw FFI bytes (`upload_bytes`) or request JSON fields
/// (`sourcePath`, `bodyBase64`, `bodyText`), enforcing the 64 KiB inline body cap.
pub(super) fn resolve_upload_body(
    source_path: Option<&str>,
    body_base64: Option<&str>,
    body_text: Option<&str>,
    raw_body: Option<Vec<u8>>,
) -> Result<UploadBody, PenHttpFailure> {
    if let Some(raw) = raw_body {
        if source_path.is_some() || body_base64.is_some() || body_text.is_some() {
            return Err(invalid(
                "uploadBytes cannot also specify sourcePath, bodyBase64, or bodyText",
            ));
        }
        return Ok(UploadBody::Bytes(Bytes::from(raw)));
    }
    let given = [
        source_path.is_some(),
        body_base64.is_some(),
        body_text.is_some(),
    ];
    if given.iter().filter(|g| **g).count() > 1 {
        return Err(invalid(
            "specify at most one of sourcePath, bodyBase64, or bodyText",
        ));
    }
    if let Some(src) = source_path {
        Ok(UploadBody::File(file_path(src, "sourcePath")?))
    } else if let Some(b64) = body_base64 {
        if b64.len() > MAX_INLINE_UPLOAD_BODY_BYTES.div_ceil(3) * 4 {
            return Err(inline_too_large());
        }
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .map_err(|_| invalid("bodyBase64 is not base64"))?;
        if decoded.len() > MAX_INLINE_UPLOAD_BODY_BYTES {
            return Err(inline_too_large());
        }
        Ok(UploadBody::Bytes(Bytes::from(decoded)))
    } else if let Some(text) = body_text {
        if text.len() > MAX_INLINE_UPLOAD_BODY_BYTES {
            return Err(inline_too_large());
        }
        Ok(UploadBody::Bytes(Bytes::copy_from_slice(text.as_bytes())))
    } else {
        Ok(UploadBody::Bytes(Bytes::new()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PenChannel;
    use crate::pen_http_media_ffi::{
        MAX_HTTP_MEDIA_REQUEST_JSON_BYTES, PenHttpCompletion, PenHttpMedia,
        default_pen_http_media_config,
    };
    use std::sync::mpsc;

    struct Capture(mpsc::Sender<Result<String, PenHttpFailure>>);
    impl PenHttpCompletion for Capture {
        fn on_success(&self, result_json: String) {
            let _ = self.0.send(Ok(result_json));
        }
        fn on_failure(&self, failure: PenHttpFailure) {
            let _ = self.0.send(Err(failure));
        }
    }

    fn base_upload_json() -> serde_json::Value {
        let node =
            goat2_mobile_transport::pen::identity::PenIdentity::from_phone_noise_key([3u8; 32])
                .unwrap();
        serde_json::json!({
            "requestId": "r-cap",
            "noiseKey": "c2VjcmV0LXNlY3JldC1zZWNyZXQtc2VjcmV0LXNlY3I",
            "nodeId": node.node_id(),
            "noisePub": node.noise_pub_b64(),
            "service": "goat2",
            "relays": ["https://relay.invalid"],
            "timeoutMs": 5000,
            "method": "POST",
            "path": "/api/upload",
        })
    }

    #[test]
    fn rejects_inline_upload_bodies_over_64kib_and_caps_request_json() {
        assert_eq!(MAX_HTTP_MEDIA_REQUEST_JSON_BYTES, 256 * 1024);
        let s = PenHttpMedia::new(default_pen_http_media_config(PenChannel::Release));

        // > 64 KiB bodyBase64 must be refused synchronously with TooLarge.
        let mut v = base_upload_json();
        let oversized_b64 = base64::engine::general_purpose::STANDARD.encode(vec![0xab; 65 * 1024]);
        v["bodyBase64"] = oversized_b64.into();
        let (tx, rx) = mpsc::channel();
        s.upload(v.to_string(), Arc::new(Capture(tx)));
        let f = rx.try_recv().expect("refused synchronously").unwrap_err();
        assert_eq!(f.kind, PenHttpFailureKind::TooLarge, "{f:?}");

        // > 64 KiB bodyText must also be refused synchronously with TooLarge.
        let mut v = base_upload_json();
        v["bodyText"] = "x".repeat(65 * 1024).into();
        let (tx, rx) = mpsc::channel();
        s.upload(v.to_string(), Arc::new(Capture(tx)));
        let f = rx.try_recv().expect("refused synchronously").unwrap_err();
        assert_eq!(f.kind, PenHttpFailureKind::TooLarge, "{f:?}");

        // upload_bytes rejects specifying another body field alongside raw bytes.
        let mut v = base_upload_json();
        v["sourcePath"] = "/tmp/x".into();
        let (tx, rx) = mpsc::channel();
        s.upload_bytes(v.to_string(), vec![1, 2, 3], None, Arc::new(Capture(tx)));
        let f = rx.try_recv().expect("refused synchronously").unwrap_err();
        assert_eq!(f.kind, PenHttpFailureKind::Invalid, "{f:?}");
    }
}
