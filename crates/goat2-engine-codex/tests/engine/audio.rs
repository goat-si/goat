use super::*;
use goat2_engine_codex::attachments::ResolvedAttachment;

const ASTRA: &str = "gpt-6.3-astra";
const TERRA: &str = "gpt-6.1-terra";

struct Clip(std::path::PathBuf);
impl Clip {
    fn new(label: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("goat-audio-{label}-{}.wav", std::process::id()));
        std::fs::write(&path, b"RIFF1234WAVE").unwrap();
        Self(path)
    }
    fn tune(&self, o: &mut CodexEngineOptions) {
        let path = self.0.clone();
        o.attachment_resolver = Some(Arc::new(move |_, _, _| {
            Some(ResolvedAttachment {
                path: path.clone(),
                bytes: None,
            })
        }));
    }
    fn items(&self, native: bool) -> Value {
        let mut items = json!([{"type":"text","text":format!("hi\n\n[Attached file \"sample.wav\" is saved at: {}]",self.0.display()),"text_elements":[]}]);
        if native {
            items
                .as_array_mut()
                .unwrap()
                .push(json!({"type":"localAudio","path":self.0}));
        }
        items
    }
    fn steer(&self, id: u64, thread: &str, turn: &str, native: bool) -> Entry {
        let mut entry = adopting_steer(id, thread, turn, &format!("goat-input-{id}"));
        if let Entry::ExpectOutbound { frame, .. } = &mut entry {
            frame["params"]["input"] = self.items(native);
        }
        entry
    }
    fn frames(&self, thread: &str, slug: &str) -> Vec<Entry> {
        let mut frames = start_frames(thread, 60, "low");
        if let Entry::ExpectOutbound { frame, .. } = &mut frames[2] {
            frame["params"]["input"] = self.items(slug == ASTRA);
            frame["params"]["model"] = json!(slug);
            frame["params"]["collaborationMode"]["settings"]["model"] = json!(slug);
        }
        frames.splice(2..2, audio_catalog(slug));
        frames
    }
}
impl Drop for Clip {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn audio_catalog(slug: &str) -> [Entry; 2] {
    let mut entry = model(slug, &["low", "persistent"]);
    entry["inputModalities"] = if slug != TERRA {
        json!(["text", "audio"])
    } else {
        json!(["text"])
    };
    [
        list(80, json!({})),
        emit(json!({"id":80,"result":{"data":[entry]}})),
    ]
}
fn request(id: u64) -> Vec<EngineInput> {
    let mut inputs = input(&format!("goat-input-{id}"), "hi");
    inputs[0].attachments.push(goat2_contracts::ChatAttachment {
        kind: goat2_contracts::ChatAttachmentType::File,
        id: "a".into(),
        name: "sample.wav".into(),
        mime_type: "audio/wav".into(),
        size_bytes: 12,
        blob: None,
        duration_ms: None,
        width: None,
        height: None,
    });
    inputs
}
fn selection_for(slug: &str) -> TurnSettings {
    let mut config = turn_settings(None, "low");
    config.model_selection.model = slug.into();
    config
}

#[tokio::test]
async fn audio_start_and_cache_only_steer_follow_the_live_model() {
    let clip = Clip::new("start");
    for slug in [ASTRA, TERRA] {
        let (mut entries, thread) = prefix();
        entries.extend(clip.frames(&thread, slug));
        entries.push(clip.steer(90, &thread, "turn-60", slug == ASTRA));
        entries.push(steer_taken(90, "turn-60"));
        let mut h = start(
            &synthetic("audio-start", entries),
            RuntimeMode::ApprovalRequired,
            None,
            |o| clip.tune(o),
        )
        .await;
        assert_eq!(
            accepted(h.session.start_turn(request(1), &selection_for(slug)).await),
            "turn-60"
        );
        assert!(matches!(
            h.session.steer("turn-60", request(90)).await,
            SteerResult::Accepted
        ));
        until(&mut h, |e| matches!(e, EngineEvent::TurnStarted { .. })).await;
        finish(h).await;
    }
}

#[tokio::test]
async fn audio_adoption_during_config_is_path_only_and_retry_attaches_once() {
    let clip = Clip::new("adopt");
    for refused in [false, true] {
        let (mut entries, thread) = prefix();
        let mut initial = clip.frames(&thread, ASTRA);
        initial.truncate(4);
        // Every recorded request needs its own id, including both config/catalog pairs.
        for (entry, id) in initial.iter_mut().zip([1061, 1061, 81, 81]) {
            match entry {
                Entry::ExpectOutbound { frame, .. } | Entry::EmitInbound { frame, .. } => {
                    frame["id"] = json!(id)
                }
                Entry::RuntimeExit { .. } => unreachable!(),
            }
        }
        initial.splice(1..1, foreign_started(&thread, "foreign"));
        entries.extend(initial);
        let mut adopt = clip.steer(1, &thread, "foreign", false);
        if let Entry::ExpectOutbound { frame, .. } = &mut adopt {
            frame["id"] = json!(89);
        }
        entries.push(adopt);
        if refused {
            entries.push(emit(
                json!({"id":89,"error":{"code":-32600,"message":"turn is compacting"}}),
            ));
            entries.push(thread_idle(&thread));
            entries.push(turn_completed(&thread, "foreign", "completed"));
            entries.extend(clip.frames(&thread, ASTRA));
        } else {
            entries.push(steer_taken(89, "foreign"));
            entries.push(clip.steer(91, &thread, "foreign", false));
            entries.push(steer_taken(91, "foreign"));
        }
        let mut h = start(
            &synthetic("audio-adopt", entries),
            RuntimeMode::ApprovalRequired,
            None,
            |o| clip.tune(o),
        )
        .await;
        assert_eq!(
            accepted(
                h.session
                    .start_turn(request(1), &selection_for(ASTRA))
                    .await
            ),
            if refused { "turn-60" } else { "foreign" }
        );
        if !refused {
            assert!(matches!(
                h.session.steer("foreign", request(91)).await,
                SteerResult::Accepted
            ));
        }
        until(&mut h, |e| matches!(e, EngineEvent::TurnStarted { .. })).await;
        finish(h).await;
    }
}

#[tokio::test]
async fn audio_cold_steer_is_immediate_and_warms_once() {
    let clip = Clip::new("cold");
    let (mut entries, thread) = prefix();
    entries.extend(start_frames(&thread, 60, "low"));
    // Do not answer the catalog until two path-only steers have arrived.
    let [lookup, reply] = audio_catalog(MODEL);
    entries.push(clip.steer(90, &thread, "turn-60", false));
    entries.push(lookup);
    entries.push(steer_taken(90, "turn-60"));
    entries.push(clip.steer(91, &thread, "turn-60", false));
    entries.push(reply);
    entries.push(steer_taken(91, "turn-60"));
    entries.push(marker(2));
    entries.push(clip.steer(92, &thread, "turn-60", true));
    entries.push(steer_taken(92, "turn-60"));
    let mut h = start(
        &synthetic("audio-warm", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |o| clip.tune(o),
    )
    .await;
    assert_eq!(accepted(send(&h, None, "low").await), "turn-60");
    for id in [90, 91] {
        assert_eq!(
            h.session.steer("turn-60", request(id)).await,
            SteerResult::Accepted
        );
    }
    until_marker(&mut h).await;
    assert_eq!(
        h.session.steer("turn-60", request(92)).await,
        SteerResult::Accepted
    );
    finish(h).await;
}

#[tokio::test]
async fn audio_and_persistence_share_a_catalog_and_reject_duplicate_slugs() {
    let clip = Clip::new("persistent");
    for duplicate in [false, true] {
        let (mut entries, thread) = verified_prefix();
        let mut frames = start_frames(&thread, 60, "persistent");
        let [lookup, mut reply] = audio_catalog(MODEL);
        if duplicate {
            if let Entry::EmitInbound { frame, .. } = &mut reply {
                frame["result"]["data"]
                    .as_array_mut()
                    .unwrap()
                    .push(model(MODEL, &["persistent"]));
            }
            frames.truncate(2);
        } else {
            frames.drain(2..6);
            if let Entry::ExpectOutbound { frame, .. } = &mut frames[2] {
                frame["params"]["input"] = clip.items(true);
            }
        }
        frames.splice(2..2, [lookup, reply]);
        entries.extend(frames);
        let mut h = start(
            &synthetic("audio-persist", entries),
            RuntimeMode::ApprovalRequired,
            None,
            |o| clip.tune(o),
        )
        .await;
        until(&mut h, |e| {
            matches!(e, EngineEvent::GoalUpdated { goal: None })
        })
        .await;
        let result = h
            .session
            .start_turn(request(1), &turn_settings(Some(true), "low"))
            .await;
        if duplicate {
            assert!(
                matches!(result,TurnStartResult::Declined{reason} if reason.contains("persistence mode"))
            );
        } else {
            assert_eq!(accepted(result), "turn-60");
            until(&mut h, |e| matches!(e, EngineEvent::TurnStarted { .. })).await;
        }
        finish(h).await;
    }
}
