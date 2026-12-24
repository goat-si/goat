//! Loopback SOCKS5 proxy with checked, pinned destinations.
use super::egress::{self, AgentPolicy, EgressOptions, Lookup};
use std::{
    future::Future,
    io,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::{JoinHandle, JoinSet},
};

pub(crate) type LoopbackAuthorizer = dyn Fn(&str, u16) -> bool + Send + Sync;
/// How long a loopback connection waits for its grant: the browser announces a WebSocket on another
/// channel than the one it connects on, so the connection may come first.
const GRANT_WAIT: Duration = Duration::from_secs(1);
const GRANT_POLL: Duration = Duration::from_millis(20);
pub(crate) struct ProxyConfig {
    pub allow_loopback: bool,
    pub authorize_loopback: Option<Arc<LoopbackAuthorizer>>,
    pub policy: Arc<dyn Fn() -> AgentPolicy + Send + Sync>,
    pub lookup: Option<Arc<Lookup>>,
}
pub(crate) struct EgressProxy {
    pub addr: SocketAddr,
    task: JoinHandle<()>,
}
impl EgressProxy {
    pub(crate) async fn start(config: ProxyConfig) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let addr = listener.local_addr()?;
        let config = Arc::new(config);
        let task = tokio::spawn(async move {
            let mut tasks = JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => match accepted {
                        Ok((stream, _)) => { let config = config.clone(); tasks.spawn(async move { let _ = handle(stream, config).await; }); }
                        Err(_) => break,
                    },
                    Some(_) = tasks.join_next(), if !tasks.is_empty() => {},
                }
            }
        });
        Ok(Self { addr, task })
    }
    pub(crate) fn proxy_url(&self) -> String {
        format!("socks5://{}", self.addr)
    }
    #[cfg(test)]
    pub(crate) async fn close(mut self) {
        self.task.abort();
        let _ = (&mut self.task).await;
    }
}
impl Drop for EgressProxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}
async fn reply(stream: &mut TcpStream, code: u8) -> io::Result<()> {
    stream.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0]).await
}
async fn handshake(stream: &mut TcpStream) -> io::Result<Option<(String, u16)>> {
    let mut greeting = [0; 2];
    stream.read_exact(&mut greeting).await?;
    let mut methods = vec![0; greeting[1] as usize];
    stream.read_exact(&mut methods).await?;
    if greeting[0] != 5 || !methods.contains(&0) {
        stream.write_all(&[5, 255]).await?;
        return Ok(None);
    }
    stream.write_all(&[5, 0]).await?;
    let mut req = [0; 4];
    stream.read_exact(&mut req).await?;
    if req[0] != 5 || req[2] != 0 || req[1] != 1 {
        reply(stream, 7).await?;
        return Ok(None);
    }
    let host = match req[3] {
        1 => {
            let mut bytes = [0; 4];
            stream.read_exact(&mut bytes).await?;
            Ipv4Addr::from(bytes).to_string()
        }
        4 => {
            let mut bytes = [0; 16];
            stream.read_exact(&mut bytes).await?;
            Ipv6Addr::from(bytes).to_string()
        }
        3 => {
            let n = stream.read_u8().await?;
            let mut bytes = vec![0; n as usize];
            stream.read_exact(&mut bytes).await?;
            match String::from_utf8(bytes) {
                Ok(h) if !h.is_empty() && h.is_ascii() => h,
                _ => {
                    reply(stream, 2).await?;
                    return Ok(None);
                }
            }
        }
        _ => {
            reply(stream, 8).await?;
            return Ok(None);
        }
    };
    let port = stream.read_u16().await?;
    if port == 0 {
        reply(stream, 7).await?;
        return Ok(None);
    }
    Ok(Some((host, port)))
}
async fn wait_with_early<T>(
    client: &mut TcpStream,
    early: &mut Vec<u8>,
    future: impl Future<Output = T>,
) -> io::Result<T> {
    tokio::pin!(future);
    let mut buffer = [0; 8192];
    loop {
        tokio::select! {
            result = &mut future => return Ok(result),
            read = client.read(&mut buffer) => {
                let n = read?;
                if n == 0 { return Err(io::Error::from(io::ErrorKind::UnexpectedEof)); }
                if early.len() + n > 64 * 1024 { return Err(io::Error::from(io::ErrorKind::InvalidData)); }
                early.extend_from_slice(&buffer[..n]);
            }
        }
    }
}
async fn granted_soon(authorize: &LoopbackAuthorizer, host: &str, port: u16) -> bool {
    let until = tokio::time::Instant::now() + GRANT_WAIT;
    loop {
        if authorize(host, port) {
            return true;
        }
        if !egress::is_explicit_loopback_host(host) || tokio::time::Instant::now() >= until {
            return false;
        }
        tokio::time::sleep(GRANT_POLL).await;
    }
}
async fn handle(mut client: TcpStream, config: Arc<ProxyConfig>) -> io::Result<()> {
    let request = tokio::time::timeout(Duration::from_secs(15), handshake(&mut client)).await;
    let Ok(Ok(Some((host, port)))) = request else {
        return Ok(());
    };
    let policy = (config.policy)();
    let canonical = if host.parse::<Ipv6Addr>().is_ok() {
        format!("[{host}]")
    } else {
        host.clone()
    };
    if policy
        .refusal(&format!("http://{canonical}:{port}/"))
        .is_some()
    {
        reply(&mut client, 2).await?;
        return Ok(());
    }
    let mut early = Vec::new();
    let allow_loopback = config.allow_loopback
        && match config.authorize_loopback.as_deref() {
            None => true,
            Some(authorize) => {
                let granted = granted_soon(authorize, &host, port);
                wait_with_early(&mut client, &mut early, granted).await?
            }
        };
    let lookup: &Lookup = config.lookup.as_deref().unwrap_or(&egress::default_lookup);
    let addresses = wait_with_early(
        &mut client,
        &mut early,
        tokio::time::timeout(
            Duration::from_secs(15),
            egress::resolve_allowed_addresses(
                &host,
                port,
                EgressOptions { allow_loopback },
                lookup,
            ),
        ),
    )
    .await?;
    let Ok(Some(addresses)) = addresses else {
        reply(&mut client, 2).await?;
        return Ok(());
    };
    let upstream = wait_with_early(
        &mut client,
        &mut early,
        tokio::time::timeout(Duration::from_secs(15), async {
            for addr in addresses {
                if let Ok(s) = TcpStream::connect(addr).await {
                    return Some(s);
                }
            }
            None
        }),
    )
    .await?;
    let Ok(Some(mut upstream)) = upstream else {
        reply(&mut client, 4).await?;
        return Ok(());
    };
    reply(&mut client, 0).await?;
    upstream.write_all(&early).await?;
    tokio::io::copy_bidirectional(&mut client, &mut upstream).await?;
    Ok(())
}
#[cfg(test)]
#[path = "socks_tests.rs"]
mod tests;
