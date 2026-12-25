//! A reservation belongs to one admitted user start. A warm app-server has received
//! no initialize, instructions, MCP registrations or thread request. No idle refill.
use super::fence::Purpose;
use super::*;
use goat2_engine_api::vault_fence;
use goat2_engine_api::version_cache::Executable;
use std::sync::Mutex;
use tokio::sync::{Semaphore, SemaphorePermit};

static CAPACITY: Semaphore = Semaphore::const_new(1);
const TTL: Duration = Duration::from_secs(3);

#[derive(PartialEq, Eq)]
struct Key {
    thread: ThreadId,
    instance: String,
    generations: (u64, u64, u64),
    hooks: u64,
    executable: Executable,
    launch: Launch,
}

impl Key {
    fn new(spec: &SessionSpec, launch: &Launch, hooks: u64) -> Option<Self> {
        if spec.resume.is_some() {
            return None;
        }
        Some(Self {
            thread: spec.thread_id.clone(),
            instance: spec.engine.provider_instance_id.to_string(),
            generations: (
                spec.host_generation,
                spec.process_generation,
                spec.provider_catalog_epoch,
            ),
            hooks,
            executable: Executable::read(&launch.resolved_program().ok()?)?,
            launch: launch.clone(),
        })
    }
}

type Claim = oneshot::Sender<ChildProcess>;

pub(super) struct Reservation {
    key: Key,
    request: Mutex<Option<oneshot::Sender<Claim>>>,
}

impl Reservation {
    pub(super) fn start(
        factory: &CodexEngineFactory,
        spec: &SessionSpec,
        hooks: u64,
    ) -> Option<Arc<Self>> {
        // Behind a Vault fence, or beside one, each start waits for the host's answer.
        let is_fenced = spec.vault_fence.is_some();
        if spec.resume.is_some() || is_fenced || vault_fence::active().is_some() {
            return None;
        }
        // These settings can change with the program's version, which a warm start does not read.
        let args = instance_options(&factory.options, spec.launch()).extra_args;
        if !crate::launch_control::split(&args, Path::new(""))
            .1
            .is_empty()
        {
            return None;
        }
        let permit = CAPACITY.try_acquire().ok()?;
        let (mut launch, _) = launch_for(&factory.options, spec, Purpose::Session).ok()?;
        launch.memory_limit = goat2_engine_api::agent_memory_limit::MemoryLimit::Own;
        launch.program = launch.resolved_program().ok()?;
        let key = Key::new(spec, &launch, hooks)?;
        let child = ChildProcess::spawn(&launch).ok()?;
        let (request, rx) = oneshot::channel();
        tokio::spawn(park(child, rx, Instant::now() + TTL, permit));
        Some(Arc::new(Self {
            key,
            request: Mutex::new(Some(request)),
        }))
    }

    pub(super) async fn take(
        &self,
        spec: &SessionSpec,
        launch: &Launch,
        hooks: u64,
    ) -> Option<ChildProcess> {
        let request = self.request.lock().ok()?.take()?;
        if self.key != Key::new(spec, launch, hooks)? {
            return None;
        }
        let (tx, rx) = oneshot::channel();
        request.send(tx).ok()?;
        rx.await.ok()
    }
}

/// The owner dropping the request cancels immediately. Expiry is one absolute deadline,
/// so even a delayed task cannot serve an expired reservation.
async fn park(
    mut child: ChildProcess,
    request: oneshot::Receiver<Claim>,
    deadline: Instant,
    _permit: SemaphorePermit<'_>,
) {
    tokio::select! {
        biased;
        _ = tokio::time::sleep_until(deadline) => {}
        _ = child.wait() => {}
        claim = request => {
            if let Ok(claim) = claim && Instant::now() < deadline && child.still_running() {
                match claim.send(child) {
                    Ok(()) => return,
                    Err(unclaimed) => child = unclaimed,
                }
            }
        }
    }
    child.terminate_group().await;
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use tokio::io::AsyncBufReadExt;

    #[tokio::test]
    async fn unused_prewarm_reaps_the_ready_process_and_releases_capacity() {
        let launch = Launch::new("/bin/sh")
            .without_host_identity()
            .arg("-c")
            .arg("echo ready; read line");
        let mut child = ChildProcess::spawn(&launch).unwrap();
        let mut lines = tokio::io::BufReader::new(child.take_stdout().unwrap()).lines();
        let ready = tokio::time::timeout(Duration::from_secs(10), lines.next_line())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(ready.as_deref(), Some("ready"));
        let pid = child.pid();
        let (_owner, rx) = oneshot::channel();
        let permit = CAPACITY.try_acquire().unwrap();
        tokio::time::pause();
        let task = tokio::spawn(park(child, rx, Instant::now() + TTL, permit));
        tokio::time::advance(TTL).await;
        tokio::time::resume();
        task.await.unwrap();
        assert!(!crate::process::group_exists(pid));
        assert_eq!(CAPACITY.available_permits(), 1);
    }
}
