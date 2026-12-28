//! The webhook listener's own service. It holds no reference to the relay's router, so no other route can be reached here.

use std::path::PathBuf;
use std::sync::Arc;

use futures_util::future::BoxFuture;
use hyper::body::Incoming;
use hyper::{Request, Response};

use super::edge::{DEFAULT_STORE_DEADLINE, WebhookIngress};
use super::offline::{self, OfflineConfig};
use crate::service::{Body, Peer, RelayService};
use crate::transport::TransportConfig;

/// Connections the listener holds in all.
pub const MAX_CONNECTIONS: usize = 1024;
/// Connections one source holds, when the listener terminates TLS itself and so sees the source.
pub const MAX_CONNECTIONS_PER_SOURCE: usize = 64;

/// The relay's webhook listener. Without it the relay binds no such port and never offers webhooks to a node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebhookListenerConfig {
    pub listen: String,
    /// The host of routes without a custom domain.
    pub public_host: String,
    /// How long a sender waits for the Hub's commit, in milliseconds (2000 to 10000).
    pub store_deadline_ms: u64,
    /// Where the routes are kept across restarts.
    pub state_file: PathBuf,
    /// Certificate and key files; without them the listener is plain, for a TLS proxy on the same machine.
    pub tls: Option<(PathBuf, PathBuf)>,
    /// What is kept while a Hub is offline: nothing unless configured.
    pub offline: OfflineConfig,
}

impl WebhookListenerConfig {
    pub fn new(listen: String, public_host: String, state_file: PathBuf) -> Self {
        WebhookListenerConfig {
            listen,
            public_host,
            store_deadline_ms: DEFAULT_STORE_DEADLINE.as_millis() as u64,
            state_file,
            tls: None,
            offline: OfflineConfig::default(),
        }
    }

    /// This listener's connection caps, apart from the relay's own.
    pub(crate) fn caps(&self) -> TransportConfig {
        TransportConfig {
            max_sockets: MAX_CONNECTIONS,
            // Behind a proxy every connection comes from the proxy.
            max_per_ip: if self.tls.is_some() {
                MAX_CONNECTIONS_PER_SOURCE
            } else {
                MAX_CONNECTIONS
            },
            ..TransportConfig::default()
        }
    }
}

pub(crate) struct WebhookService(Arc<WebhookIngress>);

impl WebhookService {
    /// The service, and beside it the task that delivers and expires what is kept. Needs a runtime.
    pub(crate) fn start(ingress: WebhookIngress) -> Self {
        let ingress = Arc::new(ingress);
        tokio::spawn(offline::run(Arc::downgrade(&ingress)));
        WebhookService(ingress)
    }
}

impl RelayService for WebhookService {
    fn serve(&self, req: Request<Incoming>, peer: Peer) -> BoxFuture<'static, Response<Body>> {
        let ingress = Arc::clone(&self.0);
        Box::pin(async move { ingress.handle(req, peer).await })
    }

    fn serve_admin(
        &self,
        req: Request<Incoming>,
        peer: Peer,
    ) -> BoxFuture<'static, Response<Body>> {
        self.serve(req, peer)
    }

    fn close(&self) -> BoxFuture<'static, ()> {
        Box::pin(async {})
    }
}
