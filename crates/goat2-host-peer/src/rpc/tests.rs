//! Peer RPC wire and behavior tests.
use super::*;
use crate::rpc::body::envelope_device;

/// An older machine refuses the whole frame for a field it does not know; any other refusal stays its own.
#[test]
fn only_a_bad_frame_reads_as_an_outdated_machine() {
    let machine = |name: &str| goat2_contracts::MachineRef {
        node_id: "node-b".into(),
        name: name.into(),
    };
    let refused = |reason: &str| PeerRpcError {
        code: ErrorCode::InvalidRequest,
        reason: reason.into(),
        message: "unknown field".into(),
        retryable: false,
    };
    let named =
        |name| outdated_if_bad_frame(&refused("bad_frame"), &machine(name), "detach its threads");
    let error = named("box-b").unwrap();
    assert_eq!(error.reason, "remote_outdated");
    assert_eq!(
        error.message,
        "Update GOAT 2 on box-b to detach its threads"
    );
    assert!(named(" ").unwrap().message.contains("node-b"));
    let other = refused("invalid_params");
    assert!(outdated_if_bad_frame(&other, &machine("box-b"), "detach its threads").is_none());
}

/// C4: `brainFence` rides on the request envelope only when set (an older peer decodes it with
/// `deny_unknown_fields`, so it is sent only to a peer advertising
/// remote_dispatch.brain_fence/1); a fence missing its machine, fence or bot id is a bad frame;
/// only agent-origin writes are checked against it.
#[test]
fn brain_fence_is_optional_complete_advertised_and_scoped_to_agent_writes() {
    let stop = json!({"op":"stop_thread", "callerThreadId":"thr_a", "threadId":"thr_b"});
    let plain: PeerRpcRequest =
        serde_json::from_value(json!({"reqId":"r", "body": stop.clone()})).unwrap();
    assert_eq!(plain.brain_fence, None);
    assert!(
        serde_json::to_value(&plain)
            .unwrap()
            .get("brainFence")
            .is_none()
    );
    let fence = json!({"botId":"goat", "machine":"m-a", "fence": 7});
    let fenced: PeerRpcRequest =
        serde_json::from_value(json!({"reqId":"r", "body": stop.clone(), "brainFence": fence}))
            .unwrap();
    assert_eq!(
        fenced.brain_fence,
        Some(PeerBrainFence {
            bot_id: "goat".into(),
            machine: "m-a".into(),
            fence: 7,
        })
    );
    assert_eq!(serde_json::to_value(&fenced).unwrap()["brainFence"], fence);
    for missing in ["botId", "machine", "fence"] {
        let mut partial = fence.clone();
        partial.as_object_mut().unwrap().remove(missing);
        assert!(
            serde_json::from_value::<PeerRpcRequest>(
                json!({"reqId":"r", "body": stop.clone(), "brainFence": partial})
            )
            .is_err(),
            "{missing}"
        );
    }
    let mut extra = fence.clone();
    extra["leaseSeq"] = json!(1);
    assert!(
        serde_json::from_value::<PeerRpcRequest>(
            json!({"reqId":"r", "body": stop.clone(), "brainFence": extra})
        )
        .is_err()
    );
    assert!(
        crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_REMOTE_DISPATCH_BRAIN_FENCE)
    );
    let body = |v: Value| serde_json::from_value::<PeerRpcBody>(v).unwrap();
    for write in [
        stop,
        json!({"op":"send_thread", "callerThreadId":"a", "threadId":"b", "text":"t"}),
        json!({"op":"interrupt_thread", "callerThreadId":"a", "threadId":"b", "runId":"r"}),
        json!({"op":"launch_thread", "callerThreadId":"a", "callerRuntimeMode":"auto",
                "correlationId":"c", "workKind":"task", "title":"w"}),
        json!({"op":"deliver_origin_report", "correlationId":"c", "remoteThreadId":"t",
                "status":"completed", "summary":"s", "source":"agent"}),
        json!({"op":"organize_thread", "callerThreadId":"a", "callerRuntimeMode":"auto",
                "input": {"threadId":"b", "action":"settle", "clientRequestId":"k"}}),
        json!({"op":"cancel_thread", "callerThreadId":"a", "threadId":"b"}),
        json!({"op":"resend_thread", "callerThreadId":"a", "callerRuntimeMode":"auto",
                "threadId":"b", "choice":"resend", "clientRequestId":"k"}),
    ] {
        assert!(body(write.clone()).is_agent_write(), "{write}");
    }
    for read in [
        json!({"op":"read_thread", "callerThreadId":"a", "threadId":"b"}),
        json!({"op":"status_thread", "callerThreadId":"a", "threadId":"b"}),
        json!({"op":"wait_thread", "callerThreadId":"a", "args": {"threadId":"b", "returnReply": true}}),
        json!({"op":"ui_new_thread_options"}),
        json!({"op":"opencodex_child_sync", "linkId":"l"}),
        json!({"op":"opencodex_child_link", "request": {"action":"status"}}),
        json!({"op":"fleet_update_report", "includeRuntimes": true}),
        json!({"op":"fleet_update_apply", "serverIds": ["local:server"], "runtimeIds": ["local:codex"]}),
    ] {
        assert!(!body(read.clone()).is_agent_write(), "{read}");
    }
}

