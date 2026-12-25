//! Pen binaries and the peer transport trait with its Pen service implementation.

use super::*;

/// The Pen binary of a channel: the copy beside the running goat2-host first (every release bundle ships
/// goat2-pen there: the server archive root, the desktop's resources/bin, the macOS app's Contents/Resources/bin),
/// then PATH, then `~/.local/bin`. On Windows the file is `goat2-pen.exe` (pen/install/install.ps1 puts a
/// standalone one in %LOCALAPPDATA%\Programs\goat2-pen, on PATH) and HOME is usually unset, so the name carries
/// EXE_SUFFIX and the home comes from the native profile.
///
/// It follows `GOAT_PEN_IMPL` ([goat2_mesh::pen::impl_selection], D5): with `rust` it finds `goat2-pen-rust` in the same
/// places and never Go instead, so all four consumers (supervisor, service transport, Raft dialer, child links) run
/// one implementation; a missing Rust executable is None (no Pen), never a quiet Go.
pub fn pen_binary(channel: PenChannel) -> Option<PathBuf> {
    pen_binary_for(channel, goat2_mesh::pen::impl_selection())
}

/// [pen_binary] for an explicit selection.
pub fn pen_binary_for(
    channel: PenChannel,
    selection: &goat2_mesh::pen::ImplSelection,
) -> Option<PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let program = resolve_pen_binary(
        &selection.binary_name(channel),
        exe_dir.as_deref(),
        std::env::var_os("PATH"),
        home_dir(),
    )?;
    check_pen(&program).ok()
}

/// `program`, when agents behind the Vault fence cannot change it. Pen runs without the fence. Without one it always is.
fn check_pen(program: &Path) -> std::io::Result<PathBuf> {
    goat2_engine_api::vault_fence::program::find(program, None, None)
        .map(|found| found.path)
        .inspect_err(|error| {
            goat2_host_kit::fenced_start::log_refusal("pen", error);
            tracing::warn!(program = %program.display(), %error, "Pen is not used");
        })
}

/// The Pen executable's file name for a channel and this process's `GOAT_PEN_IMPL`: `goat2-pen`, `goat2-dev-pen` by
/// default, `goat2-pen-rust`, `goat2-dev-pen-rust` with `rust`, plus `.exe` on Windows.
pub fn pen_binary_name(channel: PenChannel) -> String {
    goat2_mesh::pen::impl_selection().binary_name(channel)
}

/// Whether `path` (following symlinks) is an existing regular file that is executable on Unix.
pub(crate) fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// [pen_binary] without the process environment, so tests can drive it.
pub(super) fn resolve_pen_binary(
    name: &str,
    exe_dir: Option<&Path>,
    path_var: Option<std::ffi::OsString>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(bundled) = exe_dir
        .map(|dir| dir.join(name))
        .filter(|p| is_executable_file(p))
    {
        return Some(bundled);
    }
    let on_path = path_var.and_then(|paths| {
        goat2_engine_api::path_env::executable_folders(&paths)
            .map(|d| d.join(name))
            .find(|p| is_executable_file(p))
    });
    on_path.or_else(|| {
        let p = home?.join(".local").join("bin").join(name);
        is_executable_file(&p).then_some(p)
    })
}

/// The same native profile as the host service.
pub(super) fn home_dir() -> Option<PathBuf> {
    goat2_engine_api::home::host_home()
}

#[cfg(test)]
#[path = "transport_impl_tests.rs"]
mod impl_tests;

/// Transport opening one authenticated Pen 2 service stream to a mesh member.
/// Production uses [PenServiceTransport] (the Pen node's `service.dial`, else `goat2-pen pipe`); tests inject an
/// in-process duplex/loopback peer.
pub type TransportFuture = Pin<Box<dyn Future<Output = Result<PeerIo, LinkError>> + Send>>;

/// A stream with the path its session won, when the transport can tell (`goat2-pen pipe` from Pen 1.9 on).
pub type PathTransportFuture =
    Pin<Box<dyn Future<Output = Result<(PeerIo, Option<PathWatch>), LinkError>> + Send>>;

