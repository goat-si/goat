//! The MiniMax quota transport this crate builds sends an account's bearer: it must not follow a
//! redirect with it.

use super::*;
use goat2_engine_acp::probe::minimax::QuotaRequest;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn serve(reply: String) -> (String, Arc<AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/quota", listener.local_addr().unwrap());
    let hits = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&hits);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            seen.fetch_add(1, Ordering::SeqCst);
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf).await;
            let _ = stream.write_all(reply.as_bytes()).await;
        }
    });
    (url, hits)
}

#[tokio::test]
async fn the_production_quota_transport_does_not_follow_a_redirect() {
    let dir = tempfile::tempdir().unwrap();
    let source = RegistrySource::new(dir.path()).unwrap();
    let http = source.inner.quota_http.clone().expect("a quota transport");
    for status in [302, 307] {
        let (target, target_hits) =
            serve("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".into())
                .await;
        let (url, hits) = serve(format!(
            "HTTP/1.1 {status} Moved\r\nLocation: {target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ))
        .await;
        let response = http
            .send(QuotaRequest {
                method: "GET",
                url,
                headers: vec![("Authorization".into(), "Bearer quota-secret".into())],
                body: None,
            })
            .await
            .expect("the redirect itself is the answer");
        assert!(!response.ok, "{status} is not a reading");
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert_eq!(
            target_hits.load(Ordering::SeqCst),
            0,
            "{status} was followed"
        );
    }
}