/// S1b: `launch_thread` carries `botWorkKind` only when set (an older peer decodes the frame
/// with `deny_unknown_fields`), reads a frame without it, refuses an unknown kind, and
/// this host advertises the capability the sender checks.
#[test]
fn launch_thread_bot_work_kind_is_optional_closed_and_advertised() {
    let frame = |kind: Option<Value>| {
        let mut body = json!({"op":"launch_thread", "callerThreadId":"thr_a",
                "callerRuntimeMode":"auto", "correlationId":"corr", "workKind":"launch",
                "title":"Work"});
        if let Some(kind) = kind {
            body["botWorkKind"] = kind;
        }
        json!({"reqId":"r", "body": body})
    };
    let plain: PeerRpcRequest = serde_json::from_value(frame(None)).unwrap();
    assert!(
        serde_json::to_value(&plain).unwrap()["body"]
            .get("botWorkKind")
            .is_none()
    );
    let coding: PeerRpcRequest = serde_json::from_value(frame(Some(json!("coding")))).unwrap();
    match &coding.body {
        PeerRpcBody::LaunchThread { bot_work_kind, .. } => {
            assert_eq!(*bot_work_kind, Some(BotWorkKindKnown::Coding));
        }
        other => panic!("expected launch_thread, got {other:?}"),
    }
    assert_eq!(
        serde_json::to_value(&coding).unwrap()["body"]["botWorkKind"],
        json!("coding")
    );
    assert!(serde_json::from_value::<PeerRpcRequest>(frame(Some(json!("chore")))).is_err());
    // Like the other optional launch fields on this wire, null reads as absent.
    let null: PeerRpcRequest = serde_json::from_value(frame(Some(Value::Null))).unwrap();
    assert!(
        serde_json::to_value(&null).unwrap()["body"]
            .get("botWorkKind")
            .is_none()
    );
    assert!(
        crate::peer::MESH_CAPABILITIES
            .contains(&crate::peer::MESH_CAP_REMOTE_DISPATCH_BOT_WORK_KIND)
    );
}

/// `launch_thread` carries `personalOrigin` only when true (an older peer decodes the frame with
/// `deny_unknown_fields`), reads a frame without it as false, and this host advertises the
/// capability the sender checks.
#[test]
fn launch_thread_personal_origin_is_optional_false_by_default_and_advertised() {
    let frame = |personal: Option<Value>| {
        let mut body = json!({"op":"launch_thread", "callerThreadId":"thr_a",
                "callerRuntimeMode":"auto", "correlationId":"corr", "workKind":"launch",
                "title":"Work"});
        if let Some(personal) = personal {
            body["personalOrigin"] = personal;
        }
        json!({"reqId":"r", "body": body})
    };
    let origin = |request: &PeerRpcRequest| match &request.body {
        PeerRpcBody::LaunchThread {
            personal_origin, ..
        } => *personal_origin,
        other => panic!("expected launch_thread, got {other:?}"),
    };
    for absent in [frame(None), frame(Some(json!(false)))] {
        let request: PeerRpcRequest = serde_json::from_value(absent).unwrap();
        assert!(!origin(&request));
        assert!(
            serde_json::to_value(&request).unwrap()["body"]
                .get("personalOrigin")
                .is_none()
        );
    }
    let personal: PeerRpcRequest = serde_json::from_value(frame(Some(json!(true)))).unwrap();
    assert!(origin(&personal));
    assert_eq!(
        serde_json::to_value(&personal).unwrap()["body"]["personalOrigin"],
        json!(true)
    );
    assert!(serde_json::from_value::<PeerRpcRequest>(frame(Some(json!("yes")))).is_err());
    assert!(
        crate::peer::MESH_CAPABILITIES
            .contains(&crate::peer::MESH_CAP_REMOTE_DISPATCH_PERSONAL_ORIGIN)
    );
}

/// `insideOrigin` follows the same rule: sent only when true, false when absent (an older peer's
/// launch keeps the per-app computer use card), and advertised for the sender to check.
#[test]
fn launch_thread_inside_origin_is_optional_false_by_default_and_advertised() {
    let frame = |inside: Option<Value>| {
        let mut body = json!({"op":"launch_thread", "callerThreadId":"thr_a",
                "callerRuntimeMode":"full-access", "correlationId":"corr", "workKind":"task",
                "title":"Work"});
        if let Some(inside) = inside {
            body["insideOrigin"] = inside;
        }
        serde_json::from_value::<PeerRpcRequest>(json!({"reqId":"r", "body": body}))
    };
    for (sent, read) in [
        (None, false),
        (Some(json!(false)), false),
        (Some(json!(true)), true),
    ] {
        let request = frame(sent).unwrap();
        let PeerRpcBody::LaunchThread { inside_origin, .. } = &request.body else {
            panic!("expected launch_thread");
        };
        assert_eq!(*inside_origin, read);
        let written = serde_json::to_value(&request).unwrap()["body"]
            .get("insideOrigin")
            .cloned();
        assert_eq!(written, read.then(|| json!(true)));
    }
    assert!(frame(Some(json!("yes"))).is_err());
    assert!(
        crate::peer::MESH_CAPABILITIES
            .contains(&crate::peer::MESH_CAP_REMOTE_DISPATCH_INSIDE_ORIGIN)
    );
}

/// S1 reply wait: `wait_thread` round-trips with the reply arguments, refuses unknown fields,
/// and is advertised under its own capability (older peers never receive it).
#[test]
fn wait_thread_wire_round_trips_and_is_gated_by_its_capability() {
    let frame = json!({
        "reqId": "r1",
        "body": {
            "op": "wait_thread",
            "callerThreadId": "caller",
            "args": {"threadId": "t1", "timeoutMs": 5000, "afterSeq": 41, "inputId": "in_1", "returnReply": true}
        }
    });
    let parsed: PeerRpcRequest = serde_json::from_value(frame.clone()).unwrap();
    let PeerRpcBody::WaitThread {
        caller_thread_id,
        args,
    } = &parsed.body
    else {
        panic!("wait_thread body");
    };
    assert_eq!(caller_thread_id.as_str(), "caller");
    assert_eq!(args.after_seq, Some(41));
    assert_eq!(args.input_id.as_ref().map(|i| i.as_str()), Some("in_1"));
    assert!(args.reply_mode());
    assert_eq!(serde_json::to_value(&parsed).unwrap(), frame);
    let mut unknown = frame.clone();
    unknown["body"]["args"]["sinceSeq"] = json!(1);
    assert!(serde_json::from_value::<PeerRpcRequest>(unknown).is_err());
    assert!(crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_REMOTE_WAIT_REPLY));
}