pub trait PeerTransport: Send + Sync + 'static {
    fn open(&self, target: ServiceTarget) -> TransportFuture;

    /// As [PeerTransport::open], with the path the stream's session won. A transport that cannot tell answers
    /// `None`, and the link's path stays unknown (never "direct").
    fn open_with_path(&self, target: ServiceTarget) -> PathTransportFuture {
        let open = self.open(target);
        Box::pin(async move { open.await.map(|io| (io, None)) })
    }

    /// A stream over the dialing node's primary relay only, with its path, for a link that runs on `current_relay`.
    /// None when that relay already is the primary (the node answers no_better_path without dialing), the primary does
    /// not carry the member now, or the transport or Pen node cannot dial it — never a stream on another relay or a
    /// direct path. Default: None.
    fn open_primary_relay(
        &self,
        _target: ServiceTarget,
        _current_relay: String,
    ) -> DirectTransportFuture {
        Box::pin(std::future::ready(None))
    }

    /// A stream over a direct path only, with its path (PERF-P1-08). None when nothing direct can be opened from here
    /// (no member address, no answer, a transport or Pen node that cannot) — never a relayed stream. Default: None.
    fn open_direct(&self, _target: ServiceTarget) -> DirectTransportFuture {
        Box::pin(std::future::ready(None))
    }
}

/// A direct-only stream with the path its session won, or None.
pub type DirectTransportFuture = Pin<Box<dyn Future<Output = Option<(PeerIo, PathWatch)>> + Send>>;

/// `open` with a path known as soon as the stream is (a transport that is not a pipe, or a test's).
pub fn with_path(open: TransportFuture, path: PenPath) -> PathTransportFuture {
    Box::pin(async move {
        let (_, known) = watch::channel(Some(path));
        Ok((open.await?, Some(known)))
    })
}

/// Production Pen 2 service transport: the stream through the Pen node's control socket (`service.dial`, no process),
/// or `goat2-pen pipe ... @goat2` with a node that cannot (crate::pen_dial).
pub struct PenServiceTransport {
    node: PenNode,
    binary: PathBuf,
}

impl PenServiceTransport {
    pub fn new(node: PenNode, binary: PathBuf) -> Self {
        Self { node, binary }
    }
}

impl PeerTransport for PenServiceTransport {
    fn open(&self, target: ServiceTarget) -> TransportFuture {
        let open = self.open_with_path(target);
        Box::pin(async move { open.await.map(|(io, _)| io) })
    }

    fn open_with_path(&self, target: ServiceTarget) -> PathTransportFuture {
        let node = self.node.clone();
        let binary = self.binary.clone();
        Box::pin(async move {
            // It was found when this transport was made, perhaps before the Vault fence was turned on.
            if goat2_engine_api::vault_fence::installed().is_some() {
                let program = binary.clone();
                goat2_host_kit::fenced_start::off_the_runtime(move || check_pen(&program))
                    .await
                    .map_err(|_| LinkError::Unreachable)?;
            }
            let stream = crate::pen_dial::open_pen_service(
                &node,
                &binary,
                &target,
                crate::pen_service::SERVICE,
            )
            .await
            .map_err(|_| LinkError::Unreachable)?;
            let path = stream.path();
            Ok((Box::pin(stream) as PeerIo, Some(path)))
        })
    }

    fn open_direct(&self, target: ServiceTarget) -> DirectTransportFuture {
        let node = self.node.clone();
        Box::pin(async move {
            let stream = crate::pen_dial::open_pen_service_direct(
                &node,
                &target,
                crate::pen_service::SERVICE,
            )
            .await
            .ok()??;
            let path = stream.path();
            matches!(*path.borrow(), Some(PenPath::Direct(_)))
                .then(|| (Box::pin(stream) as PeerIo, path.clone()))
        })
    }

    fn open_primary_relay(
        &self,
        target: ServiceTarget,
        current_relay: String,
    ) -> DirectTransportFuture {
        let node = self.node.clone();
        Box::pin(async move {
            let stream = crate::pen_dial::open_pen_service_primary(
                &node,
                &target,
                crate::pen_service::SERVICE,
                &current_relay,
            )
            .await
            .ok()??;
            let path = stream.path();
            matches!(&*path.borrow(), Some(PenPath::Relay(Some(url))) if url != &current_relay)
                .then(|| (Box::pin(stream) as PeerIo, path.clone()))
        })
    }
}
