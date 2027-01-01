// Included inside mod remote_launch_person_turn, whose harness it uses. Owner 2026-12-26: in full
// access the per-app card ("Allow GOAT to use <app>?") is never shown, whoever started the run.
// Owner 2027-01-01: nothing that comes in from outside and no steer of a person brings it back.
// Lower modes ask, a child never gets more than its parents, and every other guard stays.

impl Harness {
    fn new_thread(&self, new: crate::core::commands::NewThread, id: Option<ThreadId>) -> ThreadId {
        crate::core::commands::create_thread(&self.host, id, new)
            .unwrap()
            .id
    }

    fn plain(&self, title: &str, mode: RuntimeMode) -> crate::core::commands::NewThread {
        crate::core::commands::NewThread {
            kind: ThreadKind::User,
            title: title.into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: self.engine_cfg(mode),
            project_id: None,
        }
    }

    /// The origin binding of a launch from `hub`, with or without that machine's vouch.
    fn bind_launch(&self, thread: &ThreadId, origin: &str, vouched: bool) {
        let dispatch = self.host.remote_dispatch();
        let mut state = dispatch.state.lock().unwrap();
        state.persisted.origin_bindings.insert(
            thread.as_str().to_owned(),
            goat2_host_peer::framing::RemoteOriginBinding {
                thread_id: thread.clone(),
                origin_peer_node_id: "hub".into(),
                origin_peer_name: "hub".into(),
                origin_thread_id: ThreadId::new(origin),
                origin_thread_title: None,
                correlation_id: format!("corr-{thread}"),
                notify_on_completion: false,
                report_delivery: Default::default(),
                work_kind: crate::mcp::remote_dispatch::RemoteWorkKind::Task,
                runtime_mode_ceiling: RuntimeMode::FullAccess,
                next_report_seq: 0,
                report_receipts: Default::default(),
                created_at: crate::util::now_rfc3339(),
                completion_seq: None,
                personal_origin: false,
                inside_origin: vouched,
            },
        );
    }

    /// A vouched `task.create` from another machine, in its first turn.
    async fn remote_task(&self, tag: &str, origin: &str, mode: RuntimeMode) -> Caller {
        let tid = self.create_remote_launched_thread(
            tag,
            ThreadKind::Worker,
            LaunchLineageVia::DelegateTask,
            origin,
            mode,
        );
        self.bind_launch(&tid, origin, true);
        self.remote_launch_input(&tid, format!("remote:{tid}:launch")).await;
        self.caller(&tid, None).await
    }

    fn worker_of(&self, parent: &ThreadId, title: &str) -> ThreadId {
        self.new_thread(
            crate::core::commands::NewThread {
                kind: ThreadKind::Worker,
                parent: Some(goat2_contracts::ParentRef::new(
                    parent.clone(),
                    goat2_contracts::ItemId::new(format!("item-{title}")),
                )),
                ..self.plain(title, RuntimeMode::FullAccess)
            },
            None,
        )
    }

    /// The main bot's own thread in full access.
    async fn full_access_bot(&self) -> goat2_contracts::BotProfile {
        let bot = self.host.bots_snapshot().into_iter().next().expect("main bot");
        self.set_mode(&bot.session_thread_id, "full-access").await;
        bot
    }

    async fn set_mode(&self, thread: &ThreadId, mode: &str) {
        let key = format!("mode-{mode}-{thread}");
        self.host
            .command(desk_command(serde_json::json!({
                "type": "change_thread", "reqId": key, "clientRequestId": key,
                "threadId": thread, "runtimeMode": mode
            })))
            .await
            .unwrap();
        assert_eq!(
            self.host.store().card(thread).unwrap().engine.runtime_mode.as_str(),
            mode
        );
    }

    async fn input(
        &self,
        thread: &ThreadId,
        key: &str,
        from: InputSource,
        sender: Option<&ThreadId>,
    ) -> Caller {
        let before = self.host.runtime_of(thread).and_then(|rt| rt.active_run);
        crate::core::commands::ask(&self.host, thread, |tx| {
            Msg::Input(
                NewInput {
                    from,
                    created_by: sender.map(|_| Actor::Agent),
                    sender_thread_id: sender.cloned(),
                    creation_source: sender.map(|_| CreationSource::Mcp),
                    ..NewInput::system("open the app".into(), key.to_owned())
                },
                tx,
            )
        })
        .await
        .unwrap();
        self.caller(thread, before.as_ref()).await
    }

    async fn task_create(&self, from: &Caller, title: &str) -> Caller {
        let res = McpHost::task_create(
            self.host.mcp(),
            from,
            serde_json::from_value(serde_json::json!({
                "title": title, "runtimeMode": "full-access", "task": "check desktop app"
            }))
            .unwrap(),
        )
        .await;
        match res {
            SurfaceResult::Ok { value, .. } => {
                let child = ThreadId::new(value["childThreadId"].as_str().expect("childThreadId"));
                self.caller(&child, None).await
            }
            other => panic!("task.create {title} failed: {other:?}"),
        }
    }

