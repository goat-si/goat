//! A loopback SOCKS5 proxy for HTML previews. Ported from v1
//! `apps/server/src/htmlRender/publicProxy.ts`: resolve once, reject the entire answer if any
//! address is local, and connect only to the checked addresses.

use std::collections::{HashMap, HashSet};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, oneshot};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::timeout;

const MAX_CONNECTIONS: usize = 128;
const MAX_ADDRESSES: usize = 256;
const MAX_FAKE_IP_HOSTS: usize = 3;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
type FakeHosts = Arc<Mutex<HashMap<String, String>>>;

/// Owns the listener and all its client tasks. Dropping it aborts the listener and its tasks.
pub struct PublicProxy {
    pub port: u16,
    pub fake_ip_hosts: FakeHosts,
    task: Option<JoinHandle<()>>,
    stop: Option<oneshot::Sender<()>>,
}

impl PublicProxy {
    pub async fn start() -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let port = listener.local_addr()?.port();
        let fake_ip_hosts = Arc::new(Mutex::new(HashMap::new()));
        let hosts = fake_ip_hosts.clone();
        let (stop, mut stopped) = oneshot::channel();
        let task = tokio::spawn(async move {
            let permits = Arc::new(Semaphore::new(MAX_CONNECTIONS));
            let mut clients = JoinSet::new();
            loop {
                tokio::select! {
                    _ = &mut stopped => break,
                    accepted = listener.accept() => {
                        let Ok((client, _)) = accepted else { break };
                        let Ok(permit) = permits.clone().try_acquire_owned() else { continue };
                        let hosts = hosts.clone();
                        clients.spawn(async move {
                            let _permit = permit;
                            let _ = serve(client, hosts).await;
                        });
                    }
                    Some(_) = clients.join_next(), if !clients.is_empty() => {}
                }
            }
            clients.shutdown().await;
        });
        Ok(Self {
            port,
            fake_ip_hosts,
            task: Some(task),
            stop: Some(stop),
        })
    }

    /// Stop accepting and wait until every connection has been dropped.
    pub async fn shutdown(mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for PublicProxy {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

fn ipv4_local(ip: Ipv4Addr, own: &HashSet<IpAddr>) -> bool {
    let n = u32::from(ip);
    let subnet = |base: Ipv4Addr, bits: u32| (n >> (32 - bits)) == (u32::from(base) >> (32 - bits));
    own.contains(&IpAddr::V4(ip))
        || [
            (Ipv4Addr::new(0, 0, 0, 0), 8),
            (Ipv4Addr::new(10, 0, 0, 0), 8),
            (Ipv4Addr::new(100, 64, 0, 0), 10),
            (Ipv4Addr::new(127, 0, 0, 0), 8),
            (Ipv4Addr::new(169, 254, 0, 0), 16),
            (Ipv4Addr::new(172, 16, 0, 0), 12),
            (Ipv4Addr::new(192, 168, 0, 0), 16),
            (Ipv4Addr::new(198, 18, 0, 0), 15),
            (Ipv4Addr::new(224, 0, 0, 0), 3),
        ]
        .into_iter()
        .any(|(base, bits)| subnet(base, bits))
}

fn is_local(ip: IpAddr, own: &HashSet<IpAddr>) -> bool {
    match ip {
        IpAddr::V4(ip) => ipv4_local(ip, own),
        IpAddr::V6(ip) => {
            if own.contains(&IpAddr::V6(ip)) {
                return true;
            }
            let s = ip.segments();
            if let Some(v4) = ip.to_ipv4_mapped() {
                return ipv4_local(v4, own);
            }
            if s[..6] == [0; 6]
                || (s[0] == 0x64 && s[1] == 0xff9b && s[2] == 1)
                || (s[0] == 0x2001 && s[1] == 0)
                || s[0] & 0xfe00 == 0xfc00
                || s[0] & 0xffc0 == 0xfe80
                || s[0] & 0xff00 == 0xff00
            {
                return true;
            }
            let embedded = if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
                Some((s[6], s[7]))
            } else if s[0] == 0x2002 {
                Some((s[1], s[2]))
            } else {
                None
            };
            embedded.is_some_and(|(a, b)| {
                ipv4_local(
                    Ipv4Addr::new((a >> 8) as u8, a as u8, (b >> 8) as u8, b as u8),
                    own,
                )
            })
        }
    }
}

#[cfg(unix)]
fn own_addresses() -> io::Result<HashSet<IpAddr>> {
    let mut list = std::ptr::null_mut();
    // SAFETY: getifaddrs initializes list on success; the list is freed once below.
    if unsafe { libc::getifaddrs(&mut list) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut addresses = HashSet::new();
    let mut p = list;
    while !p.is_null() {
        // SAFETY: each node and its sockaddr are valid until freeifaddrs.
        unsafe {
            let addr = (*p).ifa_addr;
            if !addr.is_null() {
                match i32::from((*addr).sa_family) {
                    libc::AF_INET => {
                        let v4 = &*(addr.cast::<libc::sockaddr_in>());
                        addresses
                            .insert(IpAddr::V4(Ipv4Addr::from(v4.sin_addr.s_addr.to_ne_bytes())));
                    }
                    libc::AF_INET6 => {
                        let v6 = &*(addr.cast::<libc::sockaddr_in6>());
                        let ip = Ipv6Addr::from(v6.sin6_addr.s6_addr);
                        addresses.insert(
                            ip.to_ipv4_mapped()
                                .map(IpAddr::V4)
                                .unwrap_or(IpAddr::V6(ip)),
                        );
                    }
                    _ => {}
                }
            }
            p = (*p).ifa_next;
        }
    }
    // SAFETY: list is the successful getifaddrs result and was not freed yet.
    unsafe { libc::freeifaddrs(list) };
    Ok(addresses)
}

// Fail closed where interface enumeration is unavailable, rather than risk proxying to this host.
#[cfg(not(unix))]
fn own_addresses() -> io::Result<HashSet<IpAddr>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "local interface enumeration is unavailable",
    ))
}

