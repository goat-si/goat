use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;

use super::*;
use crate::speech::helper::HelperSpeechBackend;
use crate::speech::{ActiveAccelerator, SpeechBackend, SpeechService, SpeechSessionConfig};

fn setup_service_with_installed_model(tmp: &Path) -> Arc<SpeechService> {
    let service = SpeechService::new(tmp.to_path_buf(), "token".into());
    let model = service
        .model(&service.settings().model_id)
        .expect("default model exists in catalog");
    std::fs::create_dir_all(service.models().models_dir()).expect("create models dir");
    std::fs::File::create(service.models().models_dir().join(&model.filename))
        .expect("create model file")
        .set_len(model.size)
        .expect("size model file");
    service
}

fn write_warm_worker_script(
    script: &Path,
    pid_log: &Path,
    load_log: &Path,
    exit_after_first_finish: bool,
) {
    let pid_log_json = serde_json::to_string(pid_log.to_str().expect("utf8 path")).unwrap();
    let load_log_json = serde_json::to_string(load_log.to_str().expect("utf8 path")).unwrap();
    let exit_flag = if exit_after_first_finish {
        "True"
    } else {
        "False"
    };
    std::fs::write(
        script,
        format!(
            r#"import json, os, sys
pid_log = {pid_log_json}
load_log = {load_log_json}
exit_after_first = {exit_flag}
finishes = 0
for line in sys.stdin:
    req = json.loads(line)
    kind = req['kind']
    out = {{'id': req['id'], 'ok': True}}
    if kind == 'load':
        with open(pid_log, 'a') as f:
            f.write(f"{{os.getpid()}}\n")
        with open(load_log, 'a') as f:
            f.write(json.dumps({{'pid': os.getpid(), 'accel': req['acceleration']}}) + '\n')
        out['supportsStreaming'] = True
    elif kind == 'begin':
        pass
    elif kind == 'feed':
        out['preview'] = {{'committed': 'warm', 'tentative': ' ok'}}
    elif kind == 'finish':
        finishes += 1
        out['text'] = f"turn-{{finishes}}-pid-{{os.getpid()}}"
        print(json.dumps(out), flush=True)
        if exit_after_first and finishes == 1:
            sys.exit(0)
        continue
    elif kind == 'transcribe':
        out['text'] = f"oneshot-pid-{{os.getpid()}}"
    print(json.dumps(out), flush=True)
"#
        ),
    )
    .expect("write python worker script");
}

#[cfg(unix)]
fn process_is_gone(pid: i32) -> bool {
    // SAFETY: signal 0 probes process existence without delivering a signal.
    let missing = unsafe { libc::kill(pid, 0) != 0 };
    missing
        || std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            stat.rsplit(')')
                .next()
                .is_some_and(|rest| rest.trim_start().starts_with('Z'))
        })
}

#[test]
fn respawn_backoff_scales_exponentially_caps_and_resets() {
    let config = WarmPoolConfig {
        initial_respawn_backoff: Duration::from_millis(100),
        max_respawn_backoff: Duration::from_millis(500),
        max_consecutive_crashes: 6,
        ..WarmPoolConfig::default()
    };
    let mut backoff = RespawnBackoff::default();
    let t0 = Instant::now();

    assert_eq!(
        backoff.record_crash(&config, t0),
        Duration::from_millis(100)
    );
    assert_eq!(backoff.consecutive_crashes(), 1);
    assert_eq!(
        backoff.record_crash(&config, t0),
        Duration::from_millis(200)
    );
    assert_eq!(
        backoff.record_crash(&config, t0),
        Duration::from_millis(400)
    );
    assert_eq!(
        backoff.record_crash(&config, t0),
        Duration::from_millis(500)
    );
    assert_eq!(
        backoff.record_crash(&config, t0),
        Duration::from_millis(500)
    );
    assert_eq!(backoff.last_delay(), Duration::from_millis(500));

    backoff.record_success();
    assert_eq!(backoff.consecutive_crashes(), 0);
    assert_eq!(backoff.remaining_delay(t0), Duration::ZERO);
    assert_eq!(
        backoff.record_crash(&config, t0),
        Duration::from_millis(100)
    );
}