/// A run wait (no reply arguments) is the same `wait_thread` frame with `runId` and
/// `untilDelegatedWorkSettled`, advertised under its own capability.
#[test]
fn run_wait_thread_wire_round_trips_and_is_gated_by_its_capability() {
    let frame = json!({
        "reqId": "r2",
        "body": {
            "op": "wait_thread",
            "callerThreadId": "caller",
            "args": {"threadId": "t1", "timeoutMs": 5000, "runId": "run_1", "untilDelegatedWorkSettled": true}
        }
    });
    let parsed: PeerRpcRequest = serde_json::from_value(frame.clone()).unwrap();
    let PeerRpcBody::WaitThread { args, .. } = &parsed.body else {
        panic!("wait_thread body");
    };
    assert!(!args.reply_mode());
    assert_eq!(args.run_id.as_ref().map(|r| r.as_str()), Some("run_1"));
    assert_eq!(args.until_delegated_work_settled, Some(true));
    assert_eq!(serde_json::to_value(&parsed).unwrap(), frame);
    assert!(crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_REMOTE_WAIT_RUN));
}

/// Lane AT: agent attachment ops are closed frames, classified as agent writes needing remote
/// dispatch, and a send or launch without files carries no new field (older peers decode it).
#[test]
fn agent_attachment_wire_is_closed_and_absent_without_files() {
    let prepare = json!({
        "reqId": "r1",
        "body": {
            "op": "agent_attachment_prepare",
            "callerThreadId": "thr_a",
            "callerRuntimeMode": "full-access",
            "operation": {"kind": "send", "threadId": "thr_b"},
            "key": "k1",
            "manifest": [{"name": "a.png", "sizeBytes": 3, "sha256": "ab"}],
        }
    });
    let parsed: PeerRpcRequest = serde_json::from_value(prepare.clone()).unwrap();
    assert!(parsed.body.is_agent_write());
    assert_eq!(
        crate::access::required_peer_rpc_capability(&parsed.body),
        crate::peer::PeerCapability::RemoteDispatch
    );
    assert_eq!(serde_json::to_value(&parsed).unwrap(), prepare);
    let mut unknown = prepare.clone();
    unknown["body"]["operation"]["extra"] = json!(1);
    assert!(serde_json::from_value::<PeerRpcRequest>(unknown).is_err());
    let send = json!({
        "reqId": "r2",
        "body": {"op": "send_thread", "callerThreadId": "thr_a", "threadId": "thr_b", "text": "hi"}
    });
    let parsed: PeerRpcRequest = serde_json::from_value(send).unwrap();
    let wire = serde_json::to_value(&parsed).unwrap();
    assert!(wire["body"].get("grant").is_none(), "{wire}");
    assert!(wire["body"].get("attachments").is_none(), "{wire}");
    assert!(crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_REMOTE_ATTACHMENTS));
}

#[test]
fn ui_patch_provider_instance_wire_is_closed() {
    let valid = json!({
        "reqId": "r1",
        "body": {
            "op": "ui_patch_provider_instance",
            "clientRequestId": "k1",
            "instanceId": "codex",
            "enabled": false,
            "codeMode": "off"
        }
    });
    assert!(serde_json::from_value::<PeerRpcRequest>(valid.clone()).is_ok());
    for forbidden in [
        "displayName",
        "acpAgentId",
        "driver",
        "config",
        "environment",
        "binaryPath",
        "machine",
    ] {
        let mut bad = valid.clone();
        bad["body"][forbidden] = json!("x");
        assert!(
            serde_json::from_value::<PeerRpcRequest>(bad).is_err(),
            "ui_patch_provider_instance must reject {forbidden}"
        );
    }
}

#[test]
fn ui_control_wire_rejects_other_commands_extra_fields_and_forwarding() {
    let valid = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame":{"type":"stop_thread", "reqId":"r", "clientRequestId":"c", "threadId":"t"}}});
    assert!(serde_json::from_value::<PeerRpcRequest>(valid.clone()).is_ok());
    for field in ["machine", "unexpected"] {
        let mut invalid = valid.clone();
        invalid["body"]["frame"][field] = json!({"nodeId":"x", "name":"x"});
        assert!(serde_json::from_value::<PeerRpcRequest>(invalid).is_err());
    }
    let mut invalid = valid;
    invalid["body"]["frame"]["type"] = json!("archive_thread");
    assert!(serde_json::from_value::<PeerRpcRequest>(invalid).is_err());
    // A read mark is accepted for this host's own thread only: no machine, no other fields.
    let read = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame":{"type":"mark_read", "reqId":"r", "clientRequestId":"c", "threadId":"t", "seq": 4}}});
    assert!(serde_json::from_value::<PeerRpcRequest>(read.clone()).is_ok());
    for field in ["machine", "text"] {
        let mut invalid = read.clone();
        invalid["body"]["frame"][field] = json!({"nodeId":"x", "name":"x"});
        assert!(serde_json::from_value::<PeerRpcRequest>(invalid).is_err());
    }
}

#[test]
fn attachment_offer_and_chunk_wire_is_closed() {
    let offer = json!({"reqId":"r", "body":{"op":"ui_attachment_offer", "threadId":"t", "sourceId":"att_1",
            "attachment":{"type":"file", "name":"Report.pdf", "mimeType":"application/pdf", "sizeBytes": 3},
            "sha256":"ab"}});
    let parsed = serde_json::from_value::<PeerRpcRequest>(offer.clone()).unwrap();
    assert!(matches!(
        &parsed.body,
        PeerRpcBody::UiAttachmentOffer { attachment, .. } if attachment.size_bytes == 3 && attachment.kind == "file"
    ));
    // What the sender writes is what the owner reads.
    assert_eq!(serde_json::to_value(&parsed).unwrap(), offer);
    let mut extra = offer.clone();
    extra["body"]["attachment"]["path"] = json!("/etc/passwd");
    assert!(serde_json::from_value::<PeerRpcRequest>(extra).is_err());
    let mut extra = offer;
    extra["body"]["machine"] = json!({"nodeId":"x", "name":"x"});
    assert!(serde_json::from_value::<PeerRpcRequest>(extra).is_err());
    let chunk = json!({"reqId":"r", "body":{"op":"ui_attachment_chunk", "threadId":"t", "attachmentId":"att_2",
            "offset": 0, "data":"YWJj", "last": true}});
    let parsed = serde_json::from_value::<PeerRpcRequest>(chunk.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap(), chunk);
    let mut missing = chunk;
    missing["body"].as_object_mut().unwrap().remove("last");
    assert!(serde_json::from_value::<PeerRpcRequest>(missing).is_err());
}