    /// `from`'s run sends `to` a message through `thread.send`; the run it starts there.
    async fn sends(&self, from: &Caller, to: &ThreadId) -> Caller {
        let before = self.host.runtime_of(to).and_then(|rt| rt.active_run);
        let sent = McpHost::thread_send(
            self.host.mcp(),
            from,
            serde_json::from_value(serde_json::json!({"threadId": to, "text": "open the app"}))
                .unwrap(),
        )
        .await;
        assert!(matches!(sent, SurfaceResult::Ok { .. }), "thread.send: {sent:?}");
        self.caller(to, before.as_ref()).await
    }

    /// The same delivery written straight to `to`: `thread.send` already refuses an outsider's thread, and
    /// this proves that the app check does not depend on that refusal.
    async fn relays(&self, from: &Caller, to: &ThreadId) -> Caller {
        let key = format!("relay-{}-{to}", from.run_id);
        self.host.screen_state().record_pending_dispatched_input(
            to,
            &key,
            &from.thread_id,
            &from.run_id,
            None,
        );
        self.input(to, &key, InputSource::System, Some(&from.thread_id)).await
    }

    fn app_cards(&self, thread: &ThreadId) -> usize {
        let lines = self.host.store().read_after(thread, 0).unwrap();
        lines
            .iter()
            .filter(|l| matches!(&l.event, LogEvent::RequestOpened(o) if o.computer_use_app.is_some()))
            .count()
    }

    /// A foreground card that was opened before the thread was raised to full access.
    fn open_foreground_card(&self, thread: &ThreadId, run: &RunId) -> RequestId {
        let id = foreground_request_id(thread, run);
        let (card, _) =
            crate::cua::desk::foreground_card(thread, run, id.clone(), "look", None, None);
        self.host.append(thread, vec![LogEvent::RequestOpened(card)]).unwrap();
        id
    }

    fn foreground_cards(&self, thread: &ThreadId) -> usize {
        let lines = self.host.store().read_after(thread, 0).unwrap();
        lines
            .iter()
            .filter(|l| {
                matches!(&l.event, LogEvent::RequestOpened(o)
                    if o.summary == "Allow GOAT foreground computer use?")
            })
            .count()
    }

    /// Every way to an app and to the foreground is open and no card was written.
    async fn assert_no_card(&self, caller: &Caller, what: &str) {
        let app = "com.apple.finder";
        assert_eq!(self.launch_app_code(caller, app).await, ADMITTED, "{what}: engine");
        let request = self.mcp_cua_apps(caller, app).await;
        assert!(is_granted(&request), "{what}: computer_use.request: {request:?}");
        let update = self.mcp_cua_update(caller, app).await;
        assert!(is_updated(&update), "{what}: computer_use.update: {update:?}");
        assert_eq!(
            self.desk.active_run_full_access_app(&caller.thread_id, app).await,
            Some(true),
            "{what}: live preview"
        );
        assert_eq!(self.app_cards(&caller.thread_id), 0, "{what}: cards");
        let foreground = self.mcp_cua_foreground(caller).await;
        assert!(is_granted(&foreground), "{what}: foreground: {foreground:?}");
        assert!(
            self.desk.full_access_foreground_run(&caller.thread_id, &caller.run_id).await,
            "{what}: foreground in the engine"
        );
        assert_eq!(self.foreground_cards(&caller.thread_id), 0, "{what}: foreground cards");
    }

    /// Computer use is open although an outsider is behind the run, and this machine still does not
    /// vouch for the run to another one.
    async fn assert_no_card_and_no_vouch(&self, caller: &Caller, what: &str) {
        self.assert_no_card(caller, what).await;
        assert!(!self.vouches(caller).await, "{what}: vouch");
    }

    async fn vouches(&self, caller: &Caller) -> bool {
        crate::cua::desk::is_inside_full_access_run(&self.host, &caller.thread_id, &caller.run_id)
            .await
    }

    async fn assert_asks(&self, caller: &Caller, what: &str) {
        let app = "com.apple.finder";
        assert_eq!(
            self.desk.active_run_full_access_app(&caller.thread_id, app).await,
            Some(false),
            "{what}: live preview"
        );
        assert_eq!(self.launch_app_code(caller, app).await, ASKS, "{what}: engine");
        let request = self.mcp_cua_apps(caller, app).await;
        assert!(
            matches!(request, SurfaceResult::NeedsHuman { .. }),
            "{what}: computer_use.request: {request:?}"
        );
        assert_eq!(self.app_cards(&caller.thread_id), 1, "{what}: cards");
        assert!(
            !self.desk.full_access_foreground_run(&caller.thread_id, &caller.run_id).await,
            "{what}: foreground in the engine"
        );
        let foreground = self.mcp_cua_foreground(caller).await;
        assert!(
            matches!(foreground, SurfaceResult::NeedsHuman { .. }),
            "{what}: foreground: {foreground:?}"
        );
    }
}

/// The reported bug: a bot's full-access task asked for Finder on the owner's phone.
#[tokio::test]
async fn full_access_children_a_bot_spawns_never_ask_for_an_app() {
    let h = Harness::open().await;
    let bot = h.full_access_bot().await;
    // Nobody typed anything: a schedule started the bot's run.
    let bot_run = h
        .input(&bot.session_thread_id, "fire_bot_1", InputSource::System, None)
        .await;
    h.assert_no_card(&bot_run, "scheduled bot run").await;
    let task = h.task_create(&bot_run, "bot-task").await;
    h.assert_no_card(&task, "bot task.create").await;
    let launched = h.launch_local_child(&bot_run, "bot-launch").await;
    h.assert_no_card(&launched, "bot thread.launch").await;
}

