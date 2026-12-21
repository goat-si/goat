//! Attachments that cannot travel are left out of a Hub copy; the copy itself still seals and
//! installs (devlog 2026-12-21-host-cpu-autohub-livelock).
use super::super::tests::{desk, roster};
use super::*;
use goat2_contracts::{InputAccepted, LogEvent};

const SECRET: &str = "OPENAI_API_KEY=sk-proj-ABCDEFGHIJKLMNOP1234567890abcdef";

fn input(key: &str, attachments: &[(&str, &BlobRef)]) -> LogEvent {
    sized_input(key, attachments, None)
}

/// `size` overrides the attachment record's size, so it disagrees with its blob reference.
fn sized_input(key: &str, attachments: &[(&str, &BlobRef)], size: Option<u64>) -> LogEvent {
    let attachments: Vec<_> = attachments
        .iter()
        .map(|(name, blob)| {
            serde_json::json!({"type":"file","id":name,"name":name,"mimeType":"application/octet-stream",
                "sizeBytes":size.unwrap_or(blob.size_bytes),"blob":blob})
        })
        .collect();
    LogEvent::InputAccepted(
        serde_json::from_value::<InputAccepted>(serde_json::json!({
            "inputId":key,"clientRequestId":format!("client-{key}"),"from":{"kind":"user"},
            "mode":"followup","text":format!("message {key}"),"attachments":attachments
        }))
        .unwrap(),
    )
}

fn binary() -> Vec<u8> {
    let mut data = b"\x89PNG\r\n\x1a\n".to_vec();
    data.extend((0..4096u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8));
    data
}

fn received(b: &Host, thread: &ThreadId) -> BTreeMap<String, Vec<String>> {
    b.store()
        .read_after(thread, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::InputAccepted(i) => Some((
                i.input_id.as_str().to_owned(),
                i.attachments.iter().map(|a| a.name.clone()).collect(),
            )),
            _ => None,
        })
        .collect()
}

/// Before the fix one secret-bearing or oversized attachment failed every export with
/// "nonportable or excessive attachment", so the Hub never sealed and retried forever.
#[tokio::test]
async fn nonportable_attachments_are_left_out_and_the_copy_still_installs() {
    let (_src, a) = desk().await;
    let (_dst, b) = desk().await;
    let id = a.bot(&BotId::new("goat")).unwrap().session_thread_id;
    let secret = a
        .store()
        .put_blob(&id, "env.txt", SECRET.as_bytes())
        .unwrap();
    let image = binary();
    let png = a.store().put_blob(&id, "shot.png", &image).unwrap();
    let huge = a
        .store()
        .put_blob(&id, "huge.bin", &vec![b'x'; MAX_BLOB + 1])
        .unwrap();
    let gone = a
        .store()
        .put_blob(&id, "gone.txt", b"deleted later")
        .unwrap();
    let thread_dir = a.options().data_dir.join("threads").join(id.as_str());
    std::fs::remove_file(thread_dir.join(&gone.path)).unwrap();
    let odd = a
        .store()
        .put_blob(&id, "odd.txt", b"size disagrees")
        .unwrap();
    a.store()
        .append(
            &id,
            vec![
                input("secret", &[("env.txt", &secret), ("shot.png", &png)]),
                input("huge", &[("huge.bin", &huge)]),
                input("gone", &[("gone.txt", &gone)]),
                sized_input("odd", &[("odd.txt", &odd)], Some(odd.size_bytes + 1)),
                input("plain", &[("shot.png", &png)]),
            ],
        )
        .unwrap();
    let bytes = export(&a, &roster()).await.unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(!text.contains("sk-proj-ABCDEFGHIJKLMNOP"));
    assert!(!text.contains(&hex(SECRET.as_bytes())));
    assert!(!text.contains(PLACEHOLDER));
    let manifest = decode(&bytes).unwrap();
    assert_eq!(manifest.blobs.len(), 1, "only the image travels, once");

    let mapped = stage(&b, "left-out", &bytes).await.unwrap();
    activate(&b, "left-out").await.unwrap();
    let moved = b
        .bot(&BotId::new(&mapped["A/goat"]))
        .unwrap()
        .session_thread_id;
    let inputs = received(&b, &moved);
    assert_eq!(inputs["secret"], ["shot.png"]);
    assert!(inputs["huge"].is_empty());
    assert!(inputs["gone"].is_empty(), "a missing blob file is left out");
    assert!(
        inputs["odd"].is_empty(),
        "a record that disagrees with its blob is left out"
    );
    assert_eq!(inputs["plain"], ["shot.png"]);
    let fold = b.store().fold(&moved).unwrap();
    let blob = fold
        .queued_inputs
        .iter()
        .find(|i| i.input_id.as_str() == "plain")
        .unwrap();
    assert_eq!(
        b.store()
            .read_blob(&moved, blob.attachments[0].blob.as_ref().unwrap())
            .unwrap(),
        image
    );
    a.shutdown().await;
    b.shutdown().await;
}

/// Attachments use only the room the rest of the copy leaves, newest first.
#[tokio::test]
async fn attachments_that_do_not_fit_are_left_out_oldest_first() {
    let (_src, a) = desk().await;
    let bot = a.bot(&BotId::new("goat")).unwrap();
    let id = bot.session_thread_id.clone();
    let old = a.store().put_blob(&id, "old.bin", &[1u8; 1000]).unwrap();
    let new = a.store().put_blob(&id, "new.bin", &[2u8; 1000]).unwrap();
    a.store()
        .append(
            &id,
            vec![
                input("old", &[("old.bin", &old)]),
                input("new", &[("new.bin", &new)]),
            ],
        )
        .unwrap();
    let mut deferred = Deferred::default();
    let mut remaining = MAX_BYTES;
    let chat = history::capture(&a, &id, &bot.bot_id, &mut deferred, &mut remaining).unwrap();
    let mut bots = BTreeMap::from([(
        "A/goat".to_owned(),
        Member {
            profile: bot,
            avatar: None,
            notes: None,
            revision: None,
            claims: None,
            chats: vec![chat],
            channels: Default::default(),
        },
    )]);
    let mut blobs = BTreeMap::new();
    let room = 2 * 1000 + ENTRY + REFERENCE + 100;
    let omitted = attach(&a, &mut bots, &mut blobs, deferred, room).unwrap();
    assert_eq!(omitted, 1);
    assert_eq!(blobs.len(), 1);
    let names: Vec<_> = bots["A/goat"].chats[0]
        .lines
        .iter()
        .filter_map(|line| match &line.event {
            LogEvent::InputAccepted(i) => Some((i.input_id.as_str(), i.attachments.len())),
            _ => None,
        })
        .collect();
    assert_eq!(names, [("old", 0), ("new", 1)]);
    a.shutdown().await;
}