#[test]
fn workspace_controls_accept_only_their_closed_owner_fields() {
    for frame in [
        json!({"type":"get_thread_workspace_status", "reqId":"r", "clientRequestId":"c", "threadId":"t"}),
        json!({"type":"restore_thread_workspace", "reqId":"r", "clientRequestId":"c", "threadId":"t", "mode":"restore"}),
        json!({"type":"change_thread_workspace", "reqId":"r", "clientRequestId":"c", "threadId":"t", "workspaceStrategy":{"type":"root"}}),
        json!({"type":"handoff_worktree", "reqId":"r", "clientRequestId":"c", "threadId":"t", "branch":"topic"}),
    ] {
        let valid = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame":frame}});
        assert!(
            serde_json::from_value::<PeerRpcRequest>(valid.clone()).is_ok(),
            "{valid}"
        );
        for field in ["machine", "unexpected"] {
            let mut invalid = valid.clone();
            invalid["body"]["frame"][field] = json!({"nodeId":"x", "name":"x"});
            assert!(
                serde_json::from_value::<PeerRpcRequest>(invalid).is_err(),
                "{field} on {valid}"
            );
        }
    }
}

#[test]
fn remote_worktree_script_approval_carries_only_the_shown_refusal() {
    assert!(crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_UI_WORKTREE_SCRIPTS));
    let digest = "a".repeat(64);
    let request = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame":{"type":"approve_worktree_script","reqId":"r","clientRequestId":"c","threadId":"t","expectedRunId":"prep-1","expectedDigest":digest}}});
    let parsed: PeerRpcRequest = serde_json::from_value(request.clone()).unwrap();
    let wire = serde_json::to_value(parsed).unwrap();
    assert_eq!(wire["body"]["frame"], request["body"]["frame"], "{wire}");
    for (key, value) in [
        ("machine", json!({"nodeId":"x","name":"X"})),
        ("projectId", json!("p")),
        ("surprise", json!(true)),
    ] {
        let mut forged = request.clone();
        forged["body"]["frame"][key] = value;
        assert!(
            serde_json::from_value::<PeerRpcRequest>(forged.clone()).is_err(),
            "{forged}"
        );
    }
    for key in ["threadId", "expectedRunId", "expectedDigest"] {
        let mut missing = request.clone();
        missing["body"]["frame"]
            .as_object_mut()
            .unwrap()
            .remove(key);
        assert!(
            serde_json::from_value::<PeerRpcRequest>(missing.clone()).is_err(),
            "{missing}"
        );
    }
    let mut upper = request;
    upper["body"]["frame"]["expectedDigest"] = json!("A".repeat(64));
    assert!(serde_json::from_value::<PeerRpcRequest>(upper).is_err());
}

#[test]
fn remote_remove_worktree_accepts_only_thread_target() {
    assert_eq!(
        crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_UI_REMOVE_WORKTREE),
        cfg!(any(unix, windows))
    );
    let request = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame":{"type":"remove_worktree","reqId":"r","clientRequestId":"c","threadId":"t","force":true}}});
    let parsed: PeerRpcRequest = serde_json::from_value(request.clone()).unwrap();
    let wire = serde_json::to_value(parsed).unwrap();
    assert!(
        serde_json::from_value::<PeerRpcRequest>(wire.clone()).is_ok(),
        "{wire}"
    );
    for (key, value) in [
        ("path", json!("/outside")),
        ("machine", json!({"nodeId":"x","name":"X"})),
        ("surprise", json!(true)),
    ] {
        let mut forged = request.clone();
        forged["body"]["frame"][key] = value;
        assert!(serde_json::from_value::<PeerRpcRequest>(forged).is_err());
    }
    let mut missing = request;
    missing["body"]["frame"]
        .as_object_mut()
        .unwrap()
        .remove("threadId");
    assert!(serde_json::from_value::<PeerRpcRequest>(missing).is_err());
}

#[test]
fn phone_origin_is_optional_closed_peer_metadata() {
    let mut request = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame":{"type":"get_thread_workspace_status","reqId":"r","clientRequestId":"c","threadId":"t"}}});
    let old: PeerRpcRequest = serde_json::from_value(request.clone()).unwrap();
    assert_eq!(serde_json::to_value(old).unwrap(), request);
    request["body"]["fromPhone"] = json!(true);
    let phone: PeerRpcRequest = serde_json::from_value(request.clone()).unwrap();
    assert_eq!(serde_json::to_value(phone).unwrap(), request);
    request["body"]["unexpected"] = json!(true);
    assert!(serde_json::from_value::<PeerRpcRequest>(request).is_err());
}

