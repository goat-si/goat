//! The MCP servers from GOAT's settings in a session that runs without the fence, such as one of Claude on macOS.
//!
//! The provider starts them itself, and what they run lies where agents can write: the cache of `npx`, a folder with scripts. So
//! they run behind the fence although the session does not. They keep working and see no more than a fenced agent does. That
//! also covers a server that a linked machine added.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use goat2_engine_api::vault_fence::{FenceRequest, PrivateFolder};
use goat2_engine_api::{ExternalMcpTransport, SessionSpec};

/// How many sessions of a thread have such servers.
static THREADS: Mutex<BTreeMap<String, usize>> = Mutex::new(BTreeMap::new());

fn threads() -> MutexGuard<'static, BTreeMap<String, usize>> {
    THREADS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether a session of `thread` without the fence has servers behind it. They count as running until it ends.
pub fn has_fenced_servers(thread: &str) -> bool {
    threads().contains_key(thread)
}

/// Held for as long as the session may start its servers.
#[derive(Debug)]
pub struct FencedServers {
    thread: String,
    /// Not used by anybody, so that the servers count as running.
    _request: FenceRequest,
    _folder: PrivateFolder,
}

impl FencedServers {
    #[cfg(unix)]
    fn new(thread: &str, request: FenceRequest, folder: PrivateFolder) -> Arc<Self> {
        *threads().entry(thread.to_owned()).or_default() += 1;
        Arc::new(Self {
            thread: thread.to_owned(),
            _request: request,
            _folder: folder,
        })
    }
}

impl Drop for FencedServers {
    fn drop(&mut self) {
        let mut threads = threads();
        if let Some(count) = threads.get_mut(&self.thread) {
            *count -= 1;
            if *count == 0 {
                threads.remove(&self.thread);
            }
        }
    }
}

fn is_program(transport: &ExternalMcpTransport) -> bool {
    matches!(transport, ExternalMcpTransport::Stdio { .. })
}

/// Put the servers of `spec` behind the fence when its session is not. The error is for the person, and then the session must not
/// start with them. `folder` is where the session works.
pub async fn fence_servers(
    spec: &mut SessionSpec,
    folder: &Path,
) -> Result<Option<Arc<FencedServers>>, String> {
    let has_programs = (spec.external_mcp_servers.iter()).any(|one| is_program(&one.transport));
    let Some(fence) = goat2_engine_api::vault_fence::installed() else {
        return Ok(None);
    };
    if spec.vault_fence.is_some() || !has_programs {
        return Ok(None);
    }
    #[cfg(unix)]
    {
        use goat2_engine_api::vault_fence::{FenceDecision, FenceScope};

        let folder = folder.to_path_buf();
        let asked = tokio::task::spawn_blocking(move || {
            let scope = FenceScope::Work {
                folder: &folder,
                private_folders: &[],
            };
            let request = match fence.decide(scope) {
                FenceDecision::Plain => return Ok(None),
                FenceDecision::Fenced(request) => request,
                FenceDecision::Refuse(error) => return Err(error.to_string()),
            };
            let made = fence.private_folder().and_then(|folder| {
                let folder = folder.ok_or(std::io::ErrorKind::Unsupported)?;
                let start = request.for_another_starter(folder.path())?;
                Ok((folder, start))
            });
            let (folder, start) = made.map_err(|error| error.to_string())?;
            Ok(Some((request, folder, start)))
        });
        let answer = asked.await.map_err(|error| error.to_string())?;
        let answer = answer.map_err(|why| {
            format!("GOAT could not put this session's MCP servers behind the Vault fence: {why}")
        })?;
        let Some((request, folder, (program, first))) = answer else {
            return Ok(None);
        };
        for server in &mut spec.external_mcp_servers {
            if let ExternalMcpTransport::Stdio { command, args, .. } = &mut server.transport {
                let own = std::mem::replace(command, program.clone());
                let rest = std::mem::take(args);
                *args = first.iter().cloned().chain([own]).chain(rest).collect();
            }
        }
        let thread = spec.thread_id.as_str();
        Ok(Some(FencedServers::new(thread, request, folder)))
    }
    #[cfg(not(unix))]
    {
        let _ = (fence, folder);
        Ok(None)
    }
}
