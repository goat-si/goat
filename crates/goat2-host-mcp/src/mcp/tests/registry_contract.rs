//! Metadata contracts adapted from the pinned v1 agent-surface tests.
use super::*;
use std::collections::{HashMap, HashSet};

#[test]
fn screen_and_dispatcher_registry_spellings_match_contracts() {
    let mut screen_count = 0;
    let mut dispatch_count = 0;
    for record in registry() {
        let spellings = [record.get("path"), record.get("name")]
            .into_iter()
            .flatten()
            .chain(
                record
                    .get("aliases")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten(),
            );
        for spelling in spellings.filter_map(Value::as_str) {
            let Some(resolved) = entry(spelling) else {
                continue;
            };
            if resolved["path"] == "screen.run" {
                screen_count += 1;
                let direct = json!({"path":spelling});
                let nested = json!({"path":"surface.call", "args":direct});
                for input in [direct, nested] {
                    assert!(
                        goat2_contracts::is_screen_tool_call(Some("goat_call"), &input),
                        "{spelling}: {input}"
                    );
                }
            }
            if resolved["path"] == "surface.call" {
                dispatch_count += 1;
                let nested = json!({"path":spelling, "args":{"path":"html.render"}});
                assert_eq!(
                    goat2_contracts::goat_call_target(&nested),
                    json!({"path":"html.render"}),
                    "{spelling}"
                );
            }
        }
    }
    assert!(screen_count > 0 && dispatch_count > 0);
}

// Pinned independently from v1 permissionProfiles.ts, not the registry under test.
const CAPABILITIES: &[&str] = &[
    "threads.launch",
    "threads.remote",
    "worktree.create",
    "pr.open",
    "pr.merge",
    "hub.manage",
    "cloud.launch",
    "boat.start",
    "settings.write",
    "goals.apply",
    "providers.manage",
    "workspace.write",
    "terminal.operate",
];

/// Keyed writes whose v1 reconcile read is not yet registered in GOAT 2, owned by other lanes.
/// Like v1's grandfather lists, each entry must still be a gap (checked below), so it is
/// removed when its read lands.
/// Each entry: the keyed write, the v1 read it should reconcile through, and why it is missing.
const RECONCILE_GAPS: &[(&str, &str, &str)] = &[];

fn nonblank(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
}