#[test]
fn ui_thread_commands_are_accepted_for_this_host_s_own_thread_only() {
    // ui_thread_control.commands/1: the sending host cleared `machine`; each type keeps its own fields.
    for frame in [
        json!({"type":"change_thread", "reqId":"r", "clientRequestId":"c", "threadId":"t", "runtimeMode":"full-access", "modelSelection": {"instanceId":"codex", "model":"m"}}),
        json!({"type":"edit_queued", "reqId":"r", "clientRequestId":"c", "threadId":"t", "inputId":"i", "text":"x"}),
        json!({"type":"rename_thread", "reqId":"r", "clientRequestId":"c", "threadId":"t", "title":"x"}),
        json!({"type":"settle_thread", "reqId":"r", "clientRequestId":"c", "threadId":"t"}),
        json!({"type":"snooze_thread", "reqId":"r", "clientRequestId":"c", "threadId":"t", "snoozedUntil":"2026-12-05T00:00:00Z"}),
        json!({"type":"pin_thread", "reqId":"r", "clientRequestId":"c", "threadId":"t"}),
        json!({"type":"set_thread_parent", "reqId":"r", "clientRequestId":"c", "threadId":"t", "parentThreadId":"p"}),
        json!({"type":"set_thread_parent", "reqId":"r", "clientRequestId":"c", "threadId":"t", "parentThreadId":null}),
        json!({"type":"set_thread_parent", "reqId":"r", "clientRequestId":"c", "threadId":"t", "parentThreadId":null, "detach":true}),
        json!({"type":"set_thread_project", "reqId":"r", "clientRequestId":"c", "threadId":"t", "projectId":"p"}),
        json!({"type":"set_thread_project", "reqId":"r", "clientRequestId":"c", "threadId":"t", "projectId":null}),
        json!({"type":"get_turn_item", "reqId":"r", "clientRequestId":"c", "threadId":"t", "itemId":"it"}),
        json!({"type":"revert_checkpoint", "reqId":"r", "clientRequestId":"c", "threadId":"t", "turn": 1, "restoreFiles": true}),
        // ui_thread_control.more_commands/1.
        json!({"type":"reorder_pinned_thread", "reqId":"r", "clientRequestId":"c", "threadId":"t", "orderKey":"a0"}),
        json!({"type":"stop_held_turn", "reqId":"r", "clientRequestId":"c", "threadId":"t", "nativeTurnId":"turn-1"}),
        json!({"type":"goal_control", "reqId":"r", "clientRequestId":"c", "threadId":"t", "action":"pause"}),
        json!({"type":"persistence_control", "reqId":"r", "clientRequestId":"c", "threadId":"t", "action":"pause", "expectedRunId":"run"}),
    ] {
        let valid = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame": frame}});
        assert!(
            serde_json::from_value::<PeerRpcRequest>(valid.clone()).is_ok(),
            "{valid}"
        );
        for field in ["machine", "unexpected"] {
            let mut invalid = valid.clone();
            invalid["body"]["frame"][field] = json!({"nodeId":"x", "name":"x"});
            assert!(
                serde_json::from_value::<PeerRpcRequest>(invalid).is_err(),
                "{field} on {valid}"
            );
        }
    }
    for frame in [
        json!({"type":"merge_back","reqId":"r","clientRequestId":"c","threadId":"t","targetThreadId":"u","runId":"run"}),
        json!({"type":"memory_turn_receipt","reqId":"r","clientRequestId":"c","threadId":"t","turnId":"run"}),
    ] {
        let valid = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame":frame}});
        assert!(serde_json::from_value::<PeerRpcRequest>(valid.clone()).is_ok());
        for field in ["machine", "caller", "unexpected"] {
            let mut invalid = valid.clone();
            invalid["body"]["frame"][field] = json!("injected");
            assert!(
                serde_json::from_value::<PeerRpcRequest>(invalid).is_err(),
                "{field}"
            );
        }
    }
}

#[test]
fn side_chat_starts_and_forks_are_closed_to_this_host_s_own_thread() {
    // ui_thread_control.side_chat_fork/1: the sending host cleared `machine`.
    let side = json!({"type":"start_thread", "reqId":"r", "clientRequestId":"c", "kind":"user", "title":"Side 1", "sideChatOf":"t"});
    let fork = json!({"type":"fork_thread", "reqId":"r", "clientRequestId":"c", "threadId":"t", "title":"x", "worktree": {"includeUncommitted": true}});
    for frame in [side.clone(), fork.clone()] {
        let valid = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame": frame}});
        let parsed = serde_json::from_value::<PeerRpcRequest>(valid.clone());
        assert!(parsed.is_ok(), "{valid}: {parsed:?}");
        // Never another machine, an agent's child fork (parent) or launch fields (model, folder, text).
        for field in [
            "machine",
            "parent",
            "capabilities",
            "modelSelection",
            "cwd",
            "text",
            "projectId",
            "unexpected",
        ] {
            let mut invalid = valid.clone();
            invalid["body"]["frame"][field] = json!("x");
            assert!(
                serde_json::from_value::<PeerRpcRequest>(invalid).is_err(),
                "{field} on {valid}"
            );
        }
    }
    let fork_plain = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame":{"type":"fork_thread", "reqId":"r", "clientRequestId":"c", "threadId":"t"}}});
    assert!(serde_json::from_value::<PeerRpcRequest>(fork_plain).is_ok());
    // A start without sideChatOf (a launch) or of another kind is not a UI command.
    for start in [
        json!({"type":"start_thread", "reqId":"r", "clientRequestId":"c", "kind":"user", "title":"x"}),
        json!({"type":"start_thread", "reqId":"r", "clientRequestId":"c", "kind":"bot", "sideChatOf":"t"}),
    ] {
        let frame = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame": start}});
        assert!(
            serde_json::from_value::<PeerRpcRequest>(frame.clone()).is_err(),
            "{frame}"
        );
    }
}

#[test]
fn a_secret_answer_is_closed_and_its_value_never_reaches_an_error() {
    // ui_thread_control.secret_answers/1: the sending host cleared `machine`.
    let frame = json!({"type":"answer_secret_request", "reqId":"r", "clientRequestId":"c", "threadId":"t",
            "requestId":"q", "answer": {"type":"save", "secret":"CANARY-SECRET-VALUE"}});
    let valid = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame": frame}});
    assert!(serde_json::from_value::<PeerRpcRequest>(valid.clone()).is_ok());
    for field in ["machine", "unexpected", "CANARY-SECRET-FIELD"] {
        let mut invalid = valid.clone();
        invalid["body"]["frame"][field] = json!({"nodeId":"x", "name":"x"});
        let error = serde_json::from_value::<PeerRpcRequest>(invalid)
            .unwrap_err()
            .to_string();
        assert!(!error.contains("CANARY"), "{field}: {error}");
    }
    // A malformed answer (the secret where the answer object belongs, or a wrong field type)
    // is refused without quoting it.
    for answer in [
        json!("CANARY-SECRET-VALUE"),
        json!({"type":"save", "secret": ["CANARY-SECRET-VALUE"]}),
        json!({"type":"CANARY-SECRET-VALUE"}),
    ] {
        let mut invalid = valid.clone();
        invalid["body"]["frame"]["answer"] = answer;
        let error = serde_json::from_value::<PeerRpcRequest>(invalid)
            .unwrap_err()
            .to_string();
        assert!(!error.contains("CANARY"), "{error}");
    }
}

