// Return in Go to Folder and Open in an Open panel, in a chat app with strict input guards. The
// tree has the shape of the pinned macOS driver's: `parent_index` links, `identifier`, and
// `elements_complete: false` on an ordinary read.

#[cfg(unix)]
struct PanelRig {
    dir: tempfile::TempDir,
    engine: CuaAppEngine,
}

/// Window > Open panel sheet > Go to Folder sheet > path field, beside the chat's message field.
#[cfg(unix)]
fn go_to_folder_tree() -> Vec<Value> {
    vec![
        json!({"role": "AXWindow", "label": "Friend"}),
        json!({"role": "AXTextArea", "label": "Message", "parent_index": 0}),
        json!({"role": "AXSheet", "label": "Open", "identifier": "open-panel", "parent_index": 0}),
        json!({"role": "AXButton", "label": "Open", "identifier": "OKButton", "parent_index": 2}),
        json!({"role": "AXSheet", "label": "Go to Folder", "identifier": "GoToWindow", "parent_index": 2}),
        json!({"role": "AXTextField", "label": "Path", "identifier": "PathTextField", "parent_index": 4}),
    ]
}

#[cfg(unix)]
impl PanelRig {
    async fn start(tree: Vec<Value>) -> Self {
        let dir = tempfile::Builder::new()
            .prefix("cua-panel-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");
        let tree_path = dir.path().join("tree.json");
        std::fs::write(&tree_path, serde_json::to_string(&tree).unwrap()).unwrap();
        let answer_path = dir.path().join("answer.json");
        let extra = format!(
            r#"
        if name == "get_window_state":
            reads = globals().get("reads", 0) + 1
            globals()["reads"] = reads
            nodes = json.load(open({tree_path:?}))
            lines = []
            for i, node in enumerate(nodes):
                node["element_index"] = i
                node["element_token"] = "t%d-%d" % (i, reads)
                node["frame"] = {{"x":10,"y":10 + 30 * i,"w":200,"h":24}} if i else {{"x":0,"y":0,"w":500,"h":400}}
                depth, up = 0, node.get("parent_index")
                while up is not None and up < len(nodes) and depth < 20:
                    depth, up = depth + 1, nodes[up].get("parent_index")
                name_of = " [id=%s]" % node["identifier"] if node.get("identifier") else ""
                lines.append("  " * depth + '- [%d] %s "%s"%s' % (i, node["role"], node["label"], name_of))
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{
                "pid":42,"window_id":7,"window_title":"Friend",
                "window_bounds":{{"x":0,"y":0,"width":500,"height":400}},
                "tree_markdown":"\n".join(lines),"elements_complete":False,
                "snapshot_id":"snap-%d" % reads,"elements":nodes
            }})}})
            handled = True
        elif name in ("press_key", "click", "set_value") and os.path.exists({answer_path:?}):
            send({{"jsonrpc":"2.0","id":req_id,"result":err_result(json.load(open({answer_path:?})))}})
            handled = True
        elif name in ("press_key", "click", "set_value"):
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"effect":"unverifiable"}})}})
            handled = True
        elif name == "bring_to_front":
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"effect":"confirmed","activated":True}})}})
            handled = True
"#
        );
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
        let launch = DriverLaunch {
            executable: write_fake_mcp_executable(dir.path(), "panel-driver", &script),
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        desk.full_access
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let mut engine = CuaAppEngine::new(Some(launch), None, desk);
        engine.set_strict_input_guards(true);
        person_idle(&mut engine, Some(3600.0));
        wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind");
        let rig = Self { dir, engine };
        rig.call(AppMethod::GetWindowState, json!({}))
            .await
            .expect("first read");
        rig.engine
            .inner
            .lock()
            .await
            .bound
            .get_mut(&CuaAppEngine::bound_key(&bound_ctx()).unwrap())
            .unwrap()
            .bundle_id = Some("com.kakao.KakaoTalkMac".into());
        rig
    }

    async fn call(&self, method: AppMethod, args: Value) -> Result<AppReply, AppError> {
        self.engine
            .call(startup_ctx_from(bound_ctx()), method, args)
            .await
    }

    /// Observes and returns the reference of the element with this index.
    async fn observe(&self, index: u64) -> Value {
        let seen = self
            .call(AppMethod::GetWindowState, json!({}))
            .await
            .expect("observe");
        seen.value["elements"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["index"] == index)
            .unwrap()["ref"]
            .clone()
    }

    fn sent(&self, tool: &str) -> Vec<Value> {
        std::fs::read_to_string(self.dir.path().join("calls.jsonl"))
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|entry| entry["tool"] == tool)
            .map(|entry| entry["args"].clone())
            .collect()
    }

    /// Every following input is refused by the driver with this code, before anything is sent.
    fn refuse_inputs(&self, code: &str) {
        std::fs::write(
            self.dir.path().join("answer.json"),
            json!({"effect": "refused", "code": code}).to_string(),
        )
        .unwrap();
    }
}