#[test]
fn worker_key_matching_respects_model_and_acceleration_preference() {
    let auto_key = WorkerKey {
        model_path: PathBuf::from("/models/a.gguf"),
        requested_acceleration: "auto".into(),
        effective_acceleration: "metal".into(),
    };
    assert!(auto_key.matches(Path::new("/models/a.gguf"), "auto"));
    assert!(!auto_key.matches(Path::new("/models/a.gguf"), "cpu"));
    assert!(!auto_key.matches(Path::new("/models/b.gguf"), "auto"));

    let fallback_cpu_key = WorkerKey {
        model_path: PathBuf::from("/models/a.gguf"),
        requested_acceleration: "auto".into(),
        effective_acceleration: "cpu".into(),
    };
    assert!(fallback_cpu_key.matches(Path::new("/models/a.gguf"), "auto"));
    assert!(fallback_cpu_key.matches(Path::new("/models/a.gguf"), "cpu"));

    let explicit_cpu_key = WorkerKey {
        model_path: PathBuf::from("/models/a.gguf"),
        requested_acceleration: "cpu".into(),
        effective_acceleration: "cpu".into(),
    };
    assert!(explicit_cpu_key.matches(Path::new("/models/a.gguf"), "cpu"));
    assert!(!explicit_cpu_key.matches(Path::new("/models/a.gguf"), "auto"));
}

#[tokio::test]
async fn warm_pool_reuses_resident_worker_across_streaming_and_oneshot_turns() {
    let tmp = tempfile::tempdir().unwrap();
    let service = setup_service_with_installed_model(tmp.path());
    let pid_log = tmp.path().join("pids.log");
    let load_log = tmp.path().join("loads.log");
    let script = tmp.path().join("warm_worker.py");
    write_warm_worker_script(&script, &pid_log, &load_log, false);

    let backend = HelperSpeechBackend::new(&service, "python3".into(), vec![script.into()]);
    let config = SpeechSessionConfig {
        sample_rate_hz: 16_000,
        locale: Some("en-US".into()),
    };

    // Turn 1: cold spawn + load, then worker returns to the warm pool on clean finish.
    let p1 = backend
        .transcribe_chunk("turn-1", &config, &[1, 0], &ActiveAccelerator::Cpu)
        .await
        .expect("turn 1 chunk");
    assert_eq!(p1.as_deref(), Some("warm ok"));
    let text1 = backend
        .finish_session("turn-1", &config, 2, &ActiveAccelerator::Cpu)
        .await
        .expect("turn 1 finish");
    assert!(backend.warm_pool_stats().has_idle_worker);

    // Turn 2: streaming dictation reuses the exact same resident PID without reloading the model.
    backend
        .transcribe_chunk("turn-2", &config, &[1, 0], &ActiveAccelerator::Cpu)
        .await
        .expect("turn 2 chunk");
    let text2 = backend
        .finish_session("turn-2", &config, 2, &ActiveAccelerator::Cpu)
        .await
        .expect("turn 2 finish");

    // Turn 3: one-shot transcription also reuses the same resident PID without reloading.
    let text3 = backend
        .transcribe_oneshot(&config, &[1, 0, 2, 0])
        .await
        .expect("turn 3 oneshot");

    let pids: Vec<u32> = std::fs::read_to_string(&pid_log)
        .unwrap()
        .lines()
        .map(|l| l.trim().parse::<u32>().unwrap())
        .collect();
    let loads: Vec<String> = std::fs::read_to_string(&load_log)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();

    assert_eq!(
        pids.len(),
        1,
        "expected 1 worker spawn across 3 turns, got {pids:?}"
    );
    assert_eq!(
        loads.len(),
        1,
        "expected 1 model load across 3 turns, got {loads:?}"
    );
    let pid = pids[0];
    assert_eq!(text1, format!("turn-1-pid-{pid}"));
    assert_eq!(text2, format!("turn-2-pid-{pid}"));
    assert_eq!(text3, format!("oneshot-pid-{pid}"));

    let stats = backend.warm_pool_stats();
    assert_eq!(stats.misses, 1);
    assert_eq!(stats.hits, 2);
    assert!(stats.has_idle_worker);

    backend.warm_pool().shutdown().await;
    assert!(!backend.warm_pool_stats().has_idle_worker);
}