#[test]
fn handoff_take_over_and_cua_stop_resume_peer_rpc_frames_are_closed() {
    for frame in [
        json!({"type":"handoff_take_over", "reqId":"r1", "clientRequestId":"c1", "threadId":"t1", "requestId":"h1"}),
        json!({"type":"stop_computer_use", "reqId":"r2", "clientRequestId":"c2", "reason":"Remote stop"}),
        json!({"type":"stop_computer_use", "reqId":"r3", "clientRequestId":"c3"}),
        json!({"type":"resume_computer_use", "reqId":"r4", "clientRequestId":"c4"}),
    ] {
        let valid = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame": frame}});
        assert!(
            serde_json::from_value::<PeerRpcRequest>(valid.clone()).is_ok(),
            "peer RPC must accept {valid}"
        );
        for field in ["machine", "unexpected"] {
            let mut invalid = valid.clone();
            invalid["body"]["frame"][field] = json!({"nodeId":"x", "name":"x"});
            assert!(
                serde_json::from_value::<PeerRpcRequest>(invalid).is_err(),
                "peer RPC must reject {field} on {valid}"
            );
        }
    }
}

#[test]
fn an_mcp_app_request_is_closed_and_never_quotes_its_arguments() {
    // ui_thread_control.mcp_apps/1: the sending host cleared `machine`.
    let frame = json!({"type":"mcp_app_request", "reqId":"r", "clientRequestId":"c", "threadId":"t",
            "itemId":"i", "request": {"op":"call_tool", "name":"n", "arguments": {"k":"CANARY-ARG"}}});
    let valid = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame": frame}});
    assert!(serde_json::from_value::<PeerRpcRequest>(valid.clone()).is_ok());
    for field in ["machine", "unexpected"] {
        let mut invalid = valid.clone();
        invalid["body"]["frame"][field] = json!({"nodeId":"x", "name":"x"});
        let error = serde_json::from_value::<PeerRpcRequest>(invalid)
            .unwrap_err()
            .to_string();
        assert!(!error.contains("CANARY"), "{field}: {error}");
    }
    for request in [
        json!({"op":"call_tool", "name":"n", "arguments": ["CANARY-ARG"]}),
        json!({"op":"CANARY-ARG"}),
        json!({"op":"call_tool", "name":"n", "arguments": {}, "CANARY-FIELD": "CANARY-ARG"}),
    ] {
        let mut invalid = valid.clone();
        invalid["body"]["frame"]["request"] = request;
        let error = serde_json::from_value::<PeerRpcRequest>(invalid)
            .unwrap_err()
            .to_string();
        assert!(!error.contains("CANARY"), "{error}");
    }
}

#[test]
fn clear_session_ui_thread_control_accepts_allowed_fields_and_rejects_machine() {
    let valid = json!({
        "reqId": "r-clear-1",
        "body": {
            "op": "ui_thread_control",
            "frame": {
                "type": "clear_session",
                "reqId": "r-clear-1",
                "clientRequestId": "cid-clear-1",
                "threadId": "thr-bot-1",
                "reason": "bot_session_reset"
            }
        }
    });
    let parsed: PeerRpcRequest = serde_json::from_value(valid).expect("valid clear_session");
    assert!(matches!(
        parsed.body,
        PeerRpcBody::UiThreadControl {
            frame: goat2_contracts::ClientFrame::ClearSession { machine: None, .. },
            ..
        }
    ));

    let with_machine = json!({
        "reqId": "r-clear-2",
        "body": {
            "op": "ui_thread_control",
            "frame": {
                "type": "clear_session",
                "reqId": "r-clear-2",
                "clientRequestId": "cid-clear-2",
                "threadId": "thr-bot-1",
                "reason": "user_clear",
                "machine": { "nodeId": "hub", "name": "Hub" }
            }
        }
    });
    assert!(serde_json::from_value::<PeerRpcRequest>(with_machine).is_err());
}