fn checked_addresses(
    host: &str,
    literal: bool,
    addresses: Vec<SocketAddr>,
    own: &HashSet<IpAddr>,
    fake_hosts: &FakeHosts,
) -> Option<Vec<SocketAddr>> {
    if addresses.is_empty() || addresses.len() > MAX_ADDRESSES {
        return None;
    }
    if addresses.iter().all(|a| !is_local(a.ip(), own)) {
        return Some(addresses);
    }
    let fake = !literal
        && addresses.iter().all(|a| match a.ip() {
            IpAddr::V4(ip) => u32::from(ip) >> 17 == u32::from(Ipv4Addr::new(198, 18, 0, 0)) >> 17,
            _ => false,
        });
    if fake {
        let mut hosts = fake_hosts.lock().unwrap_or_else(|e| e.into_inner());
        if hosts.len() < MAX_FAKE_IP_HOSTS && !hosts.contains_key(host) {
            hosts.insert(host.to_owned(), addresses[0].ip().to_string());
        }
    }
    None
}

async fn reply(client: &mut TcpStream, code: u8) -> io::Result<()> {
    client.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0]).await
}

async fn request(client: &mut TcpStream) -> io::Result<Option<(String, u16)>> {
    let mut greeting = [0; 2];
    client.read_exact(&mut greeting).await?;
    let mut methods = vec![0; greeting[1] as usize];
    client.read_exact(&mut methods).await?;
    if greeting[0] != 5 || !methods.contains(&0) {
        client.write_all(&[5, 0xff]).await?;
        return Ok(None);
    }
    client.write_all(&[5, 0]).await?;
    let mut header = [0; 4];
    client.read_exact(&mut header).await?;
    if header[0] != 5 || header[1] != 1 || header[2] != 0 {
        reply(client, 7).await?;
        return Ok(None);
    }
    let host = match header[3] {
        1 => {
            let mut bytes = [0; 4];
            client.read_exact(&mut bytes).await?;
            Ipv4Addr::from(bytes).to_string()
        }
        4 => {
            let mut bytes = [0; 16];
            client.read_exact(&mut bytes).await?;
            Ipv6Addr::from(bytes).to_string()
        }
        3 => {
            let len = client.read_u8().await? as usize;
            let mut bytes = vec![0; len];
            client.read_exact(&mut bytes).await?;
            // DNS hostnames are ASCII. Reject NUL and non-ASCII instead of passing ambiguous names to the resolver.
            if bytes.is_empty() || !bytes.iter().all(|b| b.is_ascii() && *b != 0) {
                reply(client, 7).await?;
                return Ok(None);
            }
            bytes.into_iter().map(char::from).collect()
        }
        _ => {
            reply(client, 7).await?;
            return Ok(None);
        }
    };
    let port = client.read_u16().await?;
    if port == 0 {
        reply(client, 7).await?;
        return Ok(None);
    }
    Ok(Some((host, port)))
}

async fn serve(mut client: TcpStream, fake_hosts: FakeHosts) -> io::Result<()> {
    let Some((host, port)) = timeout(HANDSHAKE_TIMEOUT, request(&mut client)).await?? else {
        return Ok(());
    };
    let literal = host.parse::<IpAddr>();
    let addresses = if let Ok(ip) = literal {
        vec![SocketAddr::new(ip, port)]
    } else {
        match timeout(
            CONNECT_TIMEOUT,
            tokio::net::lookup_host((host.as_str(), port)),
        )
        .await
        {
            Ok(Ok(iter)) => iter.take(MAX_ADDRESSES + 1).collect(),
            _ => Vec::new(),
        }
    };
    let own = match own_addresses() {
        Ok(own) => own,
        Err(_) => {
            reply(&mut client, 2).await?;
            return Ok(());
        }
    };
    serve_resolved(
        client,
        host,
        literal.is_ok(),
        addresses,
        own,
        fake_hosts,
        TcpStream::connect,
    )
    .await
}

