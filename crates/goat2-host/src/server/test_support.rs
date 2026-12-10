use super::*;

pub(crate) use goat2_host_testkit::private_tempdir;

pub(super) fn fake_cfg(dir: &Path, port: u16) -> HostConfig {
    HostConfig {
        data_dir: dir.to_path_buf(),
        port,
        ui_token: None,
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: HostOwner::App,
        owner_id: None,
    }
}

/// A listener as Node or tokio opens it: SO_REUSEADDR on.
pub(super) fn reuse_listen(addr: SocketAddr) -> std::io::Result<tokio::net::TcpListener> {
    let socket = match addr {
        SocketAddr::V4(_) => tokio::net::TcpSocket::new_v4()?,
        SocketAddr::V6(_) => tokio::net::TcpSocket::new_v6()?,
    };
    #[cfg(unix)]
    socket.set_reuseaddr(true)?;
    socket.bind(addr)?;
    socket.listen(16)
}
