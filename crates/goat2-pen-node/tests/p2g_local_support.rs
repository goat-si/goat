//! Exercise the shared Go login oracle lifecycle with an isolated home.
#[path = "p2g_support.rs"]
mod p2g_support;

#[test]
fn login_oracle_starts_and_serves() {
    let bin = p2g_support::build_logintest();
    let service = p2g_support::LoginTest::start(&bin, Some("p2g-user,p2g@example.test"));
    let url = url::Url::parse(&service.url).unwrap();
    let address = (url.host_str().unwrap(), url.port().unwrap());
    let stream = std::net::TcpStream::connect(address).unwrap();
    drop(stream);
    drop(service);
    assert!(std::net::TcpStream::connect(address).is_err());
}
