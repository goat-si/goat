//! Recordings of a phone's screen. One task owns a recording from its first to its last byte: the
//! process on the phone and the files on both sides. A call that is dropped leaves nothing behind
//! that nobody ends.
//!
//! The task looks at the phone all the time and throws the recording away when the lease ends, the
//! phone locks, or a password field or a protected app shows. Looking leaves gaps, so on Android the app switches of the
//! whole time are read before the file is given out. A simulator keeps no such list.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};
use std::time::{Duration, SystemTime};

use goat2_phone::{PhoneToolCall, PhoneToolError, ScreenCheck, ToolFence};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncRead, BufReader};
use tokio::process::Child;
use tokio::sync::{oneshot, watch};
use tokio::time::Instant;

use super::super::actions_android::{keyguard_shown, shown_apps};
use super::run::{StartLine, ToolRunner, create_private_dir, keep_newest, shell};
use super::{Denies, refused};

const LOOK_EVERY: Duration = Duration::from_millis(500);
/// Android names no app for a moment while apps change.
const MAX_BLIND_LOOKS: u32 = 3;
/// A screen that moves, or that another call reads, gives no answer for a moment.
const MAX_UNREADABLE_LOOKS: u32 = 4;
const START_DEADLINE: Duration = Duration::from_secs(10);
const END_DEADLINE: Duration = Duration::from_secs(8);
const PULL_DEADLINE: Duration = Duration::from_secs(90);
/// The recorder ends by itself this long after the time the caller asked for, should this host be gone.
const BACKSTOP_SECS: u64 = 5;
const KEEP_RECORDINGS: usize = 10;
const REMOTE_PREFIX: &str = "/data/local/tmp/goat-rec-";
/// Entries of the event log that name the app that came to the front.
const FRONT_TAGS: [&str; 5] = [
    "wm_set_resumed_activity",
    "wm_resume_activity",
    "wm_create_activity",
    "am_set_resumed_activity",
    "am_resume_activity",
];

pub(super) enum Source {
    Android { serial: String, denies: Denies },
    Simulator { udid: String },
}

type Outcome = Result<Value, PhoneToolError>;

struct Recording {
    owner: String,
    stop: Option<oneshot::Sender<()>>,
    /// None while it runs. The result waits here, also when the call that asked for it was dropped.
    result: watch::Receiver<Option<Outcome>>,
}

impl Recording {
    /// A task that ended without a result counts as finished too.
    fn is_finished(&self) -> bool {
        self.result.borrow().is_some() || self.result.has_changed().is_err()
    }
}

pub(super) struct Recordings {
    folder: PathBuf,
    open: StdMutex<HashMap<String, Recording>>,
}

impl Recordings {
    pub(super) fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            open: StdMutex::default(),
        }
    }

    fn open(&self) -> MutexGuard<'_, HashMap<String, Recording>> {
        self.open.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(super) async fn start(
        &self,
        runner: Arc<dyn ToolRunner>,
        source: Source,
        call: PhoneToolCall,
        max_ms: u64,
    ) -> Outcome {
        create_private_dir(&self.folder).map_err(|_| refused("recording_failed"))?;
        let (started_tx, started_rx) = oneshot::channel();
        let (stop_tx, stop_rx) = oneshot::channel();
        let (result_tx, result_rx) = watch::channel(None);
        let result_seen = result_rx.clone();
        let own = {
            let mut open = self.open();
            match open.get(&call.device_id) {
                Some(known) if !known.is_finished() => return Err(refused("recording_active")),
                // Nobody asked for the earlier one.
                Some(_) => forget(open.remove(&call.device_id)),
                None => {}
            }
            if open.values().all(Recording::is_finished) {
                prune(&self.folder);
            }
            let id = uuid::Uuid::new_v4().simple().to_string();
            let job = Job {
                runner,
                source,
                fence: call.fence,
                max: Duration::from_millis(max_ms),
                part: self.folder.join(format!("{id}.part")),
                file: self.folder.join(format!("{id}.mp4")),
                remote: format!("{REMOTE_PREFIX}{id}.mp4"),
            };
            let recording = Recording {
                owner: call.owner,
                stop: Some(stop_tx),
                result: result_rx,
            };
            tokio::spawn(async move {
                let outcome = job.run(started_tx, stop_rx).await;
                let _ = result_tx.send(Some(outcome));
            });
            open.insert(call.device_id.clone(), recording);
            result_seen
        };
        match started_rx.await {
            Ok(Ok(())) => Ok(json!({ "recording": true, "maxMs": max_ms })),
            Ok(Err(err)) => {
                self.take(&call.device_id, &own);
                Err(err)
            }
            Err(_) => Err(refused("recording_failed")),
        }
    }

    pub(super) async fn stop(&self, device_id: &str, owner: &str) -> Outcome {
        let mut result = {
            let mut open = self.open();
            let recording = open
                .get_mut(device_id)
                .filter(|r| r.owner == owner)
                .ok_or(refused("recording_not_found"))?;
            if let Some(stop) = recording.stop.take() {
                let _ = stop.send(());
            }
            recording.result.clone()
        };
        let outcome = match result.wait_for(Option::is_some).await {
            Ok(outcome) => outcome.clone(),
            Err(_) => None,
        };
        if !self.take(device_id, &result) {
            // A later start deleted this one, together with its file.
            return Err(refused("recording_failed"));
        }
        outcome.unwrap_or(Err(refused("recording_failed")))
    }

    /// Removes the recording whose result this is. False when another one has taken its place.
    fn take(&self, device_id: &str, result: &watch::Receiver<Option<Outcome>>) -> bool {
        let mut open = self.open();
        let same = open
            .get(device_id)
            .is_some_and(|r| r.result.same_channel(result));
        if same {
            open.remove(device_id);
        }
        same
    }
}

