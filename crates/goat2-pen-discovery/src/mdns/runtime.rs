//! One mDNS socket shared by the advertiser and the browser, on the daemon's schedule (`pen/internal/daemon/mdns.go`:
//! `mdnsMux` and `mdnsBrowseLoop`): a single reader hands queries to the advertiser and responses to the browser, a
//! browse burst runs at start and then every 30 s of passive listening, and the record is re-announced at TTL/2.

use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::Error;
use super::advertiser::{Advertiser, AdvertiserOptions, ServeState};
use super::browser::{BROWSE_EVERY, BROWSE_WINDOW, Browser, BrowserOptions, exclude_self};
use super::cache::Cache;
use super::record::Record;
use super::transport::{RECV_ERROR_BACKOFF, Transport, until_true};
use super::wire::FLAG_RESPONSE;

/// Settings of `Discovery::start`.
#[derive(Debug, Clone, Default)]
pub struct DiscoveryOptions {
    /// Passive time between browses; zero is `BROWSE_EVERY`.
    pub browse_every: Duration,
    /// Length of one browse; zero is `BROWSE_WINDOW`.
    pub browse_window: Duration,
    /// Advertiser settings (service type, prefixes and clock apply to the browser too).
    pub advertiser: AdvertiserOptions,
}

/// LAN discovery for one node: advertises its record and keeps a mesh-filtered cache of the peers it hears.
pub struct Discovery<T: Transport> {
    advertiser: Advertiser<T>,
    browser: Arc<Browser<T>>,
    stop: watch::Sender<bool>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl<T: Transport> std::fmt::Debug for Discovery<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Discovery")
            .field("advertiser", &self.advertiser)
            .finish_non_exhaustive()
    }
}

impl<T: Transport> Discovery<T> {
    /// Announces rec on transport and starts the shared reader and the browse schedule. The cache admits only rec's
    /// mesh (`daemon/mdns.go:311`).
    pub async fn start(
        transport: Arc<T>,
        rec: Record,
        opts: DiscoveryOptions,
    ) -> Result<Self, Error> {
        let cache = Arc::new(Cache::with_mesh_filter(&rec.mesh_id));
        let advertiser = Advertiser::new(rec, Arc::clone(&transport), opts.advertiser.clone())?;
        advertiser.start_external().await?;
        let browser = Arc::new(Browser::new(
            Arc::clone(&transport),
            cache,
            BrowserOptions {
                service_type: opts.advertiser.service_type.clone(),
                local_prefixes: opts.advertiser.local_prefixes.clone(),
                now: opts.advertiser.now.clone(),
            },
        ));
        let every = if opts.browse_every.is_zero() {
            BROWSE_EVERY
        } else {
            opts.browse_every
        };
        let window = if opts.browse_window.is_zero() {
            BROWSE_WINDOW
        } else {
            opts.browse_window
        };
        let (stop, stop_rx) = watch::channel(false);
        let task = tokio::spawn(run(
            transport,
            advertiser.clone(),
            Arc::clone(&browser),
            every + window,
            stop_rx,
        ));
        Ok(Self {
            advertiser,
            browser,
            stop,
            task: Mutex::new(Some(task)),
        })
    }

    /// The advertiser (to change the record).
    pub fn advertiser(&self) -> &Advertiser<T> {
        &self.advertiser
    }

    /// The peer cache.
    pub fn cache(&self) -> &Arc<Cache> {
        self.browser.cache()
    }

    /// The live peers of mesh_filter (all when empty), without this node (`daemon/mdns.go:514`).
    pub fn peers(&self, self_node_id: &str, mesh_filter: &str) -> Vec<Record> {
        exclude_self(
            self.cache().peers(Instant::now(), mesh_filter),
            self_node_id,
        )
    }

    /// Stops the reader and multicasts a goodbye.
    pub async fn stop(&self) -> Result<(), Error> {
        self.stop.send_replace(true);
        let task = self.task.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(task) = task {
            let _ = task.await;
        }
        self.advertiser.stop().await
    }
}

impl<T: Transport> Drop for Discovery<T> {
    /// Ends the reader without a goodbye (only `stop` sends one), so a dropped runtime leaves no task behind.
    fn drop(&mut self) {
        self.stop.send_replace(true);
    }
}

async fn run<T: Transport>(
    transport: Arc<T>,
    advertiser: Advertiser<T>,
    browser: Arc<Browser<T>>,
    browse_period: Duration,
    mut stop: watch::Receiver<bool>,
) {
    let mut state = ServeState::default();
    let mut last_requery = None;
    let reannounce = advertiser.reannounce_interval();
    let mut next_announce = Instant::now() + reannounce;
    let mut next_browse = Instant::now();
    let mut buf = vec![0u8; 4096];
    loop {
        tokio::select! {
            _ = until_true(&mut stop) => return,
            _ = tokio::time::sleep_until(next_browse) => {
                let _ = browser.query_once().await;
                next_browse = Instant::now() + browse_period;
            }
            _ = tokio::time::sleep_until(next_announce) => {
                let _ = advertiser.announce().await;
                next_announce = Instant::now() + reannounce;
            }
            r = transport.recv_from(&mut buf) => match r {
                Ok((n, src)) if n >= 12 => {
                    let pkt = buf[..n].to_vec();
                    if u16::from_be_bytes([pkt[2], pkt[3]]) & FLAG_RESPONSE != 0 {
                        browser.handle_response(&pkt, &src, &mut last_requery).await;
                    } else {
                        advertiser.handle_query(&pkt, &src, &mut state).await;
                    }
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::ConnectionAborted => return,
                Err(_) => tokio::time::sleep(RECV_ERROR_BACKOFF).await,
            },
        }
    }
}