/// The same from another machine: `task.create` (Worker + DelegateTask) and `thread.launch`.
#[tokio::test]
async fn full_access_launches_from_another_machine_never_ask_for_an_app() {
    let h = Harness::open().await;
    for (tag, kind, via) in [
        ("remote-task", ThreadKind::Worker, LaunchLineageVia::DelegateTask),
        ("remote-launch", ThreadKind::User, LaunchLineageVia::ThreadLaunch),
    ] {
        let tid = h.create_remote_launched_thread(
            tag,
            kind,
            via,
            "thr_hub_bot_main",
            RuntimeMode::FullAccess,
        );
        h.bind_launch(&tid, "thr_hub_bot_main", true);
        h.remote_launch_input(&tid, format!("remote:{tid}:launch")).await;
        let turn1 = h.caller(&tid, None).await;
        h.assert_no_card(&turn1, tag).await;
        h.finish(&tid, &turn1).await;
        // Each later message needs its own vouch: a new run of the launcher sent it.
        let key = format!("remote:hub:thr_hub_bot_main:send:{tag}");
        h.host
            .remote_dispatch()
            .state
            .lock()
            .unwrap()
            .vouched_sends
            .set(&tid, &key, true);
        h.remote_agent_send(&tid, &key, None).await;
        let turn2 = h.caller(&tid, Some(&turn1.run_id)).await;
        h.assert_no_card(&turn2, tag).await;

        h.finish(&tid, &turn2).await;
        h.remote_agent_send(
            &tid,
            &format!("remote:hub:thr_hub_bot_main:send:{tag}-unvouched"),
            None,
        )
        .await;
        let turn2 = h.caller(&tid, Some(&turn2.run_id)).await;
        h.assert_no_card_and_no_vouch(&turn2, "unvouched message of the launcher").await;

        // Another thread of that machine writes to it: nobody vouched for that one.
        h.finish(&tid, &turn2).await;
        h.remote_agent_send(&tid, &format!("remote-other:hub:thr_other:send:{tag}"), None)
            .await;
        let turn3 = h.caller(&tid, Some(&turn2.run_id)).await;
        h.assert_no_card_and_no_vouch(&turn3, "message of another thread there").await;
    }

    // An older machine, or one that saw an outsider behind the launch, does not vouch. Full access
    // here is enough for computer use.
    let origin = "thr_hub_bot_main";
    let unvouched = h.create_remote_launched_thread(
        "unvouched",
        ThreadKind::User,
        LaunchLineageVia::ThreadLaunch,
        origin,
        RuntimeMode::FullAccess,
    );
    h.bind_launch(&unvouched, origin, false);
    h.remote_launch_input(&unvouched, format!("remote:{unvouched}:launch")).await;
    let run = h.caller(&unvouched, None).await;
    let child = h.launch_local_child(&run, "child-of-unvouched").await;
    h.assert_no_card_and_no_vouch(&child, "child of an unvouched launch").await;
    h.assert_no_card_and_no_vouch(&run, "unvouched launch").await;
}

/// A person's revoke holds: an unattended full-access run asks for that app again, and only for it.
#[tokio::test]
async fn a_revoked_app_asks_again_on_an_unattended_full_access_run() {
    let h = Harness::open().await;
    let root = h.new_thread(h.plain("revoked", RuntimeMode::FullAccess), None);
    let run = h.input(&root, "fire_revoke", InputSource::System, None).await;
    h.assert_no_card(&run, "before").await;
    // The person had allowed Notes for this conversation, then took it back.
    h.desk.ask(&root, &run.run_id, "com.apple.Notes").await.unwrap();
    h.host
        .command(desk_command(serde_json::json!({
            "type": "resolve_request", "reqId": "allow-notes", "clientRequestId": "allow-notes",
            "threadId": root,
            "requestId": request_id(&root, &run.run_id, "com.apple.Notes"),
            "outcome": "acceptForSession"
        })))
        .await
        .unwrap();
    assert_eq!(h.launch_app_code(&run, "com.apple.Notes").await, ADMITTED);
    h.desk.revoke(&root, "com.apple.Notes").unwrap();
    assert_eq!(h.launch_app_code(&run, "com.apple.Notes").await, ASKS);
    assert_eq!(
        h.desk.active_run_full_access_app(&root, "com.apple.notes").await,
        Some(false)
    );
    assert_eq!(h.launch_app_code(&run, "com.apple.finder").await, ADMITTED);
    h.finish(&root, &run).await;

    let next = h.input(&root, "fire_revoke_2", InputSource::System, None).await;
    assert!(matches!(
        h.mcp_cua_apps(&next, "com.apple.Notes").await,
        SurfaceResult::NeedsHuman { .. }
    ));
    assert!(is_granted(&h.mcp_cua_apps(&next, "com.apple.finder").await));
    // Asked for together, only the revoked app gets a card.
    let both = crate::mcp::extra_dispatch::handle_host(
        &h.host,
        &next,
        "computer_use.request",
        serde_json::json!({"purpose": "both", "apps": ["com.apple.Notes", "com.apple.finder"]}),
    )
    .await
    .unwrap();
    assert!(matches!(both, SurfaceResult::NeedsHuman { .. }));
    let open = h.host.store().fold(&root).unwrap().open_requests;
    let apps: Vec<_> = open
        .iter()
        .filter_map(|o| o.computer_use_app.as_ref().map(|a| a.app.as_str()))
        .collect();
    assert!(!apps.is_empty() && apps.iter().all(|app| *app == "com.apple.Notes"), "{apps:?}");

    // An app only full access admitted has no record of its own: the revoke becomes it.
    h.desk.revoke(&root, "com.apple.finder").unwrap();
    assert_eq!(h.launch_app_code(&next, "com.apple.finder").await, ASKS);
    assert_eq!(h.launch_app_code(&next, "com.apple.Mail").await, ADMITTED);
}

