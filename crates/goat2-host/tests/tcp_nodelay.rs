use goat2_host_testkit as _;

#[tokio::test]
async fn with_tcp_nodelay_enables_nodelay_on_accepted_sockets() {
    use axum::serve::Listener as _;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mut wrapped = goat2_host::server::with_tcp_nodelay(listener);

    let connect = tokio::spawn(async move { tokio::net::TcpStream::connect(addr).await });
    let (accepted, peer_addr) = wrapped.accept().await;
    let _client = connect.await.unwrap().unwrap();

    assert_eq!(
        peer_addr.ip(),
        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
    );
    assert!(
        accepted.nodelay().unwrap(),
        "accepted host TCP sockets must have TCP_NODELAY enabled"
    );
}