#[test]
fn remote_send_input_round_trips_all_serializable_fields_and_rejects_unknown_fields() {
    use goat2_contracts::{
        ChatAttachment, ChatAttachmentType, ClientFrame, ComposerContextRecord, MachineRef,
        ReplyModelOverride,
    };

    for mode in [InputMode::Followup, InputMode::Steer] {
        // Exhaustive struct-variant literal: any new field added to `ClientFrame::SendInput`
        // fails to compile here until explicitly populated and allowed (or documented as
        // intentionally excluded) in `deserialize_ui_thread_control`.
        let frame = ClientFrame::SendInput {
            req_id: "r-send".into(),
            client_request_id: "c-send".into(),
            thread_id: ThreadId::new("thr_remote"),
            machine: None,
            text: "please check @thread and run on override".into(),
            mode: mode.clone(),
            attachments: Some(vec![ChatAttachment {
                kind: ChatAttachmentType::File,
                id: "att_1".into(),
                name: "notes.md".into(),
                mime_type: "text/markdown".into(),
                size_bytes: 42,
                blob: None,
                duration_ms: None,
                width: None,
                height: None,
            }]),
            workspace_strategy: Some(WorkspaceStrategy::Root { branch: None }),
            context_records: Some(vec![
                ComposerContextRecord::thread(
                    "m_thread",
                    "thr_other",
                    Some("Other thread"),
                    Some(MachineRef {
                        node_id: "mbp-hub".into(),
                        name: "jun's MacBook Pro".into(),
                    }),
                ),
                ComposerContextRecord::Tab {
                    mention_id: "m_tab".into(),
                    tab_id: "tab_1".into(),
                    title: Some("Issue #4450".into()),
                    url: Some("https://github.com/goat-si/goat/issues/4450".into()),
                    environment_id: None,
                    browser_instance_id: None,
                },
                ComposerContextRecord::App {
                    mention_id: "m_app".into(),
                    app_bundle_id: "com.apple.Terminal".into(),
                    name: Some("Terminal".into()),
                },
                ComposerContextRecord::Window {
                    mention_id: "m_win".into(),
                    app_bundle_id: "com.apple.Terminal".into(),
                    window_id: "win_1".into(),
                    app_name: Some("Terminal".into()),
                    window_title: Some("zsh".into()),
                },
            ]),
            expected_pool_owner: Some(Box::new(goat2_contracts::ExpectedPoolOwner {
                cluster_id: "cluster".into(),
                generation: u64::MAX,
                roster_revision: 3,
                node_id: "hub".into(),
            })),
            model_override: Some(Box::new(ReplyModelOverride {
                selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-6.1-terra".into(),
                    options: None,
                },
                consent: None,
            })),
            quoted_message: Some(Box::new(
                serde_json::from_value(serde_json::json!({ "excerpt": "quoted" })).unwrap(),
            )),
        };
        let request = PeerRpcRequest::new(
            "rpc-send-1",
            PeerRpcBody::UiThreadControl {
                frame,
                from_phone: false,
                device: None,
            },
        );
        let wire = serde_json::to_value(&request).expect("serialize PeerRpcRequest");
        assert!(
            wire["body"]["frame"].get("contextRecords").is_some(),
            "wire frame must carry contextRecords: {wire}"
        );
        assert!(
            wire["body"]["frame"].get("modelOverride").is_some(),
            "wire frame must carry modelOverride: {wire}"
        );
        let decoded: PeerRpcRequest = serde_json::from_value(wire.clone())
            .unwrap_or_else(|e| panic!("deserialize send_input ({mode:?}) failed: {e}"));
        match decoded.body {
            PeerRpcBody::UiThreadControl {
                frame:
                    ClientFrame::SendInput {
                        mode: got_mode,
                        expected_pool_owner,
                        context_records,
                        model_override,
                        quoted_message,
                        machine,
                        ..
                    },
                ..
            } => {
                assert_eq!(got_mode, mode);
                let owner = expected_pool_owner.expect("remote send keeps the selected Hub");
                assert_eq!(owner.cluster_id, "cluster");
                assert_eq!(owner.generation, u64::MAX);
                assert_eq!(owner.roster_revision, 3);
                assert_eq!(owner.node_id, "hub");
                assert!(machine.is_none());
                assert_eq!(context_records.as_ref().map(Vec::len), Some(4));
                assert_eq!(quoted_message.map(|q| q.excerpt).as_deref(), Some("quoted"));
                assert_eq!(
                    model_override
                        .as_ref()
                        .map(|ov| ov.selection.model.as_str()),
                    Some("gpt-6.1-terra")
                );
            }
            other => panic!("expected UiThreadControl(SendInput), got {other:?}"),
        }

        // Fail-closed: `machine` and any unknown/unauthorized field must still be rejected.
        for (field, val) in [
            ("machine", json!({"nodeId":"x", "name":"X"})),
            ("bogusField", json!("nope")),
        ] {
            let mut invalid = wire.clone();
            invalid["body"]["frame"][field] = val;
            let err = serde_json::from_value::<PeerRpcRequest>(invalid)
                .unwrap_err()
                .to_string();
            assert!(
                err.contains("unknown UI command field"),
                "expected fail-closed unknown field error for {field}, got: {err}"
            );
        }
    }
}

#[test]
fn fleet_hub_rejects_malformed_versions_scope_and_unbounded_payloads() {
    let valid = json!({"op":"fleet_hub", "v":1, "scope":"a".repeat(64),
                       "request":{"kind":"describe"}});
    for (field, value) in [
        ("v", json!(2)),
        ("v", json!("1")),
        ("scope", json!("")),
        ("scope", json!("x".repeat(64))),
        ("extra", json!(true)),
        ("request", json!(null)),
        ("request", json!({"type":"send_input"})),
        ("request", json!({"type":"send_input","kind":"describe"})),
        (
            "request",
            json!({"kind":"transfer","data":"x".repeat(2 * 1024 * 1024)}),
        ),
    ] {
        let mut invalid = valid.clone();
        invalid[field] = value;
        assert!(
            serde_json::from_value::<PeerRpcBody>(invalid).is_err(),
            "{field}"
        );
    }
    let body = serde_json::from_value::<PeerRpcBody>(valid.clone()).unwrap();
    assert_eq!(serde_json::to_value(&body).unwrap(), valid);
    assert!(!body.is_agent_write());
    assert_eq!(
        crate::access::required_peer_rpc_capability(&body),
        crate::peer::PeerCapability::ManageSettings
    );
}
/// `opencodex_child_link`: closed actions inside a closed body; the request never prints its key, and a request with
/// a malformed key, a wrong type or an extra field is refused whole.
#[test]
fn opencodex_child_link_is_closed_and_never_prints_its_key() {
    const KEY: &str = "ocx_data_0123456789abcdef0123456789abcdef01234567";
    let frame = |request: Value| json!({"reqId": "r", "body": {"op": "opencodex_child_link", "request": request}});
    let attach = json!({"action": "attach", "linkId": "lnk_00000000000000ab", "apiKeyId": "key_1", "key": KEY,
        "tunnelPort": 19200, "homeListenerPort": 4510});
    let req: PeerRpcRequest = serde_json::from_value(frame(attach.clone())).unwrap();
    let cloned = req.clone();
    assert!(!format!("{req:?}{cloned:?}").contains(&KEY[9..]));
    assert!(!req.body.is_agent_write());
    for bad in [
        {
            let mut a = attach.clone();
            a["key"] = json!(format!("{}X", &KEY[..48]));
            a
        },
        {
            let mut a = attach.clone();
            a["tunnelPort"] = json!(KEY);
            a
        },
        {
            let mut a = attach.clone();
            a["command"] = json!("sh -c id");
            a
        },
        json!({"action": "attach"}),
        json!({"action": "exec", "argv": ["sh"]}),
        json!("status"),
    ] {
        let err = serde_json::from_value::<PeerRpcRequest>(frame(bad.clone()))
            .unwrap_err()
            .to_string();
        assert!(!err.contains(&KEY[9..40]), "{bad}: {err}");
    }
    // Wrong keys inside the body are refused too.
    assert!(serde_json::from_value::<PeerRpcRequest>(
        json!({"reqId": "r", "body": {"op": "opencodex_child_link", "request": {"action": "status"}, "extra": 1}})
    )
    .is_err());
    assert!(crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_OPENCODEX_CHILD_LINK));
    assert_eq!(
        crate::peer::MESH_CAP_OPENCODEX_CHILD_LINK,
        "opencodex.child_link/1"
    );
}

