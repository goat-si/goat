//! The fake login service (contract "Accounts"), a port of Go `pen/internal/logintest` with the switches its command had
//! (`pen/internal/logintest/cmd/logintest`): the device flow with every sign-in approved for one account, assertions, the
//! mesh registry (register, vouch, forget), fleet resets, entitlement refresh and account deletion. Every check, its order
//! and its answer are Go's; `tests/login_service_recorded.rs` holds them against what Go answered.
//!
//! It serves on loopback from threads of the test process and stops on drop. A route that no Rust test used on the Go
//! service (web QR sign-in, early access) answers 501, so a new use fails loudly instead of meeting a guess.

mod http;
mod registry;
mod state;

use std::io;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use goat2_pen_proto::identity::PenIdentity;

use state::Service;

/// The switches of Go's `logintest` command.
#[derive(Debug, Clone, Default)]
pub struct LoginOptions {
    /// `--approve sub,email[,accountId]`: every sign-in is approved as this account; none stays pending without it.
    pub approve: Option<String>,
    /// `--fleet-reset`: offer fleet resets.
    pub fleet_reset: bool,
    /// `--recovery-code`: the code a fleet reset must carry.
    pub recovery_code: String,
    /// `--lose-first-reset-answer`: act on the first fleet reset and answer 502.
    pub lose_first_reset_answer: bool,
    /// `--reset-gate`: a valid fleet reset writes the file `asked` in this folder and waits for the file `go`.
    pub reset_gate: Option<PathBuf>,
    /// The login key (a fresh one without it).
    pub key_seed: Option<[u8; 32]>,
}

impl LoginOptions {
    /// A service that approves every sign-in as `approve` (`sub,email[,accountId]`).
    pub fn approving(approve: &str) -> Self {
        Self {
            approve: Some(approve.to_owned()),
            ..Self::default()
        }
    }
}

/// A running login service; it stops on drop.
pub struct LoginService {
    pub url: String,
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    accept: Option<std::thread::JoinHandle<()>>,
}

impl LoginService {
    /// Starts on a free loopback port. It listens before this returns.
    pub fn start(options: LoginOptions) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a loopback port");
        let addr = listener.local_addr().expect("the listener's address");
        let url = format!("http://{addr}");
        let key = match options.key_seed {
            Some(seed) => PenIdentity::from_seeds(seed, [1; 32]),
            None => PenIdentity::generate(),
        }
        .expect("a login key");
        let service = Arc::new(Service::new(url.clone(), key, options));
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let accept = std::thread::Builder::new()
            .name("login-service".into())
            .spawn(move || {
                for conn in listener.incoming() {
                    if stopping.load(Ordering::Acquire) {
                        return;
                    }
                    if let Ok(conn) = conn {
                        let service = service.clone();
                        std::thread::spawn(move || {
                            // a client that went away mid-answer is its own business, as in Go's server
                            let _ = serve(&service, conn);
                        });
                    }
                }
            })
            .expect("a login service thread");
        Self {
            url,
            addr,
            stop,
            accept: Some(accept),
        }
    }
}

impl Drop for LoginService {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // wakes accept, which then sees the flag
        let _ = TcpStream::connect(self.addr);
        if let Some(t) = self.accept.take() {
            let _ = t.join();
        }
    }
}

/// One request per connection.
fn serve(service: &Service, mut conn: TcpStream) -> io::Result<()> {
    conn.set_read_timeout(Some(Duration::from_secs(30)))?;
    let Some(request) = http::read(&mut conn)? else {
        return Ok(());
    };
    let (code, body) = service.answer(&request);
    http::write(&mut conn, code, &body)
}