async fn serve_resolved<F, Fut>(
    mut client: TcpStream,
    host: String,
    literal: bool,
    addresses: Vec<SocketAddr>,
    own: HashSet<IpAddr>,
    fake_hosts: FakeHosts,
    connect: F,
) -> io::Result<()>
where
    F: Fn(SocketAddr) -> Fut,
    Fut: std::future::Future<Output = io::Result<TcpStream>>,
{
    let Some(addresses) = checked_addresses(&host, literal, addresses, &own, &fake_hosts) else {
        reply(&mut client, 2).await?;
        return Ok(());
    };
    // TCP connect takes SocketAddr, never the hostname: DNS cannot be consulted a second time.
    let connected = timeout(CONNECT_TIMEOUT, async {
        for address in addresses {
            if let Ok(stream) = connect(address).await {
                return Some(stream);
            }
        }
        None
    })
    .await
    .ok()
    .flatten();
    let Some(mut upstream) = connected else {
        reply(&mut client, 4).await?;
        return Ok(());
    };
    reply(&mut client, 0).await?;
    // read_exact consumed only the protocol fields: early payload stays in the bounded OS socket
    // buffer until this copy starts. Backpressure applies throughout the transfer.
    tokio::io::copy_bidirectional(&mut client, &mut upstream).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }
    fn socket(s: &str) -> SocketAddr {
        SocketAddr::new(ip(s), 443)
    }
    fn hosts() -> FakeHosts {
        Arc::new(Mutex::new(HashMap::new()))
    }

    #[test]
    fn local_ranges_and_translation() {
        let own = HashSet::from([ip("198.51.100.7"), ip("2001:db8::42")]);
        for s in [
            "0.1.2.3",
            "10.1.2.3",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "172.31.1.2",
            "192.168.0.1",
            "198.18.0.1",
            "224.0.0.1",
            "::1",
            "::7f00:1",
            "::ffff:127.0.0.1",
            "::ffff:198.51.100.7",
            "64:ff9b::7f00:1",
            "64:ff9b::c633:6407",
            "64:ff9b:1::808:808",
            "2002:7f00:1::",
            "2002:c633:6407::",
            "2001::1",
            "fc00::1",
            "fe80::1",
            "ff00::1",
            "198.51.100.7",
            "2001:db8::42",
        ] {
            assert!(is_local(ip(s), &own), "{s}");
        }
        for s in [
            "8.8.8.8",
            "100.63.255.255",
            "172.32.0.1",
            "198.20.0.1",
            "2606:4700:4700::1111",
            "64:ff9b::808:808",
            "2002:808:808::",
        ] {
            assert!(!is_local(ip(s), &own), "{s}");
        }
    }

    #[test]
    fn mixed_answers_fail_closed_and_fake_hosts_are_bounded() {
        let own = HashSet::new();
        let fake = hosts();
        assert!(
            checked_addresses(
                "mixed",
                false,
                vec![socket("8.8.8.8"), socket("127.0.0.1")],
                &own,
                &fake
            )
            .is_none()
        );
        assert!(
            checked_addresses(
                "mixed-fake",
                false,
                vec![socket("8.8.8.8"), socket("198.18.0.1")],
                &own,
                &fake
            )
            .is_none()
        );
        assert!(checked_addresses("empty", false, vec![], &own, &fake).is_none());
        assert!(
            checked_addresses(
                "many",
                false,
                vec![socket("8.8.8.8"); MAX_ADDRESSES + 1],
                &own,
                &fake
            )
            .is_none()
        );
        assert!(
            checked_addresses("198.18.0.1", true, vec![socket("198.18.0.1")], &own, &fake)
                .is_none()
        );
        for h in ["a", "b", "c", "d"] {
            assert!(
                checked_addresses(h, false, vec![socket("198.18.2.40")], &own, &fake).is_none()
            );
        }
        let map = fake.lock().unwrap();
        assert_eq!(map.len(), 3);
        assert_eq!(map.get("a").unwrap(), "198.18.2.40");
        assert!(!map.contains_key("d"));
        drop(map);
        let expected = vec![socket("8.8.8.8"), socket("1.1.1.1")];
        assert_eq!(
            checked_addresses("public", false, expected.clone(), &own, &fake),
            Some(expected)
        );
    }

    async fn connect(port: u16) -> TcpStream {
        TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap()
    }
    async fn greet(client: &mut TcpStream) {
        client.write_all(&[5, 1, 0]).await.unwrap();
        let mut response = [0; 2];
        client.read_exact(&mut response).await.unwrap();
        assert_eq!(response, [5, 0]);
    }
    async fn read_reply(client: &mut TcpStream) -> u8 {
        let mut result = [0; 10];
        client.read_exact(&mut result).await.unwrap();
        result[1]
    }

    #[tokio::test]
    async fn socks_refuses_local_and_malformed_requests() {
        let proxy = PublicProxy::start().await.unwrap();
        for target in [
            vec![5, 1, 0, 1, 127, 0, 0, 1, 0, 80],
            vec![
                5, 1, 0, 3, 9, b'l', b'o', b'c', b'a', b'l', b'h', b'o', b's', b't', 0, 80,
            ],
            vec![5, 1, 0, 1, 8, 8, 8, 8, 0, 0],
            vec![5, 2, 0, 1],
            vec![5, 1, 0, 9],
        ] {
            let mut client = connect(proxy.port).await;
            greet(&mut client).await;
            client.write_all(&target).await.unwrap();
            let code = read_reply(&mut client).await;
            assert_eq!(
                code,
                if target[1] != 1 || target[3] == 9 || target[target.len() - 2..] == [0, 0] {
                    7
                } else {
                    2
                }
            );
        }
        let mut client = connect(proxy.port).await;
        client.write_all(&[5, 1, 2]).await.unwrap();
        let mut response = [0; 2];
        client.read_exact(&mut response).await.unwrap();
        assert_eq!(response, [5, 255]);
        proxy.shutdown().await;
    }

    #[tokio::test]
    async fn shutdown_closes_partial_handshake_connections() {
        let proxy = PublicProxy::start().await.unwrap();
        let mut client = connect(proxy.port).await;
        greet(&mut client).await;
        proxy.shutdown().await;
        let mut byte = [0; 1];
        let closed = timeout(Duration::from_secs(2), client.read(&mut byte))
            .await
            .unwrap();
        assert!(matches!(closed, Ok(0) | Err(_)));
    }

    /// Without the list of this computer's addresses nothing is let through.
    #[cfg(not(unix))]
    #[test]
    fn no_address_list_means_no_proxying() {
        let error = own_addresses().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn real_interface_addresses_are_denied() {
        let own = own_addresses().unwrap();
        assert!(own.contains(&ip("127.0.0.1")));
        for address in &own {
            assert!(is_local(*address, &own));
        }
    }

    #[tokio::test]
    async fn checked_addresses_are_pinned_and_early_bytes_are_relayed() {
        let upstream_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let upstream_addr = upstream_listener.local_addr().unwrap();
        let proxy_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let mut client = TcpStream::connect(proxy_listener.local_addr().unwrap())
            .await
            .unwrap();
        let (proxy_client, _) = proxy_listener.accept().await.unwrap();
        let attempted = Arc::new(Mutex::new(Vec::new()));
        let seen = attempted.clone();
        let first = socket("8.8.8.8");
        let second = socket("1.1.1.1");
        client.write_all(b"early").await.unwrap();
        let task = tokio::spawn(serve_resolved(
            proxy_client,
            "example.test".into(),
            false,
            vec![first, second],
            HashSet::new(),
            hosts(),
            move |address| {
                seen.lock().unwrap().push(address);
                async move {
                    if address == first {
                        Err(io::Error::new(io::ErrorKind::ConnectionRefused, "test"))
                    } else {
                        TcpStream::connect(upstream_addr).await
                    }
                }
            },
        ));
        let (mut upstream, _) = upstream_listener.accept().await.unwrap();
        assert_eq!(read_reply(&mut client).await, 0);
        let mut early = [0; 5];
        upstream.read_exact(&mut early).await.unwrap();
        assert_eq!(&early, b"early");
        upstream.write_all(b"reply").await.unwrap();
        let mut response = [0; 5];
        client.read_exact(&mut response).await.unwrap();
        assert_eq!(&response, b"reply");
        assert_eq!(*attempted.lock().unwrap(), vec![first, second]);
        drop(client);
        drop(upstream);
        timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn mixed_dns_answer_never_calls_connector() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (proxy_client, _) = listener.accept().await.unwrap();
        let task = tokio::spawn(serve_resolved(
            proxy_client,
            "example.test".into(),
            false,
            vec![socket("8.8.8.8"), socket("127.0.0.1")],
            HashSet::new(),
            hosts(),
            |_| async { panic!("a mixed answer must not be connected") },
        ));
        assert_eq!(read_reply(&mut client).await, 2);
        task.await.unwrap().unwrap();
    }
}
