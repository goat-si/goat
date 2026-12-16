use goat2_host::pen_service::SERVICE;
use goat2_mesh::pen::{PenChannel, ServiceKey, decode_key32, encode_key32};
use hmac::{Hmac, Mac as _};
use sha2::Sha256;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::TcpStream;

pub const MESH_ID: &str = "mmmmmmmmmmmmmmmmmmmmmmmmmm";
pub const SELF_NODE_ID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
pub const PHONE_ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
pub const PHONE_KEY: &str = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";

/// Complete the real Pen 3-line delivery handshake for a `ServiceFrom::Client` stream.
pub async fn pen_client_stream(
    port: u16,
    key: &ServiceKey,
    phone_id: &str,
    noise_pub: &str,
) -> TcpStream {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let nd = [0x42u8; 32];
    let line1 = format!("PENSVC/1 {}\n", encode_key32(&nd));
    stream.write_all(line1.as_bytes()).await.unwrap();

    let mut reader = BufReader::new(stream);
    let mut line2 = String::new();
    reader.read_line(&mut line2).await.unwrap();
    let mut parts = line2.trim_end_matches('\n').split(' ');
    let ng_str = parts.next().expect("ng");
    let a_str = parts.next().expect("A");
    let ng = decode_key32(ng_str).expect("valid ng");
    let a_got = decode_key32(a_str).expect("valid A");

    // Verify program's line 2 MAC (bidirectional proof of K).
    let mut mac_a = <Hmac<Sha256>>::new_from_slice(key.bytes()).unwrap();
    mac_a.update(format!("{}-svc/1 {SERVICE}", PenChannel::Release.proto()).as_bytes());
    mac_a.update(&nd);
    mac_a.update(&ng);
    mac_a
        .verify_slice(&a_got)
        .expect("program line 2 MAC must verify");

    let j = format!(
        r#"{{"v":1,"mesh":"{MESH_ID}","self":"{SELF_NODE_ID}","client":{{"id":"{phone_id}","noisePub":"{noise_pub}"}},"stream":"{SERVICE}"}}"#
    );
    let mut mac_b = <Hmac<Sha256>>::new_from_slice(key.bytes()).unwrap();
    mac_b.update(format!("{}-svc/1 pen", PenChannel::Release.proto()).as_bytes());
    mac_b.update(&nd);
    mac_b.update(&ng);
    mac_b.update(j.as_bytes());
    let b: [u8; 32] = mac_b.finalize().into_bytes().into();
    let line3 = format!("{j} {}\n", encode_key32(&b));

    let mut stream = reader.into_inner();
    stream.write_all(line3.as_bytes()).await.unwrap();
    stream
}
