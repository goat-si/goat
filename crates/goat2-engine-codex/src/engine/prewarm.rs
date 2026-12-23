//! A reservation belongs to one admitted user start. A warm app-server has received
//! no initialize, instructions, MCP registrations or thread request. No idle refill.
//! A fenced one records its outcome in a slot of its own, which moves to the session that takes it.
use super::*;
use crate::process::{Confirmed, Starting};
use goat2_engine_api::vault_fence::FenceRequest;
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
        if spec.resume.is_some() {
            return None;
        }
        let permit = CAPACITY.try_acquire().ok()?;
        let (mut launch, _) = launch_for(&factory.options, spec).ok()?;
        launch.memory_limit = goat2_engine_api::agent_memory_limit::MemoryLimit::Own;
        launch.program = launch.resolved_program().ok()?;
        launch.fence = (spec.vault_fence.as_ref()).map(FenceRequest::with_own_slot);
        let key = Key::new(spec, &launch, hooks)?;
        let starting = ChildProcess::begin(&launch).ok()?;
        let (request, rx) = oneshot::channel();
        tokio::spawn(confirm_and_park(starting, rx, Instant::now() + TTL, permit));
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
        let child = rx.await.ok()?;
        // The requests are equal, but the outcome is still in the slot of the kept process.
        if let (Some(session), Some(kept)) = (&launch.fence, &self.key.launch.fence)
            && !kept.outcome().is_some_and(|got| session.record(got.clone()))
        {
            return None;
        }
        Some(child)
    }
}

/// Wait for the fence before [park]. A claim that arrives meanwhile waits too, within the same deadline.
async fn confirm_and_park(
    starting: Starting,
    mut request: oneshot::Receiver<Claim>,
    deadline: Instant,
    permit: SemaphorePermit<'_>,
) {
    let confirm = async {
        match starting.confirm().await? {
            Confirmed::Running(child) => Ok(child),
            Confirmed::Plain(plain) => plain.spawn(),
        }
    };
    let mut claim = None;
    let child: std::io::Result<ChildProcess> = {
        tokio::pin!(confirm);
        loop {
            // Returning drops the start, which kills what it started.
            tokio::select! {
                biased;
                child = &mut confirm => break child,
                _ = tokio::time::sleep_until(deadline) => return,
                claimed = &mut request, if claim.is_none() => match claimed {
                    Ok(claimed) => claim = Some(claimed),
                    Err(_) => return,
                },
            }
        }
    };
    // The session's own start reports what is wrong.
    let Ok(child) = child else { return };
    if let Some(claimed) = claim {
        let (tx, rx) = oneshot::channel();
        let _ = tx.send(claimed);
        request = rx;
    }
    park(child, request, deadline, permit).await;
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
