use goat2_contracts::{ClientFrame, ModelSelection, ThreadId, ThreadKind};
use goat2_host::{
    core::{Host, HostOptions},
    engine::fake::FakeEngine,
    stall::StallRecorder,
    store::LaneAStore,
};
use std::{path::Path, sync::Arc, time::Duration};

fn test_model() -> ModelSelection {
    ModelSelection {
        instance_id: "codex".into(),
        model: "test-model".into(),
        options: None,
    }
}

pub async fn open_host(
    window: Duration,
    data_dir: &Path,
    generation: u64,
    fake: FakeEngine,
    default_cwd: &Path,
) -> Host {
    let (store, report) = LaneAStore::open(data_dir).unwrap();
    let mut opts = HostOptions::new(
        data_dir.to_path_buf(),
        generation,
        "ui-token".into(),
        default_cwd.display().to_string(),
    );
    opts.child_coalesce = window;
    opts.collect_window = window;
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake),
        StallRecorder::open(data_dir).unwrap(),
    )
    .unwrap();
    let settled = report
        .settled
        .iter()
        .map(|s| s.thread_id.clone().into())
        .collect::<Vec<_>>();
    host.start(&settled).await.unwrap();
    host
}

pub fn start_thread_frame(
    req_id: &str,
    client_request_id: &str,
    title: &str,
    cwd: &Path,
    text: Option<&str>,
    parent: Option<ThreadId>,
) -> ClientFrame {
    ClientFrame::StartThread {
        additional_workspace_roots: None,
        interaction_mode: None,
        req_id: req_id.into(),
        client_request_id: client_request_id.into(),
        kind: if parent.is_some() {
            ThreadKind::Worker
        } else {
            ThreadKind::User
        },
        title: Some(title.into()),
        bot_id: None,
        parent,
        side_chat_of: None,
        model_selection: Some(test_model()),
        runtime_mode: None,
        cwd: Some(cwd.display().to_string()),
        text: text.map(str::to_owned),
        mode: None,
        workspace_strategy: None,
        project_id: None,
        attachments: None,
        context_records: None,
        machine: None,
    }
}