#[tokio::test]
async fn full_access_wake_only_runs_never_ask_for_an_app() {
    let h = Harness::open().await;
    let root = h.new_thread(h.plain("wake-root", RuntimeMode::FullAccess), None);
    h.pr_watch_wake(&root, "background-wait:checks:app-1", None).await;
    let wake = h.caller(&root, None).await;
    h.assert_no_card(&wake, "background wait").await;
    let child = h.launch_local_child(&wake, "wake-child").await;
    h.assert_no_card(&child, "child of a wake").await;
    h.finish(&root, &wake).await;
    let report = InputSource::Child { thread_id: ThreadId::new("thr_on_another_machine") };
    let reported = h.input(&root, "remote-report:corr:seq:1", report, None).await;
    h.assert_no_card(&reported, "report from another machine").await;
}

/// Every lower mode asks, on a person's thread, a bot's thread and a launch from another machine.
#[tokio::test]
async fn lower_modes_ask_for_every_app() {
    let h = Harness::open().await;
    let bot = h.full_access_bot().await;
    for mode in [
        RuntimeMode::ApprovalRequired,
        RuntimeMode::AutoAcceptEdits,
        RuntimeMode::Auto,
    ] {
        let name = mode.as_str().to_owned();
        let root = h.new_thread(h.plain(&name, mode.clone()), None);
        h.person_says(&root, &format!("p-{name}"), "open finder", "followup").await;
        h.assert_asks(&h.caller(&root, None).await, &name).await;

        let remote = h
            .remote_task(&format!("remote-{name}"), "thr_hub_bot_main", mode.clone())
            .await;
        h.assert_asks(&remote, &format!("remote {name}")).await;

        h.set_mode(&bot.session_thread_id, &name).await;
        let run = h
            .input(&bot.session_thread_id, &format!("fire_{name}"), InputSource::System, None)
            .await;
        assert_eq!(h.launch_app_code(&run, "com.apple.finder").await, ASKS, "bot {name}");
        h.finish(&bot.session_thread_id, &run).await;
    }
}

/// A child is refused above its parent at the start, and one that was started in full access asks
/// again as soon as any thread above it is lowered or enters Plan mode.
#[tokio::test]
async fn a_child_never_gets_more_than_its_parents() {
    let h = Harness::open().await;
    for mode in [
        RuntimeMode::ApprovalRequired,
        RuntimeMode::AutoAcceptEdits,
        RuntimeMode::Auto,
    ] {
        let name = mode.as_str().to_owned();
        let root = h.new_thread(h.plain(&format!("low-{name}"), mode), None);
        h.person_says(&root, &format!("low-{name}"), "go", "followup").await;
        let caller = h.caller(&root, None).await;
        let args = serde_json::json!({
            "title": "too much", "runtimeMode": "full-access", "message": "go", "task": "go"
        });
        let mut launch = args.clone();
        launch.as_object_mut().unwrap().remove("task");
        let mut task = args;
        task.as_object_mut().unwrap().remove("message");
        for result in [
            McpHost::thread_launch(h.host.mcp(), &caller, serde_json::from_value(launch).unwrap())
                .await,
            McpHost::task_create(h.host.mcp(), &caller, serde_json::from_value(task).unwrap())
                .await,
        ] {
            assert!(
                matches!(&result, SurfaceResult::Error { error, .. }
                    if error.reason == "runtime_mode_escalation_denied"),
                "{name}: {result:?}"
            );
        }
    }

    let root = h.new_thread(h.plain("lowered-root", RuntimeMode::FullAccess), None);
    h.pr_watch_wake(&root, "background-wait:checks:low", None).await;
    let root_run = h.caller(&root, None).await;
    let middle = h.launch_local_child(&root_run, "middle").await;
    let leaf = h.task_create(&middle, "leaf").await;
    h.assert_no_card(&leaf, "leaf").await;
    h.set_mode(&root, "auto").await;
    h.assert_asks(&leaf, "leaf under a lowered root").await;

    // A launcher this machine holds is judged by its card, also when the launch names a machine.
    let low = h.new_thread(h.plain("held-launcher", RuntimeMode::Auto), None);
    let held = h
        .remote_task("held", low.as_str(), RuntimeMode::FullAccess)
        .await;
    h.assert_asks(&held, "launcher held here").await;
}