/// Deletes the file of a finished recording that nobody took.
fn forget(recording: Option<Recording>) {
    if let Some(recording) = recording
        && let Some(Ok(value)) = &*recording.result.borrow()
        && let Some(path) = value["path"].as_str()
    {
        let _ = std::fs::remove_file(path);
    }
}

/// Removes what a host that ended left unfinished, and the oldest recordings above the limits.
fn prune(folder: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let mut kept: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        match path.extension().and_then(|e| e.to_str()) {
            Some("mp4") => {
                if let Ok(meta) = entry.metadata() {
                    let at = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                    kept.push((at, meta.len(), path));
                }
            }
            Some("part") => {
                let _ = std::fs::remove_file(path);
            }
            _ => {}
        }
    }
    keep_newest(kept, KEEP_RECORDINGS);
}

struct Job {
    runner: Arc<dyn ToolRunner>,
    source: Source,
    fence: Arc<dyn ToolFence>,
    max: Duration,
    part: PathBuf,
    file: PathBuf,
    remote: String,
}

/// A recorder that runs. `pid` is its number on the phone.
struct Running {
    child: Child,
    pid: Option<u32>,
    /// The clock of the phone when it began.
    since: u64,
}

impl Job {
    async fn run(
        self,
        started: oneshot::Sender<Result<(), PhoneToolError>>,
        stop: oneshot::Receiver<()>,
    ) -> Outcome {
        let outcome = match self.begin().await {
            Ok(running) => {
                let _ = started.send(Ok(()));
                self.watch(running, stop).await
            }
            Err(err) => {
                let _ = started.send(Err(err));
                Err(err)
            }
        };
        if let Source::Android { serial, .. } = &self.source {
            let _ = shell(&*self.runner, serial, &["rm", "-f", &self.remote]).await;
        }
        let _ = std::fs::remove_file(&self.part);
        if outcome.is_err() {
            let _ = std::fs::remove_file(&self.file);
        }
        outcome
    }

    async fn begin(&self) -> Result<Running, PhoneToolError> {
        let failed = refused("recording_failed");
        let mut since = 0;
        // Before the first picture there is no excuse for not knowing what is on the screen.
        match self.look().await {
            Look::Clear => {}
            Look::Blind | Look::Unreadable => return Err(refused("foreground_app_unknown")),
            Look::Refused(code) => return Err(refused(code)),
        }
        let limit = (self.max.as_secs() + BACKSTOP_SECS).to_string();
        let mut child = match &self.source {
            Source::Android { serial, .. } => {
                since = self.phone_clock(serial).await.ok_or(failed)?;
                let _ = shell(
                    &*self.runner,
                    serial,
                    &["sh", "-c", &format!("rm -f {REMOTE_PREFIX}*")],
                )
                .await;
                let script = format!(
                    "echo $$; exec screenrecord --bit-rate 4000000 --time-limit {limit} {}",
                    self.remote
                );
                self.runner
                    .start("adb", &["-s", serial, "shell", &script], StartLine::Stdout)
                    .await
            }
            Source::Simulator { udid } => {
                let part = self.part.to_str().ok_or(failed)?;
                self.runner
                    .start(
                        "xcrun",
                        &[
                            "simctl",
                            "io",
                            udid,
                            "recordVideo",
                            "--codec=h264",
                            "--force",
                            part,
                        ],
                        StartLine::Stderr,
                    )
                    .await
            }
        }
        .map_err(|_| failed)?;
        let line = match (child.stdout.take(), child.stderr.take()) {
            (Some(out), _) => first_line(out).await,
            (_, Some(err)) => first_line(err).await,
            _ => None,
        };
        let pid = match (&self.source, line) {
            (Source::Android { .. }, Some(line)) => Some(line.trim().parse().map_err(|_| failed)?),
            (Source::Simulator { .. }, Some(_)) => None,
            (_, None) => {
                let _ = child.kill().await;
                return Err(failed);
            }
        };
        Ok(Running { child, pid, since })
    }

