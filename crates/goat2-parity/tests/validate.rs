use goat2_parity::scenario::LoadedScenario;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};
static ID: AtomicUsize = AtomicUsize::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        Self::of("simple_turn")
    }
    fn of(name: &str) -> Self {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("scenarios")
            .join(name);
        let out = std::env::temp_dir().join(format!(
            "goat2-validate-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(out.join("transcripts")).unwrap();
        let json = fs::read(root.join("scenario.json")).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&json).unwrap();
        for stream in v["streams"].as_object().unwrap().values() {
            let path = stream["transcript"].as_str().unwrap();
            fs::copy(root.join(path), out.join(path)).unwrap();
        }
        fs::write(out.join("scenario.json"), json).unwrap();
        Self(out)
    }
    fn edit(&self, f: impl FnOnce(&mut serde_json::Value)) {
        let p = self.0.join("scenario.json");
        let mut v = serde_json::from_slice(&fs::read(&p).unwrap()).unwrap();
        f(&mut v);
        fs::write(p, serde_json::to_vec(&v).unwrap()).unwrap();
    }
    fn fails(&self) {
        assert!(LoadedScenario::load(&self.0).is_err());
    }
    fn fails_with(&self, message: &str) {
        let Err(error) = LoadedScenario::load(&self.0) else {
            panic!("validation passed, expected: {message}");
        };
        assert!(error.contains(message), "{error}");
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[test]
fn rejects_bad_declarations() {
    let f = Fixture::new();
    f.edit(|v| {
        let step = v["steps"][0].clone();
        v["steps"].as_array_mut().unwrap().push(step)
    });
    f.fails();
    let f = Fixture::new();
    f.edit(|v| v["steps"][0]["thread"] = "unknown".into());
    f.fails();
    let f = Fixture::new();
    f.edit(|v| {
        v["targets"]["v1"]["status"] = "unsupported".into();
        v["targets"]["v1"].as_object_mut().unwrap().remove("reason");
    });
    f.fails();
    let f = Fixture::new();
    f.edit(|v| {
        v["targets"]["v1"]["expect"] = v["expect"].clone();
    });
    f.fails();
    let f = Fixture::new();
    f.edit(|v| {
        v["steps"].as_array_mut().unwrap().push(
            serde_json::json!({"do":"await_call","id":"join","call":"unknown","timeoutMs":1}),
        );
    });
    f.fails();
    let f = Fixture::new();
    f.edit(|v| {
        let events = v["expect"]["threads"]
            .as_object_mut()
            .unwrap()
            .values_mut()
            .next()
            .unwrap()
            .as_array_mut()
            .unwrap();
        events.push(events[0].clone());
    });
    f.fails();
    let f = Fixture::new();
    f.edit(|v| {
        let id = v["expect"]["threads"]
            .as_object()
            .unwrap()
            .values()
            .next()
            .unwrap()[0]["id"]
            .clone();
        v["expect"]["happensBefore"] = serde_json::json!([[id, id]]);
    });
    f.fails();
    let f = Fixture::new();
    f.edit(|v| {
        let stream = v["streams"]
            .as_object_mut()
            .unwrap()
            .values_mut()
            .next()
            .unwrap();
        stream["provenance"]["sha256"] = "bad".into();
    });
    f.fails();
}

#[test]
fn remote_worker_steps_require_a_start_and_cannot_mix_drivers() {
    let f = Fixture::of("remote_worker_stop_cascade");
    LoadedScenario::load(&f.0).unwrap();
    f.edit(|v| {
        v["steps"].as_array_mut().unwrap().remove(0);
    });
    f.fails_with("not started");
    let f = Fixture::of("remote_worker_stop_cascade");
    f.edit(|v| {
        v["steps"].as_array_mut().unwrap().push(
            serde_json::json!({"do":"archive","id":"other","thread":"worker","archived":true}),
        )
    });
    f.fails_with("only remote worker steps");
    let f = Fixture::of("remote_worker_stop_cascade");
    f.edit(|v| v["steps"][0]["lostAnswer"] = "yes".into());
    f.fails();
}

macro_rules! invalid_case {
    ($name:ident, $edit:expr) => {
        #[test]
        fn $name() {
            let f = Fixture::new();
            f.edit($edit);
            f.fails();
        }
    };
}
invalid_case!(
    unknown_input_alias_in_expect,
    |v: &mut serde_json::Value| {
        let events = v["expect"]["threads"]
            .as_object_mut()
            .unwrap()
            .values_mut()
            .next()
            .unwrap();
        events[0]["input"] = "unknown".into();
    }
);
invalid_case!(happens_before_unknown_id, |v: &mut serde_json::Value| {
    v["expect"]["happensBefore"] = serde_json::json!([["unknown", "unknown2"]]);
});
invalid_case!(transcript_path_escape, |v: &mut serde_json::Value| {
    let stream = v["streams"]
        .as_object_mut()
        .unwrap()
        .values_mut()
        .next()
        .unwrap();
    stream["transcript"] = "../outside.ndjson".into();
});
invalid_case!(
    verbatim_source_hash_mismatch,
    |v: &mut serde_json::Value| {
        let stream = v["streams"]
            .as_object_mut()
            .unwrap()
            .values_mut()
            .next()
            .unwrap();
        stream["provenance"]["sourceSha256"] = "0".repeat(64).into();
    }
);
invalid_case!(pending_without_reason, |v: &mut serde_json::Value| {
    v["targets"]["v1"]["status"] = "pending".into();
    v["targets"]["v1"].as_object_mut().unwrap().remove("reason");
});
invalid_case!(await_call_for_waited_call, |v: &mut serde_json::Value| {
    let caller = v["threads"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .clone();
    v["steps"].as_array_mut().unwrap().extend([
        serde_json::json!({"do":"mcp","id":"call","caller":caller,"path":"x","args":{},"call":"c","wait":true}),
        serde_json::json!({"do":"await_call","id":"join","call":"c","timeoutMs":1})
    ]);
});
invalid_case!(scenario_wrong_version, |v: &mut serde_json::Value| {
    v["v"] = 2.into();
});

invalid_case!(unknown_thread_alias, |v: &mut serde_json::Value| {
    v["steps"][0]["thread"] = "unknown".into();
});
invalid_case!(duplicate_step_id, |v: &mut serde_json::Value| {
    let x = v["steps"][0].clone();
    v["steps"].as_array_mut().unwrap().push(x);
});
invalid_case!(duplicate_expected_event_id, |v: &mut serde_json::Value| {
    let e = v["expect"]["threads"]
        .as_object_mut()
        .unwrap()
        .values_mut()
        .next()
        .unwrap()
        .as_array_mut()
        .unwrap();
    e.push(e[0].clone());
});
invalid_case!(happens_before_cycle, |v: &mut serde_json::Value| {
    let id = v["expect"]["threads"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap()[0]["id"]
        .clone();
    v["expect"]["happensBefore"] = serde_json::json!([[id, id]]);
});
invalid_case!(tampered_transcript_sha256, |v: &mut serde_json::Value| {
    v["streams"]
        .as_object_mut()
        .unwrap()
        .values_mut()
        .next()
        .unwrap()["provenance"]["sha256"] = "0".repeat(64).into();
});
invalid_case!(
    transform_none_with_source_mismatch,
    |v: &mut serde_json::Value| {
        let p = &mut v["streams"]
            .as_object_mut()
            .unwrap()
            .values_mut()
            .next()
            .unwrap()["provenance"];
        p["sourceSha256"] = "0".repeat(64).into();
    }
);
invalid_case!(
    target_expect_without_decision,
    |v: &mut serde_json::Value| {
        v["targets"]["v1"]["expect"] = v["expect"].clone();
    }
);
invalid_case!(await_call_unknown_call, |v: &mut serde_json::Value| {
    v["steps"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"do":"await_call","id":"join","call":"unknown","timeoutMs":1}));
});
fn recording(v: &mut serde_json::Value) -> &mut serde_json::Value {
    let p = &mut v["streams"]
        .as_object_mut()
        .unwrap()
        .values_mut()
        .next()
        .unwrap()["provenance"];
    p["recorded"] = serde_json::json!({"engine":"codex-cli 0.0.0","model":"m","date":"2026-11-29","scrubbed":"x"});
    p
}
invalid_case!(recording_outside_v1_runner, |v: &mut serde_json::Value| {
    // simple_turn's source is a v1 fixture path, which a recording may not claim.
    recording(v);
});
invalid_case!(recording_with_transform, |v: &mut serde_json::Value| {
    let p = recording(v);
    p["source"] = "crates/goat2-parity/v1-runner/ParityMcpScenarios.integration.test.ts".into();
    p["transform"] = "edited".into();
});
#[test]
fn recording_naming_its_driver_loads() {
    let f = Fixture::new();
    f.edit(|v| {
        recording(v)["source"] =
            "crates/goat2-parity/v1-runner/ParityMcpScenarios.integration.test.ts".into();
    });
    LoadedScenario::load(&f.0).unwrap();
}

#[test]
fn empty_v1_refs_is_rejected() {
    let src = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scenarios/simple_turn");
    let dir = std::env::temp_dir().join(format!("parity-empty-refs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("transcripts")).unwrap();
    for e in std::fs::read_dir(src.join("transcripts")).unwrap() {
        let p = e.unwrap().path();
        std::fs::copy(&p, dir.join("transcripts").join(p.file_name().unwrap())).unwrap();
    }
    let mut v: serde_json::Value =
        serde_json::from_slice(&std::fs::read(src.join("scenario.json")).unwrap()).unwrap();
    v["v1Refs"] = serde_json::json!([]);
    std::fs::write(dir.join("scenario.json"), serde_json::to_vec(&v).unwrap()).unwrap();
    let err = goat2_parity::scenario::LoadedScenario::load(&dir).unwrap_err();
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(err.contains("v1Refs"), "{err}");
}

#[test]
fn input_creating_mcp_calls_declare_their_input_alias() {
    let mcp = |path: &str, call: &str| serde_json::json!({"do":"mcp","id":format!("m-{call}"),"caller":"t1","path":path,"args":{},"call":call,"wait":true});
    // A thread.send call names its input after the call id, so the expectation may use it.
    let f = Fixture::new();
    f.edit(|v| {
        v["steps"]
            .as_array_mut()
            .unwrap()
            .push(mcp("thread.send", "send9"));
        let mut accepted = v["expect"]["threads"]["t1"][0].clone();
        accepted["id"] = "e-send9".into();
        accepted["input"] = "send9".into();
        v["expect"]["threads"]["t1"]
            .as_array_mut()
            .unwrap()
            .push(accepted);
    });
    assert!(LoadedScenario::load(&f.0).is_ok());
    // A read-only path does not create an input, so the same alias is unknown.
    let f = Fixture::new();
    f.edit(|v| {
        v["steps"]
            .as_array_mut()
            .unwrap()
            .push(mcp("task.read", "read9"));
        let mut accepted = v["expect"]["threads"]["t1"][0].clone();
        accepted["id"] = "e-read9".into();
        accepted["input"] = "read9".into();
        v["expect"]["threads"]["t1"]
            .as_array_mut()
            .unwrap()
            .push(accepted);
    });
    f.fails();
    // A call id that collides with a send's input alias is rejected.
    let f = Fixture::new();
    f.edit(|v| {
        let input = v["steps"][0]["input"].as_str().unwrap().to_owned();
        v["steps"]
            .as_array_mut()
            .unwrap()
            .push(mcp("task.create", &input));
    });
    f.fails();
}

#[test]
fn unsupported_steps_are_worker_or_bot_starts_of_thread_scenarios_on_v1_only() {
    // side_chat_create_guards lists its worker and bot side chat starts for v1.
    let f = Fixture::of("side_chat_create_guards");
    LoadedScenario::load(&f.0).unwrap();
    // The reviewer's case: a user start v1 can drive, listed and with its expected event removed.
    let f = Fixture::of("side_chat_create_guards");
    f.edit(|v| {
        v["targets"]["v1"]["unsupportedSteps"]["start_side_of_missing"] = "hidden".into();
        v["targets"]["v1"]["expect"]["threads"]
            .as_object_mut()
            .unwrap()
            .remove("side_of_missing");
    });
    f.fails_with("unsupported step start_side_of_missing is not a worker or bot start");
    let f = Fixture::of("side_chat_create_guards");
    f.edit(|v| v["targets"]["v1"]["unsupportedSteps"]["archive_main"] = "hidden".into());
    f.fails_with("unsupported step archive_main is not a worker or bot start");
    let f = Fixture::of("side_chat_create_guards");
    f.edit(|v| v["targets"]["v1"]["unsupportedSteps"]["nope"] = "x".into());
    f.fails_with("unknown unsupported step nope");
    let f = Fixture::of("side_chat_create_guards");
    f.edit(|v| v["targets"]["v1"]["unsupportedSteps"]["start_bot_side"] = " ".into());
    f.fails_with("unsupported step start_bot_side needs a reason");
    let f = Fixture::of("side_chat_create_guards");
    f.edit(|v| {
        v["targets"]["goat2"]["unsupportedSteps"] = serde_json::json!({"start_bot_side": "x"})
    });
    f.fails_with("goat2: unsupportedSteps is read only by the v1 runner");
    // The replay and MCP drivers never read it, so a scenario with streams may not carry it.
    let f = Fixture::new();
    f.edit(|v| {
        let s = v["steps"][0]["id"].as_str().unwrap().to_owned();
        v["targets"]["v1"]["unsupportedSteps"] = serde_json::json!({ s: "no v1 command" });
    });
    f.fails_with("unsupportedSteps needs a scenario without streams");
    // An expectation may not hold a refusal of a step its runner skips.
    let refusal = |v: &mut serde_json::Value| {
        v["targets"]["v1"]["expect"]["threads"]["worker_side"] = serde_json::json!([
            {"id": "refused", "kind": "command.refused", "thread": "worker_side", "command": "start_worker_side", "code": "c"}
        ]);
    };
    let f = Fixture::of("side_chat_create_guards");
    f.edit(refusal);
    f.fails_with("v1: expectation names unsupported step start_worker_side");
    f.edit(|v| {
        v["targets"]["v1"]["unsupportedSteps"]
            .as_object_mut()
            .unwrap()
            .remove("start_worker_side");
    });
    LoadedScenario::load(&f.0).unwrap();
}

/// One edit of a scenario's JSON.
type Edit = Box<dyn Fn(&mut serde_json::Value)>;

/// restart_host host settings and thread.state expectations (auto_settle_at_host_start): each
/// loader rule refuses a scenario that breaks it, and the committed scenarios load.
#[test]
fn restart_host_settings_and_thread_states_are_checked() {
    const T: &str = "auto_settle_at_host_start";
    LoadedScenario::load(&Fixture::of(T).0).unwrap();
    LoadedScenario::load(&Fixture::of("auto_settle_at_host_start_held").0).unwrap();
    let quiet = "autoSettleAfterSecs: expected a positive whole number of seconds or \"off\"";
    let cases: Vec<(&str, Edit)> = vec![
        (
            quiet,
            Box::new(|v| v["steps"][2]["autoSettleAfterSecs"] = 0.into()),
        ),
        (
            quiet,
            Box::new(|v| v["steps"][2]["autoSettleAfterSecs"] = (-1).into()),
        ),
        (
            quiet,
            Box::new(|v| v["steps"][2]["autoSettleAfterSecs"] = 1.5.into()),
        ),
        (
            quiet,
            Box::new(|v| v["steps"][2]["autoSettleAfterSecs"] = "7d".into()),
        ),
        (
            quiet,
            Box::new(|v| v["steps"][2]["autoSettleAfterSecs"] = "1".into()),
        ),
        (
            "unknown variant `gentle`",
            Box::new(|v| v["steps"][2]["stop"] = "gentle".into()),
        ),
        (
            "restart1: pauseMs is longer than 60000",
            Box::new(|v| v["steps"][2]["pauseMs"] = 60_001.into()),
        ),
        (
            "unknown field env",
            Box::new(|v| v["steps"][2]["env"] = serde_json::json!({"X": "1"})),
        ),
        (
            "restart1: stop, pauseMs and autoSettleAfterSecs are GOAT 2 host settings the v1 runner does not apply",
            Box::new(|v| v["targets"]["v1"] = serde_json::json!({"status": "supported"})),
        ),
        (
            "e5: a settled thread has a settledAt, an unsettled one none",
            Box::new(|v| v["expect"]["threads"]["t1"][4]["settled"] = false.into()),
        ),
        (
            "e5: a settled thread has a settledAt, an unsettled one none",
            Box::new(|v| {
                v["expect"]["threads"]["t1"][4]
                    .as_object_mut()
                    .unwrap()
                    .remove("settledAt");
            }),
        ),
        (
            "e5: an expectation names its settledAt",
            Box::new(|v| v["expect"]["threads"]["t1"][4]["settledAt"] = "unknown".into()),
        ),
        (
            "invalid expected event e5",
            Box::new(|v| {
                v["expect"]["exhaustive"]
                    .as_array_mut()
                    .unwrap()
                    .retain(|k| k != "thread.state")
            }),
        ),
    ];
    for (want, change) in cases {
        let f = Fixture::of(T);
        f.edit(|v| change(v));
        f.fails_with(want);
    }
    // Host settings may stay on a scenario whose v1 target is not supported, and "off" is valid.
    let f = Fixture::of(T);
    f.edit(|v| v["steps"][2]["autoSettleAfterSecs"] = "off".into());
    LoadedScenario::load(&f.0).unwrap();
}

/// The terminal steps and terminal.refused expectations (terminal_frame_bounds): each loader rule
/// refuses a scenario that breaks it, and the committed scenario loads.
#[test]
fn terminal_steps_and_refusals_are_checked() {
    const T: &str = "terminal_frame_bounds";
    LoadedScenario::load(&Fixture::of(T).0).unwrap();
    let cases: Vec<(&str, Edit)> = vec![
        (
            "input_empty: thread main is not started by an earlier step",
            Box::new(|v| {
                let start = v["steps"].as_array_mut().unwrap().remove(0);
                v["steps"].as_array_mut().unwrap().push(start);
            }),
        ),
        (
            "input_empty: terminal must be a core id such as t1",
            Box::new(|v| v["steps"][1]["terminal"] = "main-shell".into()),
        ),
        (
            "input_empty: terminal must be a core id such as t1",
            Box::new(|v| v["steps"][1]["terminal"] = "t0".into()),
        ),
        (
            "input_over: repeat must be at least 1",
            Box::new(|v| v["steps"][2]["repeat"] = 0.into()),
        ),
        (
            "input_over: data is longer than 1048576 UTF-16 units",
            Box::new(|v| v["steps"][2]["repeat"] = 1_048_577.into()),
        ),
        (
            "input_not_text: malformed names unknown field cols",
            Box::new(|v| v["steps"][6]["malformed"] = serde_json::json!({"cols": "80"})),
        ),
        (
            "input_not_text: malformed data is a value the field can hold",
            Box::new(|v| v["steps"][6]["malformed"] = serde_json::json!({"data": "text"})),
        ),
        (
            "resize_cols_text: malformed cols is a value the field can hold",
            Box::new(|v| v["steps"][11]["malformed"] = serde_json::json!({"cols": 5})),
        ),
        // An integer outside u16 is a decode failure to GOAT 2 but a bound to v1.
        (
            "resize_cols_text: malformed cols is a value the field can hold",
            Box::new(|v| v["steps"][11]["malformed"] = serde_json::json!({"cols": 70000})),
        ),
        (
            "open_at_bound_missing_folder: cwd must be a relative path under the run's workspace",
            Box::new(|v| v["steps"][18]["cwd"] = "/tmp/elsewhere".into()),
        ),
        (
            "open_at_bound_missing_folder: cwd must be a relative path under the run's workspace",
            Box::new(|v| v["steps"][18]["cwd"] = "../outside".into()),
        ),
        (
            "unknown field cwd",
            Box::new(|v| v["steps"][1]["cwd"] = "x".into()),
        ),
        (
            "terminal steps go with start steps only, not archive_main",
            Box::new(|v| {
                v["steps"].as_array_mut().unwrap().push(
                    serde_json::json!({"do": "archive", "id": "archive_main", "thread": "main", "archived": true}),
                )
            }),
        ),
        (
            "f1: input_typo is not a terminal step",
            Box::new(|v| v["expect"]["threads"]["main"][0]["step"] = "input_typo".into()),
        ),
        (
            "f1: start_main is not a terminal step",
            Box::new(|v| v["expect"]["threads"]["main"][0]["step"] = "start_main".into()),
        ),
        (
            "f1: input_empty runs in thread main",
            Box::new(|v| {
                v["threads"]["other"] = serde_json::json!({"kind": "user"});
                let mut event = v["expect"]["threads"]["main"]
                    .as_array_mut()
                    .unwrap()
                    .remove(0);
                event["thread"] = "other".into();
                v["expect"]["threads"]["other"] = serde_json::json!([event]);
            }),
        ),
        (
            "f1: an expectation names its refusal",
            Box::new(|v| v["expect"]["threads"]["main"][0]["code"] = "other".into()),
        ),
        (
            "f1: terminal differs from the one input_empty names",
            Box::new(|v| v["expect"]["threads"]["main"][0]["terminal"] = "t2".into()),
        ),
        (
            "f18: terminal differs from the one open_at_bound_missing_folder names",
            Box::new(|v| v["expect"]["threads"]["main"][17]["terminal"] = "t1".into()),
        ),
    ];
    for (want, change) in cases {
        let f = Fixture::of(T);
        f.edit(|v| change(v));
        f.fails_with(want);
    }
    // A scenario with a recording cannot hold terminal steps (the v1 terminal driver has none).
    let f = Fixture::of(T);
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scenarios/simple_turn");
    fs::copy(
        src.join("transcripts/codex.ndjson"),
        f.0.join("transcripts/codex.ndjson"),
    )
    .unwrap();
    let simple: serde_json::Value =
        serde_json::from_slice(&fs::read(src.join("scenario.json")).unwrap()).unwrap();
    f.edit(|v| v["streams"] = simple["streams"].clone());
    f.fails_with("terminal steps need a scenario without streams");
}

/// An fx fixture copied to a scratch folder, its written-session source renamed to that folder.
fn fx_fixture() -> Fixture {
    let f = Fixture::of("fx_simple_turn");
    let own = format!(
        "crates/goat2-parity/scenarios/{}/transcripts/fx.ndjson",
        f.0.file_name().unwrap().to_string_lossy()
    );
    f.edit(|v| v["streams"]["fx"]["provenance"]["source"] = own.into());
    f
}
#[test]
fn a_written_acp_session_naming_itself_loads() {
    LoadedScenario::load(&fx_fixture().0).unwrap();
}
#[test]
fn a_written_session_must_name_itself() {
    Fixture::of("fx_simple_turn").fails_with("names itself");
}
#[test]
fn a_written_session_cannot_be_supported_on_v1() {
    let f = fx_fixture();
    f.edit(|v| v["targets"]["v1"] = serde_json::json!({"status": "supported"}));
    f.fails_with("v1 cannot be supported");
}
#[test]
fn a_written_session_cites_what_it_follows() {
    let f = fx_fixture();
    f.edit(|v| v["streams"]["fx"]["provenance"]["authored"]["follows"] = serde_json::json!([]));
    f.fails_with("cites what it follows");
}
#[test]
fn codex_sessions_are_never_written_by_hand() {
    // ACP, Claude and Pi sessions may be written for GOAT 2 (no recording of them exists); a Codex
    // session always comes from a v1 fixture or a recording.
    let f = Fixture::new();
    f.edit(|v| {
        v["streams"]["codex"]["provenance"]["authored"] =
            serde_json::json!({"date": "2026-12-10", "follows": ["x:1"], "reason": "r"});
    });
    f.fails_with("never written by hand");
}
#[test]
fn an_acp_stream_needs_acp_frames() {
    // simple_turn's codex recording declared as fx: its header names codex.app-server.
    let f = Fixture::new();
    f.edit(|v| v["streams"]["codex"]["engine"] = serde_json::json!({"acp": {"flavor": "fx"}}));
    f.fails_with("is not acp");
}
#[test]
fn acp_only_checks_are_refused_in_a_codex_recording() {
    // The fake codex never reads textContains/textExcludes, so it refuses a recording that has
    // them instead of skipping the check.
    let path = std::env::temp_dir().join(format!(
        "goat2-validate-codex-text-{}.ndjson",
        std::process::id()
    ));
    fs::write(
        &path,
        concat!(
            r#"{"type":"transcript_start","provider":"codex","protocol":"codex.app-server","version":"1","scenario":"s"}"#,
            "\n",
            r#"{"type":"expect_outbound","frame":{"id":1,"method":"turn/start"},"textExcludes":["search_tool"]}"#,
            "\n"
        ),
    )
    .unwrap();
    let refused = goat2_parity::fake_codex::claim_count(&path);
    let _ = fs::remove_file(&path);
    assert!(
        refused
            .as_ref()
            .is_err_and(|e| e.contains("ACP recording fields")),
        "{refused:?}"
    );
}