#[cfg(unix)]
fn person_idle(engine: &mut CuaAppEngine, seconds: Option<f64>) {
    engine.person_idle = match seconds {
        Some(seconds) if seconds > 60.0 => || Some(3600.0),
        Some(_) => || Some(0.0),
        None => || None,
    };
}

#[cfg(unix)]
#[tokio::test]
async fn return_in_go_to_folder_needs_no_send_flag_and_goes_to_the_path_field() {
    for targeted in [false, true] {
        let rig = PanelRig::start(go_to_folder_tree()).await;
        let field = rig.observe(5).await;
        let args = if targeted {
            json!({"key": "Return", "elementRef": field})
        } else {
            json!({"key": "Return"})
        };
        rig.call(AppMethod::PressKey, args)
            .await
            .expect("Return in Go to Folder");
        let sent = rig.sent("press_key");
        assert_eq!(sent.len(), 1, "{sent:?}");
        let token = sent[0]["element_token"].as_str().unwrap_or_default();
        assert!(token.starts_with("t5-"), "the path field: {sent:?}");
        assert_ne!(sent[0]["delivery_mode"], "foreground", "{sent:?}");
        assert!(sent[0].get("send").is_none(), "{sent:?}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn return_stays_guarded_unless_the_tree_proves_go_to_folder() {
    let edit = |change: &dyn Fn(&mut Vec<Value>)| {
        let mut tree = go_to_folder_tree();
        change(&mut tree);
        tree
    };
    for (why, tree) in [
        ("the nearest sheet is the Open panel", edit(&|t| t[5]["parent_index"] = json!(2))),
        ("no sheet above the field", edit(&|t| t[5]["parent_index"] = json!(0))),
        ("the parent is not listed", edit(&|t| t[5]["parent_index"] = json!(40))),
        ("the parents form a loop", edit(&|t| t[4]["parent_index"] = json!(4))),
        ("an unnamed sheet", edit(&|t| t[4]["identifier"] = json!("other"))),
        ("another field", edit(&|t| t[5]["identifier"] = json!("SearchField"))),
        ("not a text field", edit(&|t| t[5]["role"] = json!("AXStaticText"))),
        ("web content", edit(&|t| t[5]["in_web_content"] = json!(true))),
        ("a web page above it", edit(&|t| t[2]["role"] = json!("AXWebArea"))),
        ("two path fields", edit(&|t| {
            let twin = t[5].clone();
            t.push(twin);
        })),
    ] {
        let rig = PanelRig::start(tree).await;
        rig.observe(1).await;
        let refused = rig
            .call(AppMethod::PressKey, json!({"key": "Return"}))
            .await
            .expect_err(why);
        assert!(refused.nothing_sent(), "{why}");
        assert!(rig.sent("press_key").is_empty(), "{why}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn return_stays_guarded_after_the_read_is_old() {
    let rig = PanelRig::start(go_to_folder_tree()).await;
    let field = rig.observe(5).await;
    rig.call(AppMethod::SetValue, json!({"elementRef": field, "value": "/tmp"}))
        .await
        .expect("set the path");
    rig.call(AppMethod::PressKey, json!({"key": "Return"}))
        .await
        .expect_err("an input went out since the read");
    rig.observe(5).await;
    rig.call(AppMethod::PressKey, json!({"key": "cmd+Return"}))
        .await
        .expect_err("a chord is not a bare Return");
    rig.call(
        AppMethod::GetWindowState,
        json!({"mode": "query", "query": {"id": "PathTextField"}}),
    )
    .await
    .expect("query");
    rig.call(AppMethod::PressKey, json!({"key": "Return"}))
        .await
        .expect_err("a query shows only a part of the window");
    assert!(rig.sent("press_key").is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn return_stays_guarded_when_a_person_may_have_used_the_mac_since_the_read() {
    for idle in [Some(0.0), None] {
        let mut rig = PanelRig::start(go_to_folder_tree()).await;
        rig.observe(5).await;
        person_idle(&mut rig.engine, idle);
        rig.call(AppMethod::PressKey, json!({"key": "Return"}))
            .await
            .expect_err("a person may have closed the sheet");
        assert!(rig.sent("press_key").is_empty(), "{idle:?}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn return_in_go_to_folder_is_never_sent_twice_or_in_the_foreground() {
    for code in ["background_unavailable", "stale_element_token"] {
        let rig = PanelRig::start(go_to_folder_tree()).await;
        rig.call(AppMethod::BringToFront, json!({"settle": false}))
            .await
            .expect("bringToFront");
        rig.observe(5).await;
        rig.refuse_inputs(code);
        let reply = rig
            .call(AppMethod::PressKey, json!({"key": "Return"}))
            .await
            .expect("the driver's refusal passes through");
        assert_eq!(reply.effect, Effect::NotSent, "{code}");
        let sent = rig.sent("press_key");
        assert_eq!(sent.len(), 1, "{code}: {sent:?}");
        assert_ne!(sent[0]["delivery_mode"], "foreground", "{code}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn open_in_a_chat_apps_open_panel_needs_the_send_flag() {
    let panel = |identifier: &str, button: &str| {
        let mut tree = go_to_folder_tree();
        tree.truncate(4);
        tree[2]["identifier"] = json!(identifier);
        tree[3]["identifier"] = json!(button);
        tree
    };
    for (sheet, button, guarded) in [
        ("open-panel", "OKButton", true),
        ("unknown-sheet", "OKButton", true),
        ("save-panel", "OKButton", false),
        ("open-panel", "CancelButton", false),
        ("alert", "action-button-1", false),
    ] {
        for (method, input) in [
            (AppMethod::Click, json!({})),
            (AppMethod::PressKey, json!({"key": "space"})),
        ] {
            let rig = PanelRig::start(panel(sheet, button)).await;
            let mut args = input;
            args["elementRef"] = rig.observe(3).await;
            let answer = rig.call(method, args.clone()).await;
            if !guarded {
                answer.unwrap_or_else(|e| panic!("{sheet} {button}: {e:?}"));
                continue;
            }
            let refused = answer.err().unwrap_or_else(|| panic!("{sheet} {button} was sent"));
            assert_eq!(refused.code(), "permission_denied", "{sheet} {button}");
            assert!(refused.nothing_sent());
            args["send"] = json!(true);
            rig.call(method, args).await.expect("with send: true");
        }
    }
}

/// The driver leaves a sheet out of its list when it could not read the sheet's actions, and its buttons
/// then hang off the window. Only a proven Save panel frees the confirm button.
#[cfg(unix)]
#[tokio::test]
async fn open_needs_the_send_flag_when_its_panel_is_not_listed() {
    for parent in [0, 40] {
        let mut tree = go_to_folder_tree();
        tree.truncate(4);
        tree[2]["role"] = json!("AXGroup");
        tree[2]["identifier"] = json!("");
        tree[3]["parent_index"] = json!(parent);
        let rig = PanelRig::start(tree).await;
        let button = rig.observe(3).await;
        let refused = rig
            .call(AppMethod::Click, json!({"elementRef": button}))
            .await
            .expect_err("the button may hand a file to the chat");
        assert_eq!(refused.code(), "permission_denied", "parent {parent}");
        assert!(rig.sent("click").is_empty());
    }
}

/// The open action of a file in the panel picks it as the Open button does.
#[cfg(unix)]
#[tokio::test]
async fn opening_a_file_in_a_chat_apps_open_panel_needs_the_send_flag() {
    for (sheet, action, guarded) in [
        ("open-panel", "open", true),
        ("open-panel", "ax_open", true),
        ("open-panel", "o-pen", true),
        ("save-panel", "open", false),
        ("open-panel", "press", false),
    ] {
        let mut tree = go_to_folder_tree();
        tree.truncate(4);
        tree[2]["identifier"] = json!(sheet);
        tree[3] = json!({"role": "AXImage", "label": "report.pdf", "actions": ["AXPress", "AXOpen"], "parent_index": 2});
        let rig = PanelRig::start(tree).await;
        let mut args = json!({"elementRef": rig.observe(3).await, "action": action});
        let answer = rig.call(AppMethod::Click, args.clone()).await;
        assert_eq!(answer.is_err(), guarded, "{sheet} {action}: {answer:?}");
        if guarded {
            args["send"] = json!(true);
            rig.call(AppMethod::Click, args).await.expect("with send: true");
        }
    }
}
