//! Bounded TCP port scan. The scan connects; it never builds a command.

use std::io;
use std::net::IpAddr;
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;
use tokio::sync::watch;

/// The most ports one scan may try.
pub const MAX_SCAN_PORTS: u16 = 32;
/// Bytes read from an accepted connection while looking for a fixed banner prefix.
pub const MAX_BANNER_BYTES: usize = 64;

/// Cooperative cancel for a scan. The flag is stored, so a cancel before the next poll is visible.
#[derive(Clone, Debug)]
pub struct ScanControl {
    cancel: watch::Sender<bool>,
}

impl ScanControl {
    pub fn new() -> Self {
        let (cancel, _) = watch::channel(false);
        Self { cancel }
    }

    pub fn cancel(&self) {
        // send_replace stores the flag even when no scan is subscribed yet.
        self.cancel.send_replace(true);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.cancel.borrow()
    }

    fn subscribe(&self) -> watch::Receiver<bool> {
        self.cancel.subscribe()
    }
}

impl Default for ScanControl {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ScanError {
    #[error("port scan count must be 1..={MAX_SCAN_PORTS}")]
    Unbounded,
    #[error("port scan range is not valid")]
    InvalidPort,
    #[error("port scan banner prefix is too long")]
    Banner,
    #[error("port scan was cancelled")]
    Cancelled,
}

/// Probe `count` ports from `start` on `ip`. A match is a TCP accept whose first bytes start with
/// `banner_prefix`. An empty prefix matches any accept. The prefix is compared, never executed.
pub async fn scan_ports(
    ip: IpAddr,
    start: u16,
    count: u16,
    probe: Duration,
    control: &ScanControl,
    banner_prefix: &[u8],
) -> Result<Option<u16>, ScanError> {
    if count == 0 || count > MAX_SCAN_PORTS {
        return Err(ScanError::Unbounded);
    }
    if start == 0 || banner_prefix.len() > MAX_BANNER_BYTES {
        return Err(if start == 0 {
            ScanError::InvalidPort
        } else {
            ScanError::Banner
        });
    }
    let last = start.checked_add(count - 1).ok_or(ScanError::InvalidPort)?;
    for port in start..=last {
        if control.is_cancelled() {
            return Err(ScanError::Cancelled);
        }
        match probe_port(ip, port, probe, control, banner_prefix).await {
            Ok(true) => return Ok(Some(port)),
            Ok(false) => {}
            Err(ScanError::Cancelled) => return Err(ScanError::Cancelled),
            Err(_) => {}
        }
    }
    Ok(None)
}

async fn probe_port(
    ip: IpAddr,
    port: u16,
    probe: Duration,
    control: &ScanControl,
    banner_prefix: &[u8],
) -> Result<bool, ScanError> {
    let mut cancel = control.subscribe();
    if *cancel.borrow() {
        return Err(ScanError::Cancelled);
    }
    let connect = TcpStream::connect((ip, port));
    tokio::pin!(connect);
    let mut stream = tokio::select! {
        biased;
        changed = cancel.wait_for(|cancelled| *cancelled) => {
            let _ = changed;
            return Err(ScanError::Cancelled);
        }
        result = tokio::time::timeout(probe, &mut connect) => match result {
            Ok(Ok(stream)) => stream,
            _ => return Ok(false),
        },
    };
    if banner_prefix.is_empty() {
        return Ok(true);
    }
    let mut buf = [0u8; MAX_BANNER_BYTES];
    let need = banner_prefix.len();
    let read = tokio::select! {
        biased;
        changed = cancel.wait_for(|cancelled| *cancelled) => {
            let _ = changed;
            return Err(ScanError::Cancelled);
        }
        result = tokio::time::timeout(probe, read_prefix(&mut stream, &mut buf, need)) => result,
    };
    match read {
        Ok(Ok(n)) => Ok(n >= need && buf[..n].starts_with(banner_prefix)),
        _ => Ok(false),
    }
}

async fn read_prefix(stream: &mut TcpStream, buf: &mut [u8], need: usize) -> io::Result<usize> {
    let mut got = 0;
    while got < need {
        let n = stream.read(&mut buf[got..]).await?;
        if n == 0 {
            break;
        }
        got += n;
    }
    Ok(got)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpListener;

    fn local() -> IpAddr {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    }

    #[tokio::test]
    async fn refuses_an_unbounded_range_without_connecting() {
        let control = ScanControl::new();
        let error = scan_ports(
            local(),
            1,
            MAX_SCAN_PORTS + 1,
            Duration::from_millis(20),
            &control,
            b"GOAT2-TERM",
        )
        .await
        .unwrap_err();
        assert_eq!(error, ScanError::Unbounded);
        assert_eq!(
            scan_ports(local(), 0, 1, Duration::from_millis(20), &control, b"x")
                .await
                .unwrap_err(),
            ScanError::InvalidPort
        );
    }

    #[tokio::test]
    async fn finds_a_fixed_banner_and_does_not_treat_other_bytes_as_a_command() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let serve = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            sock.write_all(b"GOAT2-TERM v1").await.unwrap();
            std::future::pending::<()>().await;
        });
        let found = scan_ports(
            local(),
            port,
            1,
            Duration::from_millis(500),
            &ScanControl::new(),
            b"GOAT2-TERM",
        )
        .await
        .unwrap();
        assert_eq!(found, Some(port));
        serve.abort();

        let hostile = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let hostile_port = hostile.local_addr().unwrap().port();
        let serve = tokio::spawn(async move {
            let (mut sock, _) = hostile.accept().await.unwrap();
            sock.write_all(b"; rm -rf /").await.unwrap();
            std::future::pending::<()>().await;
        });
        let found = scan_ports(
            local(),
            hostile_port,
            1,
            Duration::from_millis(500),
            &ScanControl::new(),
            b"GOAT2-TERM",
        )
        .await
        .unwrap();
        assert_eq!(found, None);
        serve.abort();
    }

    #[tokio::test]
    async fn cancel_stops_a_scan_that_is_waiting_on_a_banner() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            let _ = ready_tx.send(());
            std::future::pending::<()>().await;
            drop(sock);
        });
        let control = ScanControl::new();
        let scan = tokio::spawn({
            let control = control.clone();
            async move {
                scan_ports(
                    local(),
                    port,
                    1,
                    Duration::from_secs(5),
                    &control,
                    b"GOAT2-TERM",
                )
                .await
            }
        });
        ready_rx.await.unwrap();
        control.cancel();
        assert_eq!(scan.await.unwrap(), Err(ScanError::Cancelled));
    }

    #[tokio::test]
    async fn cancel_before_start_does_not_connect() {
        let control = ScanControl::new();
        control.cancel();
        assert_eq!(
            scan_ports(
                local(),
                1,
                1,
                Duration::from_millis(20),
                &control,
                b"GOAT2-TERM"
            )
            .await
            .unwrap_err(),
            ScanError::Cancelled
        );
    }
}