#[tokio::test]
async fn warm_pool_default_ttl_is_10_minutes_and_reaper_evicts_expired_worker_cleanly() {
    assert_eq!(WarmPoolConfig::default().idle_ttl, Duration::from_secs(600));

    let tmp = tempfile::tempdir().unwrap();
    let service = setup_service_with_installed_model(tmp.path());
    let pid_log = tmp.path().join("pids.log");
    let load_log = tmp.path().join("loads.log");
    let script = tmp.path().join("ttl_worker.py");
    write_warm_worker_script(&script, &pid_log, &load_log, false);

    let backend = HelperSpeechBackend::new(&service, "python3".into(), vec![script.into()])
        .with_warm_pool_config(WarmPoolConfig {
            idle_ttl: Duration::from_millis(150),
            ..WarmPoolConfig::default()
        });

    let config = SpeechSessionConfig {
        sample_rate_hz: 16_000,
        locale: Some("en".into()),
    };
    backend
        .transcribe_oneshot(&config, &[1, 0])
        .await
        .expect("initial turn succeeds");
    assert!(backend.warm_pool_stats().has_idle_worker);

    let pid: i32 = std::fs::read_to_string(&pid_log)
        .unwrap()
        .lines()
        .last()
        .unwrap()
        .trim()
        .parse()
        .unwrap();

    // Wait for the background TTL reaper to evict and gracefully shut down the idle worker.
    for _ in 0..200 {
        if !backend.warm_pool_stats().has_idle_worker {
            break;
        }
        // discipline-allow: test-fixed-sleep waiting for background TTL reaper eviction after short idle_ttl
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let stats = backend.warm_pool_stats();
    assert!(!stats.has_idle_worker, "worker must be evicted after TTL");
    assert_eq!(stats.evictions, 1);

    #[cfg(unix)]
    {
        for _ in 0..200 {
            if process_is_gone(pid) {
                break;
            }
            // discipline-allow: test-fixed-sleep polling OS child exit after TTL reaper stdin EOF
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(process_is_gone(pid), "evicted worker {pid} left an orphan");
    }
    #[cfg(not(unix))]
    let _ = pid;
}

#[tokio::test]
async fn warm_pool_reloads_when_acceleration_preference_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let service = setup_service_with_installed_model(tmp.path());
    let pid_log = tmp.path().join("pids.log");
    let load_log = tmp.path().join("loads.log");
    let script = tmp.path().join("switch_worker.py");
    write_warm_worker_script(&script, &pid_log, &load_log, false);

    let backend = HelperSpeechBackend::new(&service, "python3".into(), vec![script.into()]);
    let config = SpeechSessionConfig {
        sample_rate_hz: 16_000,
        locale: Some("en".into()),
    };

    // Turn 1 with default Auto acceleration.
    backend.transcribe_oneshot(&config, &[1, 0]).await.unwrap();
    // Switch settings to explicit Cpu -> key mismatch must evict the old worker and spawn fresh.
    let mut settings = service.settings();
    settings.acceleration = crate::speech::SpeechAcceleration::Cpu;
    service.save_settings(settings).unwrap();
    backend.transcribe_oneshot(&config, &[1, 0]).await.unwrap();

    let pids: Vec<u32> = std::fs::read_to_string(&pid_log)
        .unwrap()
        .lines()
        .map(|l| l.trim().parse::<u32>().unwrap())
        .collect();
    assert_eq!(
        pids.len(),
        2,
        "acceleration change must replace warm worker: {pids:?}"
    );
    assert_ne!(pids[0], pids[1]);
    backend.warm_pool().shutdown().await;
}

#[tokio::test]
async fn helper_backend_with_vad_trims_and_short_circuits_silence() {
    let tmp = tempfile::tempdir().unwrap();
    let service = setup_service_with_installed_model(tmp.path());
    let pid_log = tmp.path().join("pids.log");
    let load_log = tmp.path().join("loads.log");
    let script = tmp.path().join("vad_helper_worker.py");
    write_warm_worker_script(&script, &pid_log, &load_log, false);

    let backend = HelperSpeechBackend::new(&service, "python3".into(), vec![script.into()])
        .with_vad_config(crate::speech::VadConfig::for_sample_rate(16_000));
    let config = SpeechSessionConfig {
        sample_rate_hz: 16_000,
        locale: Some("en".into()),
    };

    // Pure silence short-circuits before even spawning a speech worker.
    let silent = vec![0u8; 16_000 * 2 / 5];
    let text = backend.transcribe_oneshot(&config, &silent).await.unwrap();
    assert!(text.is_empty());
    assert!(
        !pid_log.exists(),
        "pure silence must short-circuit without spawning a worker"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn warm_pool_graceful_shutdown_ends_unix_descendants_with_zero_orphans() {
    let tmp = tempfile::tempdir().unwrap();
    let service = setup_service_with_installed_model(tmp.path());
    let pids_file = tmp.path().join("pids_desc.txt");
    let script = tmp.path().join("desc_worker.py");
    let pids_json = serde_json::to_string(pids_file.to_str().unwrap()).unwrap();
    std::fs::write(
        &script,
        format!(
            r#"import json, os, subprocess, sys
pids_file = {pids_json}
for line in sys.stdin:
    req = json.loads(line)
    kind = req['kind']
    out = {{'id': req['id'], 'ok': True}}
    if kind == 'load':
        child = subprocess.Popen(['sleep', '300'], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        with open(pids_file + '.tmp', 'w') as f:
            f.write(f"{{os.getpid()}} {{child.pid}}")
        os.rename(pids_file + '.tmp', pids_file)
        out['supportsStreaming'] = False
    elif kind == 'transcribe':
        out['text'] = 'ok'
    print(json.dumps(out), flush=True)
"#
        ),
    )
    .unwrap();

    let backend = HelperSpeechBackend::new(&service, "python3".into(), vec![script.into()]);
    let config = SpeechSessionConfig {
        sample_rate_hz: 16_000,
        locale: Some("en".into()),
    };
    assert_eq!(
        backend.transcribe_oneshot(&config, &[1, 0]).await.unwrap(),
        "ok"
    );
    let text = std::fs::read_to_string(&pids_file).unwrap();
    let mut parts = text.split_whitespace().map(|s| s.parse::<i32>().unwrap());
    let leader = parts.next().unwrap();
    let descendant = parts.next().unwrap();

    backend.warm_pool().evict_idle().await;
    for _ in 0..200 {
        if process_is_gone(leader) && process_is_gone(descendant) {
            break;
        }
        // discipline-allow: test-fixed-sleep polling OS child + descendant exit after graceful eviction
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(process_is_gone(leader), "leader {leader} survived eviction");
    assert!(
        process_is_gone(descendant),
        "descendant {descendant} survived clean leader EOF exit"
    );
}

#[tokio::test]
async fn warm_pool_repeated_post_load_crashes_escalate_backoff_until_healthy_turn() {
    let tmp = tempfile::tempdir().unwrap();
    let service = setup_service_with_installed_model(tmp.path());
    let script = tmp.path().join("crash_on_transcribe.py");
    std::fs::write(
        &script,
        r#"import json, sys
for line in sys.stdin:
    req = json.loads(line)
    if req['kind'] == 'load':
        print(json.dumps({'id': req['id'], 'ok': True, 'supportsStreaming': False}), flush=True)
    elif req['kind'] == 'transcribe':
        sys.exit(1)
"#,
    )
    .unwrap();

    let backend = HelperSpeechBackend::new(&service, "python3".into(), vec![script.into()])
        .with_warm_pool_config(WarmPoolConfig {
            initial_respawn_backoff: Duration::from_millis(10),
            max_respawn_backoff: Duration::from_millis(100),
            ..WarmPoolConfig::default()
        });
    let config = SpeechSessionConfig {
        sample_rate_hz: 16_000,
        locale: Some("en".into()),
    };

    assert!(backend.transcribe_oneshot(&config, &[1, 0]).await.is_err());
    assert_eq!(backend.warm_pool_stats().consecutive_crashes, 1);

    // Second post-load crash must NOT reset backoff on successful load; count must escalate to 2.
    assert!(backend.transcribe_oneshot(&config, &[1, 0]).await.is_err());
    assert_eq!(backend.warm_pool_stats().consecutive_crashes, 2);
}

#[cfg(unix)]
#[tokio::test]
async fn warm_pool_crashed_idle_leader_still_kills_unix_descendants() {
    let tmp = tempfile::tempdir().unwrap();
    let service = setup_service_with_installed_model(tmp.path());
    let pids_file = tmp.path().join("crash_desc_pids.txt");
    let script = tmp.path().join("crash_desc_worker.py");
    let pids_json = serde_json::to_string(pids_file.to_str().unwrap()).unwrap();
    std::fs::write(
        &script,
        format!(
            r#"import json, os, subprocess, sys
pids_file = {pids_json}
for line in sys.stdin:
    req = json.loads(line)
    kind = req['kind']
    out = {{'id': req['id'], 'ok': True}}
    if kind == 'load':
        child = subprocess.Popen(['sleep', '300'], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        with open(pids_file + '.tmp', 'w') as f:
            f.write(f"{{os.getpid()}} {{child.pid}}")
        os.rename(pids_file + '.tmp', pids_file)
        out['supportsStreaming'] = False
    elif kind == 'transcribe':
        out['text'] = 'ok'
    print(json.dumps(out), flush=True)
"#
        ),
    )
    .unwrap();

    let backend = HelperSpeechBackend::new(&service, "python3".into(), vec![script.into()])
        .with_warm_pool_config(WarmPoolConfig {
            initial_respawn_backoff: Duration::from_millis(10),
            max_respawn_backoff: Duration::from_millis(50),
            ..WarmPoolConfig::default()
        });
    let config = SpeechSessionConfig {
        sample_rate_hz: 16_000,
        locale: Some("en".into()),
    };
    assert_eq!(
        backend.transcribe_oneshot(&config, &[1, 0]).await.unwrap(),
        "ok"
    );
    let text = std::fs::read_to_string(&pids_file).unwrap();
    let mut parts = text.split_whitespace().map(|s| s.parse::<i32>().unwrap());
    let leader = parts.next().unwrap();
    let descendant = parts.next().unwrap();

    // Simulate an abnormal crash of ONLY the idle leader process while its grandchild stays alive.
    // SAFETY: sending SIGKILL to our test worker leader while it is pinned unreaped.
    unsafe {
        libc::kill(leader, libc::SIGKILL);
    }
    for _ in 0..200 {
        if peek_exited_without_reap(leader as u32) == UnixPeekState::ExitedUnreaped {
            break;
        }
        // discipline-allow: test-fixed-sleep waiting for kernel zombie transition after SIGKILL
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Next checkout inspects the zombie leader via waitid(WNOWAIT), kills the process group while
    // the leader is still pinned, reaps the leader, and respawns a fresh worker.
    assert_eq!(
        backend.transcribe_oneshot(&config, &[1, 0]).await.unwrap(),
        "ok"
    );
    for _ in 0..200 {
        if process_is_gone(descendant) {
            break;
        }
        // discipline-allow: test-fixed-sleep polling descendant exit after crashed-leader group kill
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        process_is_gone(descendant),
        "descendant {descendant} survived crashed idle leader cleanup"
    );
    backend.warm_pool().shutdown().await;
}

#[tokio::test]
async fn model_removal_gate_blocks_new_sessions_and_prevents_stale_checkins() {
    let tmp = tempfile::tempdir().unwrap();
    let service = setup_service_with_installed_model(tmp.path());
    let guard = service
        .try_begin_model_removal()
        .expect("removal gate acquires when idle");

    assert!(
        service
            .try_register_session("blocked-http".into())
            .is_none(),
        "HTTP session registration must be refused while model removal is active"
    );
    assert!(matches!(
        service.try_register_ws_session("blocked-ws".into()),
        Err(crate::speech::SessionRegisterError::Busy)
    ));
    assert!(
        service.try_begin_model_removal().is_err(),
        "concurrent removal must fail with speech_busy"
    );

    drop(guard);
    assert!(
        service
            .try_register_session("allowed-after".into())
            .is_some(),
        "session registration resumes after removal gate drops"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn unix_peek_error_kills_process_group_before_reaping_descendants() {
    let tmp = tempfile::tempdir().unwrap();
    let pids_file = tmp.path().join("err_desc_pids.txt");
    let script = tmp.path().join("err_desc_worker.py");
    let pids_json = serde_json::to_string(pids_file.to_str().unwrap()).unwrap();
    std::fs::write(
        &script,
        format!(
            r#"import json, os, subprocess, sys
pids_file = {pids_json}
for line in sys.stdin:
    req = json.loads(line)
    if req['kind'] == 'load':
        child = subprocess.Popen(['sleep', '300'], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        with open(pids_file + '.tmp', 'w') as f:
            f.write(f"{{os.getpid()}} {{child.pid}}")
        os.rename(pids_file + '.tmp', pids_file)
        print(json.dumps({{'id': req['id'], 'ok': True, 'supportsStreaming': False}}), flush=True)
"#
        ),
    )
    .unwrap();

    let procs = Arc::new(WorkerProcessRegistry::default());
    let mut worker = WarmWorker::spawn_and_load(
        &procs,
        Path::new("python3"),
        &[script.into()],
        Path::new("/m.gguf"),
        "cpu",
        "cpu",
        Duration::from_secs(15),
    )
    .await
    .expect("spawn worker with descendant");

    let text = std::fs::read_to_string(&pids_file).unwrap();
    let mut parts = text.split_whitespace().map(|s| s.parse::<i32>().unwrap());
    let leader = parts.next().unwrap();
    let descendant = parts.next().unwrap();

    // Inject a waitid error state directly: `apply_unix_peek` must fail closed by killing the
    // process group while the leader is pinned unreaped, ending the descendant too.
    assert!(!worker.apply_unix_peek(UnixPeekState::Error));
    drop(worker);
    for _ in 0..200 {
        if process_is_gone(leader) && process_is_gone(descendant) {
            break;
        }
        // discipline-allow: test-fixed-sleep polling leader + descendant exit after waitid-error group kill
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        process_is_gone(leader),
        "leader {leader} survived peek error"
    );
    assert!(
        process_is_gone(descendant),
        "descendant {descendant} survived peek error"
    );
}

#[tokio::test]
async fn model_removal_gate_rejects_downloads_and_retires_stale_warm_checkins() {
    let tmp = tempfile::tempdir().unwrap();
    let service = setup_service_with_installed_model(tmp.path());
    let pid_log = tmp.path().join("pids_gate.log");
    let load_log = tmp.path().join("loads_gate.log");
    let script = tmp.path().join("gate_worker.py");
    write_warm_worker_script(&script, &pid_log, &load_log, false);

    let backend = Arc::new(HelperSpeechBackend::new(
        &service,
        "python3".into(),
        vec![script.into()],
    ));
    service.attach_backend(backend.clone());
    let config = SpeechSessionConfig {
        sample_rate_hz: 16_000,
        locale: Some("en".into()),
    };
    // Start a standalone backend streaming turn (no ActiveSessionGuard registered on SpeechService):
    // model removal MUST still be rejected with `speech_busy` while the standalone op is in flight.
    backend
        .transcribe_chunk("standalone-1", &config, &[1, 0], &ActiveAccelerator::Cpu)
        .await
        .expect("standalone turn starts");
    assert_eq!(
        service.try_begin_model_removal().err(),
        Some("speech_busy"),
        "model removal must block while a standalone backend op holds a live worker"
    );
    backend
        .finish_session("standalone-1", &config, 2, &ActiveAccelerator::Cpu)
        .await
        .expect("standalone turn finishes and checks worker into pool");
    assert!(backend.warm_pool_stats().has_idle_worker);

    let guard = service
        .try_begin_model_removal()
        .expect("acquire removal gate after standalone op completes");
    assert_eq!(
        service.start_download(
            &service.settings().model_id,
            Arc::new(crate::speech::management::HttpsSource)
        ),
        Err("speech_busy"),
        "downloads must be rejected while removal gate is held"
    );
    // Eviction under the removal gate drains the idle worker cleanly.
    backend.shutdown_idle_workers().await;
    assert!(!backend.warm_pool_stats().has_idle_worker);
    // Direct worker start while removal gate is active must also fail closed.
    assert!(backend.transcribe_oneshot(&config, &[1, 0]).await.is_err());
    drop(guard);
}

#[cfg(unix)]
#[tokio::test]
async fn warm_pool_shutdown_and_drop_leave_zero_orphan_processes() {
    let tmp = tempfile::tempdir().unwrap();
    let service = setup_service_with_installed_model(tmp.path());
    let pid_log = tmp.path().join("pids.log");
    let load_log = tmp.path().join("loads.log");
    let script = tmp.path().join("orphan_worker.py");
    write_warm_worker_script(&script, &pid_log, &load_log, false);

    // Case 1: graceful host shutdown (`SpeechService::shutdown`) ends the idle warm worker.
    let backend1 = Arc::new(HelperSpeechBackend::new(
        &service,
        "python3".into(),
        vec![script.clone().into()],
    ));
    service.attach_backend(backend1.clone());
    let config = SpeechSessionConfig {
        sample_rate_hz: 16_000,
        locale: Some("en".into()),
    };
    backend1
        .transcribe_oneshot(&config, &[1, 0])
        .await
        .expect("turn 1");
    let pid1: i32 = std::fs::read_to_string(&pid_log)
        .unwrap()
        .lines()
        .last()
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(backend1.warm_pool_stats().has_idle_worker);

    service.shutdown().await;
    assert!(!backend1.warm_pool_stats().has_idle_worker);
    assert!(
        !goat2_engine_api::owned_groups::pgids().contains(&pid1),
        "idle warm worker pgid released on host shutdown"
    );
    for _ in 0..200 {
        if process_is_gone(pid1) {
            break;
        }
        // discipline-allow: test-fixed-sleep polling OS child exit after graceful stdin EOF shutdown
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        process_is_gone(pid1),
        "worker {pid1} outlived host shutdown"
    );

    // Case 2: synchronous `Drop` of backend kills idle warm worker immediately with zero orphans.
    let tmp2 = tempfile::tempdir().unwrap();
    let service2 = setup_service_with_installed_model(tmp2.path());
    let pid_log2 = tmp2.path().join("pids2.log");
    let load_log2 = tmp2.path().join("loads2.log");
    let script2 = tmp2.path().join("drop_worker.py");
    write_warm_worker_script(&script2, &pid_log2, &load_log2, false);

    let backend2 = HelperSpeechBackend::new(&service2, "python3".into(), vec![script2.into()]);
    backend2
        .transcribe_oneshot(&config, &[1, 0])
        .await
        .expect("turn 2");
    let pid2: i32 = std::fs::read_to_string(&pid_log2)
        .unwrap()
        .lines()
        .last()
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(backend2.warm_pool_stats().has_idle_worker);

    drop(backend2);
    assert!(
        !goat2_engine_api::owned_groups::pgids().contains(&pid2),
        "idle warm worker pgid released on synchronous drop"
    );
    for _ in 0..200 {
        if process_is_gone(pid2) {
            break;
        }
        // discipline-allow: test-fixed-sleep polling OS child exit after synchronous Drop killpg
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(process_is_gone(pid2), "worker {pid2} outlived Drop");
}

#[tokio::test]
async fn warm_pool_detects_crashed_idle_worker_and_respawns_with_backoff() {
    let tmp = tempfile::tempdir().unwrap();
    let service = setup_service_with_installed_model(tmp.path());
    let pid_log = tmp.path().join("pids.log");
    let load_log = tmp.path().join("loads.log");
    let script = tmp.path().join("crash_worker.py");
    // Worker exits right after replying to the first `finish`, simulating an unexpected crash
    // while idling (or immediately before the next turn).
    write_warm_worker_script(&script, &pid_log, &load_log, true);

    let backend = HelperSpeechBackend::new(&service, "python3".into(), vec![script.into()])
        .with_warm_pool_config(WarmPoolConfig {
            initial_respawn_backoff: Duration::from_millis(20),
            max_respawn_backoff: Duration::from_millis(100),
            ..WarmPoolConfig::default()
        });
    let config = SpeechSessionConfig {
        sample_rate_hz: 16_000,
        locale: Some("en".into()),
    };

    backend
        .transcribe_chunk("c1", &config, &[1, 0], &ActiveAccelerator::Cpu)
        .await
        .expect("turn 1 chunk");
    let text1 = backend
        .finish_session("c1", &config, 2, &ActiveAccelerator::Cpu)
        .await
        .expect("turn 1 finish");

    // Next turn must transparently recover by spawning a fresh worker (different PID) and
    // succeeding rather than failing with broken pipe.
    backend
        .transcribe_chunk("c2", &config, &[1, 0], &ActiveAccelerator::Cpu)
        .await
        .expect("turn 2 chunk after idle crash respawn");
    let text2 = backend
        .finish_session("c2", &config, 2, &ActiveAccelerator::Cpu)
        .await
        .expect("turn 2 finish");

    let pids: Vec<u32> = std::fs::read_to_string(&pid_log)
        .unwrap()
        .lines()
        .map(|l| l.trim().parse::<u32>().unwrap())
        .collect();
    assert_eq!(
        pids.len(),
        2,
        "expected crash respawn to spawn a fresh worker: {pids:?}"
    );
    assert_ne!(pids[0], pids[1]);
    assert!(text1.contains(&pids[0].to_string()));
    assert!(text2.contains(&pids[1].to_string()));
    assert_eq!(
        backend.warm_pool_stats().consecutive_crashes,
        0,
        "healthy respawn resets consecutive crash backoff"
    );

    backend.warm_pool().shutdown().await;
}

#[tokio::test]
async fn warm_pool_zero_ttl_disables_reuse_and_spawns_fresh_per_turn() {
    let tmp = tempfile::tempdir().unwrap();
    let service = setup_service_with_installed_model(tmp.path());
    let pid_log = tmp.path().join("pids.log");
    let load_log = tmp.path().join("loads.log");
    let script = tmp.path().join("cold_worker.py");
    write_warm_worker_script(&script, &pid_log, &load_log, false);

    let backend = HelperSpeechBackend::new(&service, "python3".into(), vec![script.into()])
        .with_warm_pool_config(WarmPoolConfig {
            idle_ttl: Duration::ZERO,
            ..WarmPoolConfig::default()
        });
    let config = SpeechSessionConfig {
        sample_rate_hz: 16_000,
        locale: Some("en".into()),
    };

    backend.transcribe_oneshot(&config, &[1, 0]).await.unwrap();
    assert!(!backend.warm_pool_stats().has_idle_worker);
    backend.transcribe_oneshot(&config, &[1, 0]).await.unwrap();

    let pids: Vec<u32> = std::fs::read_to_string(&pid_log)
        .unwrap()
        .lines()
        .map(|l| l.trim().parse::<u32>().unwrap())
        .collect();
    assert_eq!(pids.len(), 2);
    assert_ne!(pids[0], pids[1]);
}