    async fn watch(&self, mut running: Running, mut stop: oneshot::Receiver<()>) -> Outcome {
        let begun = Instant::now();
        let limit = tokio::time::sleep(self.max);
        tokio::pin!(limit);
        let (mut blind, mut unreadable) = (0, 0);
        let mut ended = loop {
            tokio::select! {
                // A look can take longer than the recorder waits after the limit, so the order counts.
                biased;
                // Also when the one who could stop it is gone.
                _ = &mut stop => break Ok("stopped"),
                () = &mut limit => break Ok("time_limit"),
                _ = running.child.wait() => break Err("recording_failed"),
                () = tokio::time::sleep(LOOK_EVERY) => {}
            }
            match self.look().await {
                Look::Clear => (blind, unreadable) = (0, 0),
                Look::Unreadable if unreadable + 1 < MAX_UNREADABLE_LOOKS => unreadable += 1,
                Look::Unreadable => break Err("recording_unverified"),
                Look::Blind if blind + 1 < MAX_BLIND_LOOKS => blind += 1,
                Look::Blind => break Err("foreground_app_unknown"),
                Look::Refused(code) => break Err(code),
            }
        };
        let length = begun.elapsed();
        // What opened since the last look is on the recording too.
        if ended.is_ok()
            && let Err(code) = self.last_look().await
        {
            ended = Err(code);
        }
        let finished = self.interrupt(&mut running).await;
        let ended = ended.map_err(refused)?;
        if !finished {
            return Err(refused("recording_failed"));
        }
        self.fetch().await?;
        self.check_history(running.since).await?;
        // The lease may have ended while the file was on its way.
        if !self.fence.holds().await {
            return Err(refused("control_locked"));
        }
        let size = std::fs::metadata(&self.part).map(|m| m.len()).unwrap_or(0);
        if size == 0 {
            return Err(refused("recording_failed"));
        }
        keep_private(&self.part)
            .and_then(|()| std::fs::rename(&self.part, &self.file))
            .map_err(|_| refused("recording_failed"))?;
        Ok(json!({
            "path": self.file,
            "size": size,
            "durationMs": length.as_millis() as u64,
            "endedBy": ended,
            "appsChecked": matches!(self.source, Source::Android { .. }),
        }))
    }