fn validate(entries: &[Value]) -> Result<(), String> {
    let mut paths = HashMap::new();
    let mut names = HashSet::new();
    for e in entries {
        let path = e["path"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("missing path")?;
        let name = e["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("missing name")?;
        if paths.insert(path, e).is_some() {
            return Err(format!("duplicate path: {path}"));
        }
        if !names.insert(name) {
            return Err(format!("duplicate name: {name}"));
        }
    }
    let core: HashSet<_> = entries
        .iter()
        .filter(|e| e["listing"] == "core")
        .map(|e| e["path"].as_str().unwrap())
        .collect();
    if core != HashSet::from(["surface.describe", "surface.call"]) {
        return Err("wrong core entries".into());
    }
    for e in entries {
        let path = e["path"].as_str().unwrap();
        let description = e["description"]
            .as_str()
            .ok_or_else(|| format!("{path}: description missing"))?;
        if description.encode_utf16().count() > 400 {
            return Err(format!("{path}: description budget"));
        }
        if signature(e).len() > 1500 {
            return Err(format!("{path}: signature budget"));
        }
        if let Some(signatures) = e.get("signatures") {
            let signatures = signatures
                .as_array()
                .ok_or_else(|| format!("{path}: invalid signatures"))?;
            // v1 listedDescription includes a newline and this legend before its signatures.
            let mut added =
                "\nCommon paths (:key? optional, [] list, {} object, a|b values, ... more keys):"
                    .len();
            for line in signatures {
                added += 1 + line
                    .as_str()
                    .ok_or_else(|| format!("{path}: invalid signature"))?
                    .len();
            }
            if added > 1500 {
                return Err(format!("{path}: listed signatures budget"));
            }
        }
        if let Some(canonical) = e.get("canonicalPath") {
            let target = canonical
                .as_str()
                .and_then(|p| paths.get(p))
                .ok_or_else(|| format!("{path}: missing canonical path"))?;
            if target.get("canonicalPath").is_some() {
                return Err(format!("{path}: canonical target is an alias"));
            }
        }
        if let Some(operation) = e.get("operation") {
            // Kinds are v1's OperationKind plus the two producers in the P5-M plan.
            if !matches!(
                operation.as_str(),
                Some(
                    "task"
                        | "ssh_setup"
                        | "provider_sync"
                        | "handoff"
                        | "project_clone"
                        | "worktree_cleanup"
                )
            ) || paths
                .get("operation.read")
                .is_none_or(|read| read["effect"] != "read")
            {
                return Err(format!("{path}: operation has no read path"));
            }
        }
        let effect = e["effect"]
            .as_str()
            .ok_or_else(|| format!("{path}: missing effect"))?;
        if !["read", "write", "destructive"].contains(&effect) {
            return Err(format!("{path}: invalid effect"));
        }
        let capability = e.get("capability");
        let reason = e.get("capabilityReason");
        if effect == "read" {
            if capability.is_some()
                || reason.is_some()
                || e.get("idempotency").is_some()
                || e.get("idempotencyReason").is_some()
                || e.get("keyRequired").is_some()
                || e.get("reconcile").is_some()
                || e.get("keyIgnoredWith").is_some()
            {
                return Err(format!("{path}: read has write metadata"));
            }
            continue;
        }
        match capability.and_then(Value::as_str) {
            Some("none") if nonblank(reason) => (),
            Some(cap) if CAPABILITIES.contains(&cap) && reason.is_none() => (),
            _ => return Err(format!("{path}: invalid capability")),
        }
        let mode = e.get("idempotency").and_then(Value::as_str);
        if e.get("keyIgnoredWith").is_some() && mode != Some("domain") {
            return Err(format!("{path}: keyIgnoredWith requires domain"));
        }
        if let Some(required) = e.get("keyRequired")
            && (required != &json!(true) || !matches!(mode, Some("key" | "domain")))
        {
            return Err(format!("{path}: invalid keyRequired"));
        }
        // This checks the published schema; a future route's admission gate must also
        // enforce the key before any effect, because metadata does not enforce runtime behavior.
        if e["keyRequired"] == true
            && (e["inputSchema"]["properties"]["clientRequestId"]["type"] != "string"
                || !e["inputSchema"]["required"]
                    .as_array()
                    .is_some_and(|required| required.contains(&json!("clientRequestId"))))
        {
            return Err(format!(
                "{path}: required clientRequestId must be a required string property"
            ));
        }
        match mode {
            Some("key") if e.get("reconcile").is_none() && reconcile_gap(path) => {
                if e.get("idempotencyReason").is_some() {
                    return Err(format!("{path}: keyed write has reason"));
                }
            }
            Some("key") => {
                let reconcile = e["reconcile"]
                    .as_str()
                    .and_then(|p| paths.get(p))
                    .ok_or_else(|| format!("{path}: missing reconcile"))?;
                if reconcile["effect"] != "read"
                    || (e["hostRoutable"] == true && reconcile["hostRoutable"] != true)
                {
                    return Err(format!("{path}: reconcile is not a read on its host"));
                }
                if e.get("idempotencyReason").is_some() {
                    return Err(format!("{path}: keyed write has reason"));
                }
            }
            Some("domain") => {
                // These planned producers name their durable stores in the phase plan. Unlike
                // ToolAdmission, a domain-owned reconciliation read observes current state.
                let store = match path {
                    "thread.fork" => Some("fork"),
                    "thread.merge_back" => Some("merge_back"),
                    "handoff.create" => Some("card"),
                    "operation.cancel" => Some("operation_cancel"),
                    "project.delete"
                    | "worktree.remove"
                    | "thread.delete"
                    | "thread.delete_finished" => Some("approval"),
                    // C5-36: the calling thread's uploads.json keeps each key and its answer.
                    "attachment.prepare_upload" => Some("upload record"),
                    "origin.report" => Some("origin_report"),
                    "bot.propose" => Some("proposal store"),
                    // GOAT Artifacts P1-B: the store's request ledger commits each key with its write.
                    "artifact.create" | "artifact.update" | "artifact.delete"
                    | "artifact.promote" => Some("artifact request ledger"),
                    // Thread boards: the board journal keeps each caller's key with its event.
                    "board.post" => Some("board journal"),
                    _ => None,
                };
                let reason = e
                    .get("idempotencyReason")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let reconcile = e
                    .get("reconcile")
                    .and_then(Value::as_str)
                    .and_then(|p| paths.get(p));
                // Handoff's v1 card identity and origin.report have an optional key and no
                // reconcile read.
                let optional_domain = matches!(path, "handoff.create" | "origin.report");
                if store.is_none_or(|name| !reason.contains(name))
                    || if optional_domain {
                        e.get("keyRequired").is_some() || e.get("reconcile").is_some()
                    } else {
                        e["keyRequired"] != true
                            || reconcile.is_none_or(|read| read["effect"] != "read")
                    }
                {
                    return Err(format!("{path}: invalid domain declaration"));
                }
            }
            None => {
                if !nonblank(e.get("idempotencyReason")) || e.get("reconcile").is_some() {
                    return Err(format!("{path}: missing idempotency reason"));
                }
            }
            _ => return Err(format!("{path}: invalid idempotency")),
        }
        // Part 1 kept these optional-key/repeat-current-state paths; additions must require a key.
        match path {
            "thread.start" | "thread.send" | "request.ask" | "thread.launch" | "task.create"
                if mode == Some("key") && e.get("keyRequired").is_none() => {}
            // GOAT 1 parity schedule writes accept an optional clientRequestId (reconcile via schedule.list).
            "schedule.create" | "schedule.update" | "schedule.run"
                if mode == Some("key") && e.get("keyRequired").is_none() => {}
            // GOAT 1 parity schedule.delete is idempotent by state (no key).
            "schedule.delete" | "bot.cancel_wait" if mode.is_none() => {}
            "surface.call" | "thread.stop" | "thread.report_result" | "user.send"
                if mode.is_none() => {}
            // Optional-key writes from lanes outside P5-M; the required-key rule applies to the
            // Part 5 coding entries this lane adds.
            "html.render"
            | "bot.notes_change"
            | "bot.wait_until"
            | "decision.request"
            | "pull_request.link"
            | "pull_request.watch"
            | "review_findings.record"
            | "computer_use.request"
            | "computer_use.update"
            | "device.open"
            | "queue.edit"
            | "queue.reorder"
            | "ssh.thread_launch"
            | "mailbox.send"
                if mode == Some("key") && e.get("keyRequired").is_none() => {}
            "handoff.create" | "origin.report"
                if mode == Some("domain") && e.get("keyRequired").is_none() => {}
            "handoff.withdraw"
            | "decision.answer"
            | "pending_request.respond"
            | "decision.escalate"
            | "task.cancel"
            | "thread.unwatch"
            | "pull_request.unwatch"
            | "queue.cancel"
            | "queue.resume"
            | "device.close"
            | "mailbox.register"
            | "mailbox.close"
                if mode.is_none() => {}
            // v1 declares discard idempotent by state (entries/attachment.ts:42-43 @916b5ccc1b2):
            // a repeat finds the upload discarded and changes nothing.
            "attachment.discard" if mode.is_none() => {}
            // A screen cell may contain input: it is never replayed from a key (P3-S, v1 parity).
            "screen.run" if mode.is_none() => {}
            // Board membership, receipts and the plan are idempotent by state (a repeat join returns
            // the membership, receipts only move forward, the plan is a compare-and-swap on its
            // revision); their contract inputs deny unknown fields, so they carry no key.
            // board.wait replaces the member's one parked waiter.
            "board.ack" | "board.channel" | "board.join" | "board.leave" | "board.plan.update"
            | "board.wait"
                if mode.is_none() => {}
            // Each field sets a state, so a repeat changes nothing more. A repeated pause ends the few
            // seconds later that it was asked.
            "bot.proactive_update" if mode.is_none() => {}
            // Universal Code Mode cells replay inner steps via lineageId journal (D-2026-12-01-R).
            "code.run" if mode.is_none() => {}
            _ if matches!(mode, Some("key" | "domain")) && e["keyRequired"] == true => (),
            _ => {
                return Err(format!(
                    "{path}: new write needs a required key and reconcile"
                ));
            }
        }
    }
    Ok(())
}

fn reconcile_gap(path: &str) -> bool {
    RECONCILE_GAPS.iter().any(|(gap, _, _)| *gap == path)
}

#[test]
fn current_registry_satisfies_metadata_contracts() {
    validate(registry()).unwrap();
}

#[test]
fn reconcile_gaps_are_still_gaps() {
    for (path, read, why) in RECONCILE_GAPS {
        let e = registry()
            .iter()
            .find(|e| e["path"] == *path)
            .unwrap_or_else(|| panic!("stale gap {path}: entry removed"));
        assert_eq!(e["idempotency"], "key", "stale gap {path}: {why}");
        assert!(
            e.get("reconcile").is_none(),
            "stale gap {path}: it has a reconcile read now; drop it from RECONCILE_GAPS"
        );
        assert!(
            registry().iter().all(|other| other["path"] != *read),
            "stale gap {path}: {read} is registered now; set it as {path}'s reconcile and drop the gap"
        );
    }
}

#[test]
fn grouped_sources_flatten_in_order_and_change_the_version() {
    use catalog::Source;
    let base = [Source {
        name: "a",
        json: "[]",
    }];
    let grouped = [
        Source {
            name: "a",
            json: "[]",
        },
        Source {
            name: "b",
            json: "[{\"path\":\"x\",\"name\":\"n\"}]",
        },
    ];
    let changed_name = [Source {
        name: "b",
        json: "[]",
    }];
    let changed_bytes = [Source {
        name: "a",
        json: "[ ]",
    }];
    assert_eq!(catalog::fingerprint(&base), "2929737d");
    assert_ne!(catalog::fingerprint(&base), catalog::fingerprint(&grouped));
    assert_ne!(
        catalog::fingerprint(&base),
        catalog::fingerprint(&changed_name)
    );
    assert_ne!(
        catalog::fingerprint(&base),
        catalog::fingerprint(&changed_bytes)
    );
    assert_eq!(version(), catalog::fingerprint(catalog::SOURCES));
    let ordered = [
        Source {
            name: "first",
            json: "[{\"path\":\"one\"}]",
        },
        Source {
            name: "second",
            json: "[{\"path\":\"two\"}]",
        },
    ];
    let entries = catalog::load(&ordered).unwrap();
    assert_eq!(
        entries
            .iter()
            .map(|e| e["path"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["one", "two"]
    );
    let reversed = [
        Source {
            name: "second",
            json: "[{\"path\":\"two\"}]",
        },
        Source {
            name: "first",
            json: "[{\"path\":\"one\"}]",
        },
    ];
    assert_ne!(
        catalog::fingerprint(&ordered),
        catalog::fingerprint(&reversed)
    );
}

#[test]
fn loader_rejects_duplicate_sources_paths_names_and_non_arrays() {
    use catalog::Source;
    let a = || Source {
        name: "a",
        json: "[{\"path\":\"x\",\"name\":\"n\"}]",
    };
    for second in [
        Source {
            name: "a",
            json: "[]",
        },
        Source {
            name: "b",
            json: "[{\"path\":\"x\",\"name\":\"other\"}]",
        },
        Source {
            name: "b",
            json: "[{\"path\":\"y\",\"name\":\"n\"}]",
        },
        Source {
            name: "b",
            json: "{}",
        },
        Source {
            name: "b",
            json: "[",
        },
    ] {
        assert!(catalog::load(&[a(), second]).is_err());
    }
}

#[test]
fn listing_uses_metadata_even_when_noncore_is_first() {
    let mut entries = registry().clone();
    entries.rotate_left(2);
    let names: Vec<_> = listed_tools(&entries, goat2_contracts::AgentToolListing::Core, |_| false)
        .into_iter()
        .map(|tool| tool.name.to_string())
        .collect();
    assert_eq!(names, ["goat_describe", "goat_call"]);
}

#[test]
fn descriptions_count_utf16_and_guides_do_not_extend_budget() {
    let mut entries = registry().clone();
    entries[0]["description"] = json!("😀".repeat(200));
    assert!(validate(&entries).is_ok());
    entries[0]["description"] = json!("😀".repeat(201));
    entries[0]["guide"] = json!("Longer guidance");
    assert_eq!(
        entries[0]["description"].as_str().unwrap().chars().count(),
        201
    );
    assert!(
        validate(&entries)
            .unwrap_err()
            .contains("description budget")
    );
}

#[test]
fn invalid_contract_metadata_is_rejected() {
    let original = registry().clone();
    let check = |entries: Vec<Value>, message: &str| {
        let err = validate(&entries).unwrap_err();
        assert!(err.contains(message), "{err}");
    };
    let mut e = original.clone();
    e[1]["name"] = e[0]["name"].clone();
    check(e, "duplicate name");
    let mut e = original.clone();
    e[1]["path"] = e[0]["path"].clone();
    check(e, "duplicate path");
    let mut e = original.clone();
    e[2]["canonicalPath"] = json!("missing.path");
    check(e, "missing canonical");
    let mut e = original.clone();
    e[2]["reconcile"] = json!("thread.send");
    check(e, "reconcile is not a read");
    let mut e = original.clone();
    e[2]["reconcile"] = json!("missing.path");
    check(e, "missing reconcile");
    let mut e = original.clone();
    e[2]["operation"] = json!("project_clone");
    e.retain(|entry| entry["path"] != "operation.read");
    check(e, "operation has no read path");
    let mut e = original.clone();
    e[2]["capability"] = json!("made.up");
    check(e, "invalid capability");
    let mut e = original.clone();
    e[0]["capability"] = json!("threads.launch");
    check(e, "read has write metadata");
    let mut e = original.clone();
    e[1]["capabilityReason"] = json!("  ");
    check(e, "invalid capability");
    let mut e = original.clone();
    e[2]["keyIgnoredWith"] = json!(["host"]);
    check(e, "keyIgnoredWith requires domain");
    let mut e = original.clone();
    e[2]["idempotency"] = json!("domain");
    e[2]["idempotencyReason"] = json!("domain store");
    check(e, "invalid domain declaration");
    let mut e = original.clone();
    e[2]["inputSchema"]["properties"]["é".repeat(800)] = json!({"type":"string"});
    check(e, "signature budget");
    let mut e = original.clone();
    e[1]["signatures"] = json!(["é".repeat(750)]);
    check(e, "listed signatures budget");
    let mut e = original.clone();
    e[2]["path"] = json!("new.write");
    check(e, "new write needs a required key");
    let mut e = original.clone();
    e[2]["listing"] = json!("core");
    check(e, "wrong core entries");
}

#[test]
fn named_domain_store_requires_its_own_key_and_reconcile_read() {
    let mut entries = registry().clone();
    assert!(validate(&entries).is_ok());
    let index = entries
        .iter()
        .position(|e| e["path"] == "operation.cancel")
        .unwrap();
    entries[index]["operation"] = json!("unknown_kind");
    assert!(
        validate(&entries)
            .unwrap_err()
            .contains("operation has no read path")
    );
    entries[index].as_object_mut().unwrap().remove("operation");
    entries[index]["idempotencyReason"] = json!("An unnamed store");
    assert!(
        validate(&entries)
            .unwrap_err()
            .contains("invalid domain declaration")
    );
}

#[test]
fn new_workspace_write_requires_a_key_and_a_registered_read() {
    let mut entries = registry().clone();
    entries.retain(|e| e["path"] != "workspace.write");
    let mut write = entries
        .iter()
        .find(|e| e["path"] == "thread.start")
        .unwrap()
        .clone();
    write["path"] = json!("workspace.write");
    write["name"] = json!("goat_workspace_write");
    write["capability"] = json!("workspace.write");
    entries.push(write);
    assert!(
        validate(&entries)
            .unwrap_err()
            .contains("new write needs a required key")
    );
    let index = entries.len() - 1;
    entries[index]["keyRequired"] = json!(true);
    assert!(
        validate(&entries)
            .unwrap_err()
            .contains("required clientRequestId")
    );
    entries[index]["inputSchema"]["required"]
        .as_array_mut()
        .unwrap()
        .push(json!("clientRequestId"));
    entries[index]["inputSchema"]["properties"]
        .as_object_mut()
        .unwrap()
        .remove("clientRequestId");
    assert!(
        validate(&entries)
            .unwrap_err()
            .contains("required clientRequestId")
    );
    entries[index]["inputSchema"]["properties"]["clientRequestId"] = json!({"type":"integer"});
    assert!(
        validate(&entries)
            .unwrap_err()
            .contains("required clientRequestId")
    );
    entries[index]["inputSchema"]["properties"]["clientRequestId"] = json!({"type":"string"});
    assert!(validate(&entries).is_ok());
    entries[index]["reconcile"] = json!("missing.read");
    assert!(
        validate(&entries)
            .unwrap_err()
            .contains("missing reconcile")
    );
}

#[test]
fn loader_rejects_cross_namespace_collisions_in_both_orders() {
    use catalog::Source;
    let first = || Source {
        name: "first",
        json: r#"[{"path":"path-a","name":"name-a"}]"#,
    };
    for second_json in [
        r#"[{"path":"name-a","name":"name-b"}]"#,
        r#"[{"path":"path-b","name":"path-a"}]"#,
    ] {
        let second = || Source {
            name: "second",
            json: second_json,
        };
        assert!(catalog::load(&[first(), second()]).is_err());
        assert!(catalog::load(&[second(), first()]).is_err());
    }
}

#[test]
fn generated_call_description_uses_registered_common_paths_within_budget() {
    let common_paths = [
        "thread.read",
        "thread.send",
        "thread.status",
        "thread.list",
        "thread.search",
        "thread.wait",
        "thread.launch",
        "thread.interrupt",
        "thread.report_result",
        "task.create",
        "task.read",
        "task.cancel",
        "origin.report",
        "pull_request.link",
        "pull_request.list",
        "host.status",
        "provider.list",
        "schedule.create",
        "decision.request",
        "handoff.create",
        "media.generate_image",
        "media.edit_image",
    ];
    assert_eq!(CORE_SIGNATURE_PATHS, common_paths);
    let expected = core_signatures(registry());
    let tool = listed_tools(registry(), goat2_contracts::AgentToolListing::Core, |_| {
        false
    })
    .into_iter()
    .find(|t| t.name == "goat_call")
    .unwrap();
    let description = tool.description.as_deref().unwrap();
    let added = description.split_once("\nCommon paths: ").unwrap().1;
    assert_eq!(added, expected.join(" "));
    assert!(format!("\nCommon paths: {added}").encode_utf16().count() <= 1500);
}

#[test]
fn loader_rejects_generated_and_alias_collisions() {
    use catalog::Source;
    for second in [
        r#"[{"path":"other","name":"goat_x_y"}]"#,
        r#"[{"path":"other","name":"other-name","aliases":["goat_x_y"]}]"#,
        r#"[{"path":"other","name":"other-name","aliases":["legacy"]}]"#,
    ] {
        let a = || Source {
            name: "a",
            json: r#"[{"path":"x.y","name":"n","aliases":["legacy"]}]"#,
        };
        let b = || Source {
            name: "b",
            json: second,
        };
        assert!(catalog::load(&[a(), b()]).is_err());
        assert!(catalog::load(&[b(), a()]).is_err());
    }
}

#[test]
fn docs_and_environment_read_entries_are_registered_as_read_tools() {
    for (path, tool_name) in [
        ("docs.search", "goat_docs_search"),
        ("docs.read", "goat_docs_read"),
        ("environment.read", "goat_environment_read"),
    ] {
        let e = entry(path).unwrap_or_else(|| panic!("missing registry entry {path}"));
        assert_eq!(e["path"], path);
        assert_eq!(e["name"], tool_name);
        assert_eq!(e["effect"], "read");
        assert_eq!(e["requires"], "either");
        assert_eq!(e["inputSchema"]["additionalProperties"], false);
        assert_eq!(entry(tool_name).unwrap()["path"], path);
    }

    let search = entry("docs.search").unwrap();
    assert!(search["inputSchema"]["properties"]["cursor"].is_object());

    let read = entry("docs.read").unwrap();
    assert_eq!(read["inputSchema"]["required"], json!([]));
    for prop in ["path", "page", "section", "cursor"] {
        assert!(
            read["inputSchema"]["properties"][prop].is_object(),
            "docs.read missing property {prop}"
        );
    }
}

#[test]
fn engine_allowlists_match_live_mcp_catalog_parity() {
    use goat2_engine_acp::agents::antigravity_goat_tools::{GOAT_MCP_TOOL_NAMES, is_goat_mcp_tool};
    use goat2_engine_claude::items::{GOAT_READ_ONLY_TARGETS, is_read_only_goat_target};
    use goat2_engine_sdk::pi::PI_GOAT_MCP_EXTENSION_SOURCE;

    // 1. Verify Antigravity, Claude, and Pi allowlists are strictly sorted and unique.
    for pair in GOAT_MCP_TOOL_NAMES.windows(2) {
        assert!(
            pair[0] < pair[1],
            "Antigravity GOAT_MCP_TOOL_NAMES not strictly sorted: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for pair in GOAT_READ_ONLY_TARGETS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "Claude GOAT_READ_ONLY_TARGETS not strictly sorted: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }

    let pi_prefix = "const GOAT_CALL_READ_TARGETS = new Set(";
    let pi_line = PI_GOAT_MCP_EXTENSION_SOURCE
        .lines()
        .find(|line| line.starts_with(pi_prefix))
        .expect("Pi extension must declare GOAT_CALL_READ_TARGETS");
    let pi_json = pi_line
        .strip_prefix(pi_prefix)
        .and_then(|rest| rest.strip_suffix(");"))
        .expect("Pi GOAT_CALL_READ_TARGETS must end with ');'");
    let pi_read_targets: Vec<String> =
        serde_json::from_str(pi_json).expect("Pi GOAT_CALL_READ_TARGETS must be valid JSON array");
    for pair in pi_read_targets.windows(2) {
        assert!(
            pair[0] < pair[1],
            "Pi GOAT_CALL_READ_TARGETS not strictly sorted: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }

    let claude_set: HashSet<&str> = GOAT_READ_ONLY_TARGETS.iter().copied().collect();
    let pi_set: HashSet<&str> = pi_read_targets.iter().map(String::as_str).collect();
    assert_eq!(
        claude_set, pi_set,
        "Claude GOAT_READ_ONLY_TARGETS and Pi GOAT_CALL_READ_TARGETS must stay identical"
    );

    // 2. Verify 100% parity against every entry in the live MCP catalog (registry.json + catalog/*.json).
    let entries = registry();
    assert!(
        entries.len() >= 143,
        "expected full live MCP catalog (>= 143 entries), got {}",
        entries.len()
    );

    let mut missing_antigravity = Vec::new();
    let mut missing_claude_ro = Vec::new();
    let mut missing_pi_ro = Vec::new();
    let mut leaked_claude_mutating = Vec::new();
    let mut leaked_pi_mutating = Vec::new();
    let mut read_count = 0usize;
    let mut mutating_count = 0usize;

    for record in entries {
        let path = record["path"]
            .as_str()
            .expect("catalog entry must have string path");
        let name = record["name"]
            .as_str()
            .expect("catalog entry must have string name");
        let effect = record["effect"]
            .as_str()
            .expect("catalog entry must have string effect");
        let goat_path = format!("goat_{}", path.replace('.', "_"));
        let aliases: Vec<&str> = record
            .get("aliases")
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();

        // Antigravity MCP tool inventory: name, goat_<path>, and every MCP tool alias.
        let mut antigravity_names = vec![name.to_owned(), goat_path.clone()];
        for alias in &aliases {
            if alias.contains('.') {
                antigravity_names.push(format!("goat_{}", alias.replace('.', "_")));
            } else {
                antigravity_names.push((*alias).to_owned());
            }
        }
        antigravity_names.sort();
        antigravity_names.dedup();
        for tool_name in antigravity_names {
            if !is_goat_mcp_tool(&tool_name) {
                missing_antigravity.push(format!("{path} -> {tool_name}"));
            }
        }

        // Claude & Pi read-only allowlists: every spelling of effect=="read" must be present,
        // and no spelling of write/destructive entries may ever appear.
        let mut all_spellings = vec![path.to_owned(), name.to_owned(), goat_path];
        all_spellings.extend(aliases.iter().map(|alias| (*alias).to_owned()));
        all_spellings.sort();
        all_spellings.dedup();

        if effect == "read" {
            read_count += 1;
            for spelling in all_spellings {
                if !is_read_only_goat_target(&spelling) {
                    missing_claude_ro.push(format!("{path} -> {spelling}"));
                }
                if !pi_set.contains(spelling.as_str()) {
                    missing_pi_ro.push(format!("{path} -> {spelling}"));
                }
            }
        } else {
            mutating_count += 1;
            for spelling in all_spellings {
                if is_read_only_goat_target(&spelling) {
                    leaked_claude_mutating.push(format!("{path} ({effect}) -> {spelling}"));
                }
                if pi_set.contains(spelling.as_str()) {
                    leaked_pi_mutating.push(format!("{path} ({effect}) -> {spelling}"));
                }
            }
        }
    }

    assert!(
        missing_antigravity.is_empty(),
        "Antigravity GOAT_MCP_TOOL_NAMES missing catalog tools ({}/{} entries): {:?}",
        missing_antigravity.len(),
        entries.len(),
        missing_antigravity
    );
    assert!(
        missing_claude_ro.is_empty(),
        "Claude GOAT_READ_ONLY_TARGETS missing read-only catalog targets: {:?}",
        missing_claude_ro
    );
    assert!(
        missing_pi_ro.is_empty(),
        "Pi GOAT_CALL_READ_TARGETS missing read-only catalog targets: {:?}",
        missing_pi_ro
    );
    assert!(
        leaked_claude_mutating.is_empty(),
        "Claude GOAT_READ_ONLY_TARGETS leaked mutating catalog targets: {:?}",
        leaked_claude_mutating
    );
    assert!(
        leaked_pi_mutating.is_empty(),
        "Pi GOAT_CALL_READ_TARGETS leaked mutating catalog targets: {:?}",
        leaked_pi_mutating
    );
    assert!(read_count > 0 && mutating_count > 0);

    // Explicit regression assertions for the 5 machine.* tools added in fleet cordon/drain/placement.
    for tool in [
        "goat_machine_cordon",
        "goat_machine_uncordon",
        "goat_machine_drain",
        "goat_machine_complete_drain",
        "goat_machine_placement",
    ] {
        assert!(
            is_goat_mcp_tool(tool),
            "Antigravity missing machine tool {tool}"
        );
    }
    for ro in ["machine.placement", "goat_machine_placement"] {
        assert!(is_read_only_goat_target(ro), "Claude missing {ro}");
        assert!(pi_set.contains(ro), "Pi missing {ro}");
    }
    for mutating in [
        "machine.cordon",
        "goat_machine_cordon",
        "machine.uncordon",
        "goat_machine_uncordon",
        "machine.drain",
        "goat_machine_drain",
        "machine.complete_drain",
        "goat_machine_complete_drain",
    ] {
        assert!(
            !is_read_only_goat_target(mutating),
            "Claude must exclude mutating {mutating}"
        );
        assert!(
            !pi_set.contains(mutating),
            "Pi must exclude mutating {mutating}"
        );
    }
}

/// GOAT 1 #3773: Gemini (Antigravity and other ACP agents) rejects the whole request when any
/// declared tool's parameter schema has an `enum` that is empty or holds a value that is not a
/// non-empty string (`...properties[includeRefusedReverts].enum[0]: cannot be empty` from a
/// boolean literal). Every registry entry GOAT declares as an MCP tool (`list_tools`: the core
/// pair, screen.run, code.run) must pass; the rest reach agents only as goat_describe text.
#[test]
fn declared_tool_schemas_have_only_nonempty_string_enums() {
    fn bad_enums(value: &Value, at: &str, bad: &mut Vec<String>) {
        match value {
            Value::Object(map) => {
                if let Some(values) = map.get("enum") {
                    let ok = values.as_array().is_some_and(|values| {
                        !values.is_empty()
                            && values
                                .iter()
                                .all(|v| v.as_str().is_some_and(|s| !s.is_empty()))
                    });
                    if !ok {
                        bad.push(format!("{at}: enum {values}"));
                    }
                }
                for (key, child) in map {
                    bad_enums(child, &format!("{at}/{key}"), bad);
                }
            }
            Value::Array(items) => {
                for (i, child) in items.iter().enumerate() {
                    bad_enums(child, &format!("{at}[{i}]"), bad);
                }
            }
            _ => {}
        }
    }
    let mut sample = Vec::new();
    bad_enums(
        &json!({"properties": {"a": {"enum": [true]}, "b": {"enum": []}, "c": {"enum": ["x", null]}, "d": {"enum": ["x"]}}}),
        "sample",
        &mut sample,
    );
    assert_eq!(sample.len(), 3, "{sample:?}");

    let mut declared = Vec::new();
    let mut bad = Vec::new();
    for e in registry() {
        if matches!(e["listing"].as_str(), Some("core" | "screen" | "code_mode")) {
            let path = e["path"].as_str().unwrap_or("?");
            declared.push(path);
            bad_enums(&e["inputSchema"], path, &mut bad);
        }
    }
    for path in ["surface.describe", "surface.call", "screen.run", "code.run"] {
        assert!(
            declared.contains(&path),
            "{path} not declared: {declared:?}"
        );
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// The bridge leaves a tool with an impossible schema out of a list, so no tool of GOAT may have one.
#[test]
fn no_tool_of_goat_is_quarantined() {
    let mut list = json!({"tools": registry()});
    let out = goat2_acp_mcp_bridge::tool_catalog::quarantine_malformed(&mut list);
    assert!(out.is_empty(), "{out:?}");
}

/// The listed goat_screen_run / goat_run schemas (`listed_contract_schema`) accept and reject
/// exactly what the full generated contract schemas do, nested limits and the title rules included.
#[test]
fn listed_contract_schemas_accept_what_the_full_schemas_accept() {
    let long = "x".repeat(81);
    let shared_cases = [
        (json!({"code": "return 1"}), true),
        (
            json!({"code": "return 1", "reset": true, "title": "Read the page"}),
            true,
        ),
        (
            json!({"code": "return 1", "limits": {"cellWallMs": 1000, "callsPerCell": 4}}),
            true,
        ),
        (json!({}), false),
        (json!({"code": ""}), false),
        (json!({"code": "x", "extra": 1}), false),
        (json!({"code": "x", "reset": null}), false),
        (json!({"code": "x", "limits": {"cellWallMs": 0}}), false),
        (json!({"code": "x", "limits": {"cellWallMs": 1.5}}), false),
        (json!({"code": "x", "limits": {"unknown": 1}}), false),
        (json!({"code": "x", "title": "two\nlines"}), false),
        (json!({"code": "x", "title": "   "}), false),
        (json!({"code": "x", "title": long}), false),
    ];
    let screen_wall_cases = [
        (json!({"code": "x", "limits": {"cellWallMs": 30001}}), true),
        (json!({"code": "x", "limits": {"cellWallMs": 120000}}), true),
        (
            json!({"code": "x", "limits": {"cellWallMs": 120001}}),
            false,
        ),
    ];
    let code_wall_cases = [
        (json!({"code": "x", "limits": {"cellWallMs": 30000}}), true),
        (json!({"code": "x", "limits": {"cellWallMs": 30001}}), false),
    ];
    for (path, full, extra_cases) in [
        (
            "screen.run",
            goat2_contracts::codegen::schema_value::<goat2_contracts::ScreenRunRequest>(),
            screen_wall_cases.as_slice(),
        ),
        (
            "code.run",
            goat2_contracts::codegen::schema_value::<goat2_contracts::CodeRunRequest>(),
            code_wall_cases.as_slice(),
        ),
    ] {
        let listed = &registry().iter().find(|e| e["path"] == path).unwrap()["inputSchema"];
        assert_eq!(
            listed,
            &goat2_host_mcp_catalog::listed_contract_schema(full.clone())
        );
        for key in ["$schema", "$defs", "title"] {
            assert!(listed.get(key).is_none(), "{path} lists {key}");
        }
        assert!(
            !listed.to_string().contains("\"format\""),
            "{path} lists format"
        );
        let full_validator = jsonschema::validator_for(&full).unwrap();
        let listed_validator = jsonschema::validator_for(listed).unwrap();
        for (args, valid) in shared_cases.iter().chain(extra_cases.iter()) {
            assert_eq!(
                full_validator.is_valid(args),
                *valid,
                "{path} full schema on {args}"
            );
            assert_eq!(
                listed_validator.is_valid(args),
                *valid,
                "{path} listed schema on {args}"
            );
        }
    }
}