#[test]
fn a_sealed_frame_names_its_device_and_no_other_frame_does() {
    let device = json!({"id":"phone", "signPub":"k".repeat(43), "proxiedHop":0});
    let open = json!({"type":"open_secret_intake", "reqId":"r", "clientRequestId":"c", "threadId":"t",
            "requestId":"q"});
    let stop = json!({"type":"stop_thread", "reqId":"r", "clientRequestId":"c", "threadId":"t"});
    let check = |frame: &serde_json::Value, device: Option<&serde_json::Value>| {
        let mut body = json!({"op":"ui_thread_control", "frame": frame});
        if let Some(device) = device {
            body["device"] = device.clone();
        }
        let request: PeerRpcRequest =
            serde_json::from_value(json!({"reqId":"r", "body": body})).unwrap();
        let written = serde_json::to_value(&request).unwrap();
        assert_eq!(written["body"].get("device").is_some(), device.is_some());
        let PeerRpcBody::UiThreadControl { frame, device, .. } = &request.body else {
            panic!("another operation")
        };
        envelope_device(frame, device.as_deref()).map(|d| d.map(|d| d.id.clone()))
    };
    assert_eq!(check(&open, Some(&device)), Ok(Some("phone".to_owned())));
    assert!(check(&open, None).is_err());
    assert_eq!(check(&stop, None), Ok(None));
    assert!(check(&stop, Some(&device)).is_err());
    for (field, value) in [
        ("id", String::new()),
        ("id", "a".repeat(65)),
        ("id", "a b".to_owned()),
        ("signPub", "k".repeat(44)),
    ] {
        let mut bad = device.clone();
        bad[field] = json!(value);
        assert!(check(&open, Some(&bad)).is_err(), "{field}");
    }

    for (field, value) in [
        ("machine", json!({"nodeId":"x", "name":"x"})),
        ("proxiedHop", json!(0)),
    ] {
        let mut frame = open.clone();
        frame[field] = value;
        let body = json!({"op":"ui_thread_control", "frame": frame, "device": device});
        assert!(
            serde_json::from_value::<PeerRpcRequest>(json!({"reqId":"r", "body": body})).is_err(),
            "{field}"
        );
    }
}

/// Which requests are held back when the sending chat holds Google Workspace data. A person's own
/// request and one that only names things are not.
#[test]
fn only_requests_with_an_agents_words_name_the_chat_they_come_from() {
    let body = |value: Value| serde_json::from_value::<PeerRpcBody>(value).unwrap();
    let me = ThreadId::new("thr_a");
    let send = body(json!({
        "op": "send_thread", "callerThreadId": "thr_a", "threadId": "thr_b", "text": "words"
    }));
    assert_eq!(send.sends_text_of(), Some(&me));
    let stop = json!({"op": "stop_thread", "callerThreadId": "thr_a", "threadId": "thr_b"});
    assert_eq!(body(stop).sends_text_of(), None);
    let read = json!({"op": "read_thread", "callerThreadId": "thr_a", "threadId": "thr_b"});
    assert!(body(read).reads_thread_text());

    let mut report = body(json!({
        "op": "deliver_origin_report", "correlationId": "c", "remoteThreadId": "thr_a",
        "status": "completed", "summary": "words of a mail", "source": "agent", "grant": "g"
    }));
    assert_eq!(report.sends_text_of(), Some(&me));
    // A report still arrives, without its words and files. Nothing else can go without them.
    assert!(report.withhold_report_text(WITHHELD));
    let left = serde_json::to_string(&report).unwrap();
    assert!(!left.contains("words of a mail") && !left.contains("grant"));
    let mut send = send;
    assert!(!send.withhold_report_text(WITHHELD));
}

/// A person's client on another machine reads and stops the bot-to-bot exchanges of a thread here.
#[test]
fn the_exchange_commands_of_a_person_pass_between_machines() {
    let frame = |kind: &str, extra: Value| {
        let mut frame =
            json!({"type": kind, "reqId": "r", "clientRequestId": "c", "threadId": "t"});
        for (key, value) in extra.as_object().unwrap() {
            frame[key] = value.clone();
        }
        json!({"op": "ui_thread_control", "frame": frame})
    };
    for (kind, extra) in [
        ("bot_exchange_list", json!({})),
        (
            "bot_exchange_read",
            json!({"exchangeId": "e", "after": "l"}),
        ),
        (
            "bot_exchange_action",
            json!({"exchangeId": "e", "action": "stop", "revision": 3, "legId": "l"}),
        ),
    ] {
        serde_json::from_value::<PeerRpcBody>(frame(kind, extra))
            .unwrap_or_else(|error| panic!("{kind}: {error}"));
        let on = json!({"exchangeId": "e", "machine": {"id": "m"}});
        assert!(serde_json::from_value::<PeerRpcBody>(frame(kind, on)).is_err());
    }
}