    /// The end of a recording has to be clear. A moment without an answer is asked again.
    async fn last_look(&self) -> Result<(), &'static str> {
        let mut code = "recording_unverified";
        for _ in 0..MAX_BLIND_LOOKS {
            match self.look().await {
                Look::Clear => return Ok(()),
                Look::Refused(code) => return Err(code),
                Look::Blind => code = "foreground_app_unknown",
                Look::Unreadable => code = "recording_unverified",
            }
            tokio::time::sleep(LOOK_EVERY).await;
        }
        Err(code)
    }

    async fn phone_clock(&self, serial: &str) -> Option<u64> {
        let raw = shell(&*self.runner, serial, &["date", "+%s"]).await?;
        raw.trim().parse().ok()
    }

    async fn look(&self) -> Look {
        if !self.fence.holds().await {
            return Look::Refused("control_locked");
        }
        let screen = match self.fence.screen().await {
            ScreenCheck::Clear => Look::Clear,
            ScreenCheck::Unreadable => Look::Unreadable,
            ScreenCheck::Refused(code) => return Look::Refused(code),
        };
        let Source::Android { serial, denies } = &self.source else {
            return screen;
        };
        let (all, visible) = tokio::join!(
            shell(&*self.runner, serial, &["dumpsys", "window"]),
            shell(&*self.runner, serial, &["dumpsys", "window", "visible"])
        );
        let (Some(all), Some(visible)) = (all, visible) else {
            return Look::Blind;
        };
        if keyguard_shown(&all) {
            return Look::Refused("device_locked");
        }
        match shown_apps(&all, &visible) {
            None => Look::Blind,
            Some(apps) if apps.iter().any(|app| denies(app)) => Look::Refused("hard_denied_app"),
            Some(_) => screen,
        }
    }

    /// Ends the recorder so that it finishes its file. False when it did not end by itself.
    async fn interrupt(&self, running: &mut Running) -> bool {
        match (&self.source, running.pid) {
            (Source::Android { serial, .. }, Some(pid)) => {
                let _ = shell(&*self.runner, serial, &["kill", "-2", &pid.to_string()]).await;
            }
            _ => interrupt_child(&running.child),
        }
        if tokio::time::timeout(END_DEADLINE, running.child.wait())
            .await
            .is_ok()
        {
            return true;
        }
        if let (Source::Android { serial, .. }, Some(pid)) = (&self.source, running.pid) {
            let _ = shell(&*self.runner, serial, &["kill", "-9", &pid.to_string()]).await;
        }
        let _ = running.child.kill().await;
        false
    }

    async fn fetch(&self) -> Result<(), PhoneToolError> {
        let Source::Android { serial, .. } = &self.source else {
            return Ok(());
        };
        let failed = refused("recording_failed");
        let part = self.part.to_str().ok_or(failed)?;
        let args = ["-s", serial, "pull", &self.remote, part];
        match self.runner.run("adb", &args, PULL_DEADLINE).await {
            Ok(output) if output.status.success() => Ok(()),
            _ => Err(failed),
        }
    }

    async fn check_history(&self, since: u64) -> Result<(), PhoneToolError> {
        let Source::Android { serial, denies } = &self.source else {
            return Ok(());
        };
        let log = shell(
            &*self.runner,
            serial,
            &["logcat", "-d", "-b", "events", "-v", "epoch"],
        )
        .await
        .unwrap_or_default();
        match fronted_since(&log, since) {
            None => Err(refused("recording_unverified")),
            Some(apps) if apps.iter().any(|app| denies(app)) => Err(refused("hard_denied_app")),
            Some(_) => Ok(()),
        }
    }
}

enum Look {
    Clear,
    /// The phone did not name its apps.
    Blind,
    /// The phone did not show its screen, so a password field may be on it.
    Unreadable,
    Refused(&'static str),
}

/// The apps that came to the front since `since`. None when the log does not reach back that far.
pub(super) fn fronted_since(log: &str, since: u64) -> Option<Vec<&str>> {
    let stamp = |line: &str| line.split_whitespace().next()?.parse::<f64>().ok();
    let oldest = log.lines().find_map(stamp)?;
    // The clock was read in whole seconds, so the same second may be a later moment of it.
    if oldest >= since as f64 {
        return None;
    }
    let apps = log
        .lines()
        .filter(|line| stamp(line).is_some_and(|at| at >= since as f64))
        .filter(|line| FRONT_TAGS.iter().any(|tag| line.contains(tag)))
        .flat_map(|line| line.split(['[', ',', ']', ' ']))
        .filter_map(|word| word.split_once('/').map(|(app, _)| app))
        .filter(|app| app.contains('.'))
        .collect();
    Some(apps)
}

async fn first_line(stream: impl AsyncRead + Unpin + Send + 'static) -> Option<String> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let read = tokio::time::timeout(START_DEADLINE, reader.read_line(&mut line)).await;
    // Goes on reading, or the recorder would stop at a pipe nobody empties.
    tokio::spawn(async move {
        let _ = tokio::io::copy(&mut reader, &mut tokio::io::sink()).await;
    });
    matches!(read, Ok(Ok(count)) if count > 0).then_some(line)
}

fn keep_private(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(unix)]
fn interrupt_child(child: &Child) {
    if let Some(pid) = child.id().and_then(|pid| i32::try_from(pid).ok()) {
        // SAFETY: the child is not reaped yet, so its number still belongs to it.
        unsafe { libc::kill(pid, libc::SIGINT) };
    }
}

#[cfg(not(unix))]
fn interrupt_child(_child: &Child) {}
