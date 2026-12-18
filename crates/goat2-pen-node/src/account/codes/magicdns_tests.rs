//! A MagicDNS name as `join.code`'s address (`pen/internal/daemon/codejoin_magicdns_test.go`): resolved once at the
//! tailnet's resolver (a test lookup here) and dialed pinned to the checked tailnet address for both the `/v1/node`
//! read and the client socket; an answer outside the tailnet ends the join without the rendezvous.

use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use goat2_pen_discovery::magicdns::{Dialer, Error as DnsError};

use super::harness::*;

pub(crate) const NAME: &str = "studio.tail1234.ts.net";

/// A dialer that answers [`NAME`] with `answer` and sends every connect to `to` (refused when none), recording the
/// address each connect was asked for.
pub(crate) struct Hook {
    pub(crate) lookups: Arc<AtomicUsize>,
    pub(crate) dialed: Arc<Mutex<Vec<SocketAddr>>>,
}

pub(crate) fn hook(answer: &str, to: Option<SocketAddr>) -> (Hook, Dialer) {
    let answer: IpAddr = answer.parse().unwrap();
    let lookups = Arc::new(AtomicUsize::new(0));
    let dialed = Arc::new(Mutex::new(Vec::new()));
    let (l, d) = (Arc::clone(&lookups), Arc::clone(&dialed));
    let dialer = Dialer {
        lookup: Some(Arc::new(move |name: String, _| {
            l.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                if name != NAME {
                    return Err(DnsError::NotFound);
                }
                Ok(vec![answer])
            })
        })),
        connect: Some(Arc::new(move |_, addr: SocketAddr| {
            d.lock().unwrap().push(addr);
            Box::pin(async move {
                match to {
                    Some(to) => tokio::net::TcpStream::connect(to).await,
                    None => Err(std::io::Error::new(
                        std::io::ErrorKind::ConnectionRefused,
                        "connect: connection refused",
                    )),
                }
            })
        })),
        ..Dialer::default()
    };
    (Hook { lookups, dialed }, dialer)
}

/// `TestCodeJoinDialsAMagicDNSNamePinned`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_magicdns_name_is_dialed_pinned() {
    let a = scratch("member", &[]);
    let an = start(
        &a,
        Setup {
            sessions: true,
            direct: true,
            ..Setup::default()
        },
    )
    .await;
    let to = an.direct.unwrap();
    let (h, dialer) = hook("100.101.1.2", Some(to));
    let b = scratch("joiner", &[]);
    let codes = super::Options {
        magicdns: Some(dialer),
        ..super::Options::default()
    };
    let bn = start(
        &b,
        Setup {
            codes: Some(codes),
            ..Setup::default()
        },
    )
    .await;
    let mut join = Client::verified(&bn.sock).await;
    let line = format!(
        "{{\"op\":\"join.code\",\"address\":\"Studio.Tail1234.ts.net:{}\",\"name\":\"joiner\"}}\n",
        to.port()
    );
    join.send(line.as_bytes()).await;
    let code = join.json().await;
    assert_eq!(
        (code["path"].as_str(), code["code"].as_str().map(str::len)),
        (Some("direct"), Some(6)),
        "{code}"
    );
    assert_eq!(h.lookups.load(Ordering::SeqCst), 1);
    let want: SocketAddr = format!("100.101.1.2:{}", to.port()).parse().unwrap();
    assert_eq!(
        *h.dialed.lock().unwrap(),
        [want, want],
        "the /v1/node read and the client socket"
    );
    drop(join);
    an.stop().await;
    bn.stop().await;
}

/// `TestCodeJoinRefusesAMagicDNSRebinding`: nothing is dialed and the rendezvous is not tried.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_magicdns_rebinding_ends_the_join() {
    for answer in ["127.0.0.1", "192.168.1.20", "8.8.8.8", "::1"] {
        let (h, dialer) = hook(answer, None);
        let b = scratch("joiner", &["http://127.0.0.1:9".to_owned()]);
        let codes = super::Options {
            magicdns: Some(dialer),
            ..super::Options::default()
        };
        let bn = start(
            &b,
            Setup {
                codes: Some(codes),
                ..Setup::default()
            },
        )
        .await;
        let line = format!(
            "{{\"op\":\"join.code\",\"address\":\"{NAME}:47021\",\"rendezvous\":\"tail1234.ts.net/100.101.1.2\",\"name\":\"joiner\"}}\n"
        );
        let a = String::from_utf8(call(&bn.sock, line.as_bytes()).await).unwrap();
        assert!(
            a.contains("tailnet") && !a.contains("relay"),
            "{answer}: {a}"
        );
        assert!(h.dialed.lock().unwrap().is_empty(), "{answer}");
        bn.stop().await;
    }
}