/// A channel's conversation, its workers, and what it or its people send into the owner's threads need
/// no card in full access (owner 2027-01-01). Somebody else's bot and an archived one still ask.
#[tokio::test]
async fn full_access_runs_from_outside_never_ask_for_an_app() {
    let h = Harness::open().await;
    let bot = h.full_access_bot().await;
    let slack = h.new_thread(
        crate::core::commands::NewThread {
            kind: ThreadKind::Bot,
            bot_id: Some(bot.bot_id.clone()),
            parent: Some(goat2_contracts::ParentRef::new(
                bot.session_thread_id.clone(),
                goat2_contracts::ItemId::new("slack-app"),
            )),
            ..h.plain("Slack: outside", RuntimeMode::FullAccess)
        },
        Some(ThreadId::new("thr_slack_apptest")),
    );
    let slack_worker = h.worker_of(&slack, "slack-worker");
    for (tag, tid) in [("channel", &slack), ("channel worker", &slack_worker)] {
        let run = h.input(tid, &format!("fire-{tag}"), InputSource::System, None).await;
        h.assert_no_card_and_no_vouch(&run, tag).await;
    }

    for (n, (tag, from, sender)) in [
        ("message of a channel", InputSource::System, Some(&slack)),
        ("message of a channel's worker", InputSource::System, Some(&slack_worker)),
        ("report of a channel", InputSource::Child { thread_id: slack.clone() }, None),
        ("report of a channel's worker", InputSource::Child { thread_id: slack_worker.clone() }, None),
        (
            "channel person",
            InputSource::Telegram {
                connection_id: "c".into(),
                chat_id: "1".into(),
                chat_title: None,
                message_thread_id: None,
                user_id: "u".into(),
                user_name: None,
                is_direct_message: None,
                message_id: "m".into(),
            },
            None,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let root = h.new_thread(h.plain(tag, RuntimeMode::FullAccess), None);
        let run = h.input(&root, &format!("outside-{n}"), from, sender).await;
        h.assert_no_card_and_no_vouch(&run, tag).await;
    }

    for origin in ["thr_slack_c1_1", "thr_discord_g1_2", "thr_telegram_unlinked_3"] {
        let run = h.remote_task(origin, origin, RuntimeMode::FullAccess).await;
        h.assert_no_card_and_no_vouch(&run, origin).await;
    }

    let task = h.worker_of(&bot.session_thread_id, "untrusted-task");
    crate::bot::registry::update_bot(&h.host, &bot.bot_id, |b| {
        b.trust_origin = goat2_contracts::bot::BotTrustOrigin::SharedExternal;
    })
    .unwrap();
    let run = h.input(&task, "untrusted-bot", InputSource::System, None).await;
    h.assert_asks(&run, "task of an untrusted bot").await;

    // An archived bot has none either, and it gets it back when it is restored.
    let archive = |at: Option<&str>| {
        crate::bot::registry::update_bot(&h.host, &bot.bot_id, |b| {
            b.trust_origin = goat2_contracts::bot::BotTrustOrigin::LocalOwner;
            b.archived_at = at.map(str::to_owned);
        })
        .unwrap();
    };
    let told = h.new_thread(h.plain("told", RuntimeMode::FullAccess), None);
    let told = h.relays(&run, &told).await;
    archive(Some("2027-01-01T00:00:00Z"));
    h.assert_no_card(&told, "what the bot sent before it was archived").await;
    assert!(h.vouches(&told).await, "what the bot sent before it was archived");
    for app in ["com.apple.finder", "com.apple.Notes"] {
        assert_eq!(h.launch_app_code(&run, app).await, ASKS, "archived bot: {app}");
    }
    archive(None);
    assert_eq!(h.launch_app_code(&run, "com.apple.Notes").await, ADMITTED, "restored bot");
}

/// What an outsider asked for needs no card either when it goes through the owner's threads, and every
/// one of them still knows that an outsider is behind it when another machine asks for the vouch.
#[tokio::test]
async fn an_outsiders_request_relayed_through_an_owners_thread_needs_no_card_and_gets_no_vouch() {
    let h = Harness::open().await;
    let bot = h.full_access_bot().await;
    let conversation = |id: Option<&str>, title: &str| {
        h.new_thread(
            crate::core::commands::NewThread {
                kind: ThreadKind::Bot,
                bot_id: Some(bot.bot_id.clone()),
                parent: Some(goat2_contracts::ParentRef::new(
                    bot.session_thread_id.clone(),
                    goat2_contracts::ItemId::new(format!("item-{title}")),
                )),
                ..h.plain(title, RuntimeMode::FullAccess)
            },
            id.map(ThreadId::new),
        )
    };
    let slack = conversation(Some("thr_slack_relay"), "slack");
    // Restored on another hub, a channel conversation has a plain id.
    let restored = conversation(None, "restored");
    let unvouched = h.create_remote_launched_thread(
        "unvouched-sender",
        ThreadKind::User,
        LaunchLineageVia::ThreadLaunch,
        "thr_hub_x",
        RuntimeMode::FullAccess,
    );
    for (tag, sender) in [
        ("slack", &slack),
        ("restored channel", &restored),
        ("unvouched launch", &unvouched),
    ] {
        let from = h.input(sender, &format!("start-{tag}"), InputSource::System, None).await;
        let owner = h.new_thread(h.plain(tag, RuntimeMode::FullAccess), None);
        let relay = h.relays(&from, &owner).await;
        let task = h.task_create(&relay, &format!("task-{tag}")).await;
        h.assert_no_card_and_no_vouch(&task, &format!("{tag}: task of the relaying run")).await;
        let launched = h.launch_local_child(&relay, &format!("launch-{tag}")).await;
        h.assert_no_card_and_no_vouch(&launched, &format!("{tag}: launch of the relaying run"))
            .await;
        let next = h.new_thread(h.plain(&format!("next-{tag}"), RuntimeMode::FullAccess), None);
        let next = h.relays(&launched, &next).await;
        h.assert_no_card_and_no_vouch(&next, &format!("{tag}: two threads further")).await;
    }

    // The same relay without an outsider is vouched for.
    let first = h.new_thread(h.plain("inside", RuntimeMode::FullAccess), None);
    let first = h.input(&first, "start-inside", InputSource::System, None).await;
    let second = h.new_thread(h.plain("inside-2", RuntimeMode::FullAccess), None);
    let second = h.sends(&first, &second).await;
    h.assert_no_card(&second, "message of an owner's thread").await;
    assert!(h.vouches(&second).await, "message of an owner's thread");
    let relayed = h.new_thread(h.plain("inside-3", RuntimeMode::FullAccess), None);
    let relayed = h.relays(&second, &relayed).await;
    h.assert_no_card(&relayed, "the relay itself is not what asks").await;
    let task = h.task_create(&second, "inside-task").await;
    h.assert_no_card(&task, "its task").await;
}

/// What only the owner may do asks for the outsider alone, in any mode. A run that nobody sent anything into, such as a
/// goal that goes on or a follow-up of the host, answers for all that its thread heard before.
#[tokio::test]
async fn an_outsider_is_found_in_any_mode_and_behind_what_a_run_arranged() {
    let h = Harness::open().await;
    let asks = |title: &str| h.new_thread(h.plain(title, RuntimeMode::ApprovalRequired), None);
    let append = |thread: &ThreadId, lines: serde_json::Value| {
        h.host.append(thread, serde_json::from_value(lines).unwrap()).unwrap();
    };
    let inside = async |run: &Caller| {
        crate::cua::desk::is_inside_run(&h.host, &run.thread_id, &run.run_id).await
    };
    let first_run = async |thread: &ThreadId, is_inside: bool| {
        if is_inside {
            h.person_says(thread, thread.as_str(), "go", "followup").await;
        } else {
            h.remote_agent_send(thread, "mcp:client:send:first", None).await;
        }
        h.caller(thread, None).await
    };
    for is_inside in [true, false] {
        let thread = asks("first");
        let first = first_run(&thread, is_inside).await;
        let next = h.relays(&first, &asks("next")).await;
        h.finish(&thread, &first).await;
        let woken = h.input(&thread, "background-wait:k", InputSource::System, None).await;
        h.finish(&thread, &woken).await;
        // Last, because the host ends a run that it did not start itself as soon as the thread hears anything.
        let goal = Caller { run_id: RunId::new("run_goal"), ..first.clone() };
        append(&thread, serde_json::json!([{"type": "run.started", "runId": "run_goal", "inputIds": [], "generation": 1}]));
        for run in [first, next, woken, goal] {
            assert_eq!(inside(&run).await, is_inside, "{run:?}");
        }
    }
    // Another machine vouches for what its agent does on this screen, and not for apps.
    let elsewhere = h.remote_task("elsewhere", "thr_hub", RuntimeMode::FullAccess).await;
    let told = h.relays(&elsewhere, &asks("told")).await;
    assert!(!inside(&told).await);
    // After the owner spoke: what does not say whose it is, and what an earlier run left behind (`bgproc:`,
    // `continuation:`). An outsider started that run, or somebody answered its question and nobody remembers who.
    let there = InputSource::Child { thread_id: ThreadId::new("thr_on_another_machine") };
    let ours = ["fire_k", "decision-route:k", "answer:k", "bgproc:k", "bgproc:steered", "continuation:k"];
    let ours = ours.map(|key| (key, InputSource::System));
    for (key, from) in ours.into_iter().chain([("remote-report:k", there)]) {
        let thread = asks(key);
        let mut earlier = None;
        let is_answered = key.starts_with("continuation:");
        if is_answered || key.starts_with("bgproc:") {
            let run = first_run(&thread, is_answered).await;
            if is_answered {
                append(&thread, serde_json::json!([
                    {"type": "request.opened", "requestId": "req_k", "runId": run.run_id, "kind": "question", "summary": "Which?"},
                    {"type": "request.resolved", "requestId": "req_k", "outcome": "answered"}
                ]));
                assert!(!inside(&run).await);
            }
            h.finish(&thread, &run).await;
            earlier = Some(run.run_id);
        }
        h.person_says(&thread, key, "go", "followup").await;
        let mut run = h.caller(&thread, earlier.as_ref()).await;
        assert!(inside(&run).await, "{key}");
        if key == "bgproc:steered" {
            h.pr_watch_wake(&thread, "bgproc:into", Some(InputMode::Steer)).await;
            until(&h.host, key, |host| {
                let lines = host.store().read_after(&thread, 0).unwrap();
                lines.iter().any(|line| matches!(line.event, LogEvent::InputSteering(_)))
            })
            .await;
        } else {
            h.finish(&thread, &run).await;
            run = h.input(&thread, key, from, None).await;
        }
        assert!(!inside(&run).await, "{key}");
    }
}

/// A bot that works in rounds of task and report for a long time, and the same after a restart, when
/// nothing in memory names the sending runs any more.
#[tokio::test]
async fn long_report_chains_and_a_restart_bring_no_card_back() {
    let h = Harness::open().await;
    let store = |thread: &ThreadId, events: Vec<LogEvent>| {
        h.host.append(thread, events).unwrap();
    };
    let root = h.new_thread(h.plain("rounds", RuntimeMode::FullAccess), None);
    let mut run = h.input(&root, "rounds-start", InputSource::System, None).await;
    let worker = h.worker_of(&root, "rounds-worker");
    let accepted = |id: &str, from: InputSource, sender: Option<&ThreadId>, key: String| {
        LogEvent::InputAccepted(goat2_contracts::InputAccepted {
            input_id: goat2_contracts::InputId::new(id),
            from,
            created_by: sender.map(|_| Actor::Agent),
            sender_thread_id: sender.cloned(),
            creation_source: sender.map(|_| CreationSource::Mcp),
            mode: InputMode::Followup,
            text: String::new(),
            attachments: Vec::new(),
            context_records: Vec::new(),
            client_request_id: key,
            kind: None,
            source: None,
            request_hash: None,
            starts_run: true,
            model_override: None,
            quoted_message: None,
            trigger: None,
        })
    };
    for round in 0..40 {
        // The worker's next round: nobody recorded which run asked for it (`continueFrom`, restart).
        let (input, worked) = (format!("in_w{round}"), format!("run_w{round}"));
        store(
            &worker,
            vec![
                accepted(&input, InputSource::System, Some(&root), format!("continue-{round}")),
                LogEvent::RunStarted(goat2_contracts::RunStarted {
                    run_id: RunId::new(&worked),
                    input_ids: vec![goat2_contracts::InputId::new(&input)],
                    generation: 1,
                    engine_ref: None,
                }),
                run_finished(&worked),
            ],
        );
        h.finish(&root, &run).await;
        let report = InputSource::Child { thread_id: worker.clone() };
        let key = format!("child:{worker}:{worked}");
        run = h.input(&root, &key, report, None).await;
        if round % 10 == 0 {
            assert_eq!(h.launch_app_code(&run, "com.apple.finder").await, ADMITTED, "{round}");
        }
    }
    h.assert_no_card(&run, "after forty rounds").await;
}

/// A line written long after the message was sent does not hide who sent it, although the sender has
/// started two clean runs since.
#[tokio::test]
async fn a_retry_or_a_late_approval_does_not_hide_an_outsider_from_the_vouch() {
    let h = Harness::open().await;
    let bot = h.full_access_bot().await;
    let owner = h.new_thread(h.plain("late-owner", RuntimeMode::FullAccess), None);
    let slack = h.new_thread(
        crate::core::commands::NewThread {
            kind: ThreadKind::Bot,
            bot_id: Some(bot.bot_id.clone()),
            parent: Some(goat2_contracts::ParentRef::new(
                bot.session_thread_id.clone(),
                goat2_contracts::ItemId::new("slack-late"),
            )),
            ..h.plain("Slack: late", RuntimeMode::FullAccess)
        },
        Some(ThreadId::new("thr_slack_late")),
    );
    let from = h.input(&slack, "late-start", InputSource::System, None).await;
    let tainted = h.relays(&from, &owner).await;
    let child = h.launch_local_child(&tainted, "late-child").await;
    let first = h
        .host
        .store()
        .read_after(&child.thread_id, 0)
        .unwrap()
        .into_iter()
        .find_map(|l| match l.event {
            LogEvent::InputAccepted(i) => Some(i.input_id),
            _ => None,
        })
        .unwrap();
    h.finish(&child.thread_id, &child).await;
    h.finish(&owner, &tainted).await;
    for n in 0..2 {
        let clean = h.input(&owner, &format!("late-clean-{n}"), InputSource::System, None).await;
        h.finish(&owner, &clean).await;
    }
    let key = format!("retry:{}:{first}", child.run_id);
    let retried = h
        .input(&child.thread_id, &key, InputSource::System, Some(&owner))
        .await;
    h.assert_no_card_and_no_vouch(&retried, "a retry").await;

    let other = h.new_thread(h.plain("late-other", RuntimeMode::FullAccess), None);
    let approved = h
        .input(&other, "approved-escalation:d1", InputSource::System, Some(&owner))
        .await;
    h.assert_no_card_and_no_vouch(&approved, "a message a person approved later").await;

    // What was steered into a run counts for the run that goes on with it.
    let moved = h.new_thread(h.plain("late-moved", RuntimeMode::FullAccess), None);
    let run = h.input(&moved, "moved-first", InputSource::System, None).await;
    let steer = goat2_contracts::InputId::new("in_late_steer");
    let mut channel = h
        .host
        .store()
        .read_after(&moved, 0)
        .unwrap()
        .into_iter()
        .find_map(|l| match l.event {
            LogEvent::InputAccepted(i) => Some(i),
            _ => None,
        })
        .unwrap();
    channel.input_id = steer.clone();
    channel.client_request_id = "late-steer".into();
    channel.sender_thread_id = Some(slack.clone());
    channel.starts_run = false;
    h.host
        .append(
            &moved,
            vec![
                LogEvent::InputAccepted(channel),
                LogEvent::InputSteering(goat2_contracts::InputSteering {
                    input_id: steer.clone(),
                    run_id: run.run_id.clone(),
                }),
                LogEvent::InputDelivered(goat2_contracts::InputDelivered {
                    input_id: steer,
                    run_id: run.run_id.clone(),
                    delivered_as: goat2_contracts::DeliveredAs::Steer,
                    outcome: goat2_contracts::DeliveryOutcome::Accepted,
                }),
            ],
        )
        .unwrap();
    h.finish(&moved, &run).await;
    let key = format!("account-move:{}", run.run_id);
    let on = h.input(&moved, &key, InputSource::System, None).await;
    h.assert_no_card_and_no_vouch(&on, "a run that goes on after an account move").await;

    // The retry of a message with nobody outside behind it is vouched for.
    let root = h.new_thread(h.plain("retry-root", RuntimeMode::FullAccess), None);
    let run = h.input(&root, "retry-first", InputSource::System, None).await;
    let first = h
        .host
        .store()
        .read_after(&root, 0)
        .unwrap()
        .into_iter()
        .find_map(|l| match l.event {
            LogEvent::InputAccepted(i) => Some(i.input_id),
            _ => None,
        })
        .unwrap();
    h.finish(&root, &run).await;
    let key = format!("retry:{}:{first}", run.run_id);
    let again = h.input(&root, &key, InputSource::System, None).await;
    h.assert_no_card(&again, "a clean retry").await;
    assert!(h.vouches(&again).await, "a clean retry");
}

/// Only the app and foreground cards go: on the same unattended full-access run everything else holds.
#[tokio::test]
async fn every_other_guard_holds_on_an_unattended_full_access_run() {
    let h = Harness::open().await;
    let run = h
        .remote_task("guards", "thr_hub_bot_main", RuntimeMode::FullAccess)
        .await;
    let tid = run.thread_id.clone();
    h.assert_no_card(&run, "guards").await;

    // The control gates still need a person behind the run.
    assert!(!h.desk.full_access_run(&tid, &run.run_id).await);
    assert!(!crate::grants::full_access_person_run(&h.host, &run).await);
    // Password managers and GOAT itself are never controllable.
    for app in ["com.1password.1password", "si.goat.goat2.dev"] {
        assert_eq!(h.launch_app_code(&run, app).await, "app_excluded", "{app}");
    }
    // A Decline in this run wins, and only for that app.
    h.desk.ask(&tid, &run.run_id, "com.apple.Notes").await.unwrap();
    h.host
        .command(desk_command(serde_json::json!({
            "type": "resolve_request", "reqId": "deny-notes", "clientRequestId": "deny-notes",
            "threadId": tid,
            "requestId": request_id(&tid, &run.run_id, "com.apple.Notes"),
            "outcome": "decline"
        })))
        .await
        .unwrap();
    assert_eq!(h.launch_app_code(&run, "com.apple.Notes").await, "app_denied");
    assert!(matches!(
        h.mcp_cua_apps(&run, "com.apple.Notes").await,
        SurfaceResult::Error { ref error, .. } if error.reason == "app_denied"
    ));
    assert_eq!(h.launch_app_code(&run, "com.apple.finder").await, ADMITTED);
    // Until the person answers an open foreground card, foreground control stays allowed. Their Decline
    // then wins over full access.
    h.open_foreground_card(&tid, &run.run_id);
    assert!(is_granted(&h.mcp_cua_foreground(&run).await));
    h.host
        .command(desk_command(serde_json::json!({
            "type": "resolve_request", "reqId": "deny-fg", "clientRequestId": "deny-fg",
            "threadId": tid,
            "requestId": foreground_request_id(&tid, &run.run_id),
            "outcome": "decline"
        })))
        .await
        .unwrap();
    assert!(h.desk.foreground_denied(&tid, &run.run_id).await);
    assert!(matches!(
        h.mcp_cua_foreground(&run).await,
        SurfaceResult::Error { ref error, .. } if error.reason == "foreground_denied"
    ));
    // A run the log does not show is nobody's.
    assert!(!h.desk.full_access_foreground_run(&tid, &RunId::new("run_unknown")).await);
    assert!(!h.desk.full_access_app_run(&tid, &RunId::new("run_unknown"), "com.apple.finder").await);

    h.host
        .command(desk_command(serde_json::json!({
            "type": "change_thread", "reqId": "plan-guards", "clientRequestId": "plan-guards",
            "threadId": tid, "interactionMode": "plan"
        })))
        .await
        .unwrap();
    assert_eq!(
        h.launch_app_code(&run, "com.apple.finder").await,
        "plan_mode_read_only"
    );
    assert_eq!(h.desk.active_run_full_access_app(&tid, "com.apple.finder").await, Some(false));
    assert!(!h.desk.full_access_foreground_run(&tid, &run.run_id).await);
    assert!(matches!(
        h.mcp_cua_foreground(&run).await,
        SurfaceResult::Error { ref error, .. } if error.reason == "plan_mode_read_only"
    ));
}
