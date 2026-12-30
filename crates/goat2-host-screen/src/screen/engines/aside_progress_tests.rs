//! Aside answers that must end: a read_page that cannot advance, and an open whose `aside mcp` never starts.

use super::*;

const CAP_32K: usize = 32 * 1024;

/// An engine whose page has this title and text, run through the real page script in Node.
fn page_engine(url: String, title: String, text: String) -> AsideEngine {
    make_engine(Mode::Serve {
        tools: &["repl"],
        script: Arc::new(move |params| {
            let out = run_repl_js_with_cap(&code(params), &url, &title, &text, CAP_32K);
            Some(tool_text(&out, false))
        }),
    })
    .0
}

async fn open_any(engine: &AsideEngine) -> ScreenTabRef {
    match engine
        .send(&key(), open("https://example.com/"), soon())
        .await
    {
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: Some(tab), ..
        }) => tab,
        other => panic!("open: {other:?}"),
    }
}

async fn read(engine: &AsideEngine, tab: &ScreenTabRef, args: Value) -> Value {
    match engine
        .send(&key(), FakeDesktop::on_tab("read_page", tab, args), soon())
        .await
    {
        TabSend::Answered(ScreenTabOutcome::Ok {
            value: Some(value), ..
        }) => value.as_value().clone(),
        other => panic!("read_page: {other:?}"),
    }
}

#[tokio::test]
async fn a_page_whose_title_and_url_fill_the_answer_still_pages_to_the_end() {
    for (url, title) in [
        ("https://example.com/".to_owned(), "T".repeat(40_000)),
        ("https://example.com/".to_owned(), "\u{1}".repeat(40_000)),
        (
            format!("https://example.com/?pad={}", "x".repeat(40_000)),
            "T".repeat(40_000),
        ),
    ] {
        let engine = page_engine(url, title, "a".repeat(50_000));
        let tab = open_any(&engine).await;
        let (mut offset, mut got) = (0u64, 0usize);
        for _ in 0..20 {
            let page = read(&engine, &tab, json!({"offset": offset, "maxChars": 50_000})).await;
            assert_eq!(page["totalChars"], 50_000);
            got += page["text"].as_str().unwrap().chars().count();
            let Some(next) = page["nextOffset"].as_u64() else {
                break;
            };
            assert!(next > offset, "nextOffset {next} did not pass {offset}");
            offset = next;
        }
        assert_eq!(got, 50_000);
    }
}

#[tokio::test]
async fn a_window_of_no_characters_ends_the_paging() {
    let engine = page_engine(
        "https://example.com/".into(),
        "Example".into(),
        "a".repeat(50),
    );
    let tab = open_any(&engine).await;
    let page = read(&engine, &tab, json!({"offset": 10, "maxChars": 0})).await;
    assert_eq!(page["offset"], 10);
    assert_eq!(page["truncated"], true);
    assert_eq!(page["zeroProgress"], true);
    assert!(page.get("nextOffset").is_none());
}

#[test]
fn only_an_answer_that_cannot_advance_is_zero_progress() {
    let stuck = json!({"text": "", "totalChars": 100, "offset": 10, "truncated": true});
    let out = read_page_value(stuck, Some(10), Some(50));
    assert_eq!(out["zeroProgress"], true);
    assert!(out.get("nextOffset").is_none());

    // The page script's last fallback has no text and no counts.
    let fallback = json!({"url": "https://example.com/", "title": "", "truncated": true});
    assert_eq!(
        read_page_value(fallback, Some(0), None)["zeroProgress"],
        true
    );

    // A window that redaction emptied was still read: the offset moves on.
    let secret = json!({"text": "", "totalChars": 100, "offset": 10});
    let out = read_page_value_with_pre_redaction_chars(secret, Some(10), Some(40), Some(40));
    assert_eq!(out["nextOffset"], 50);
    assert!(out.get("zeroProgress").is_none());

    // The end of the page and an empty page are not stuck.
    for done in [
        json!({"text": "", "totalChars": 100, "offset": 100}),
        json!({"text": "", "totalChars": 0, "offset": 0}),
    ] {
        let out = read_page_value(done, Some(100), Some(50));
        assert!(out.get("zeroProgress").is_none());
        assert!(out.get("nextOffset").is_none());
        assert_eq!(out["truncated"], false);
    }
}

/// Starts a server that takes requests and never answers one.
#[derive(Default)]
struct SilentLauncher {
    launches: AtomicUsize,
    held: Mutex<Vec<tokio::io::DuplexStream>>,
}

impl AsideLauncher for SilentLauncher {
    fn launch(&self) -> Result<AsideTransport, LaunchError> {
        self.launches.fetch_add(1, Ordering::SeqCst);
        let (client, server) = tokio::io::duplex(1 << 16);
        self.held.lock().unwrap().push(server);
        let (read, write) = tokio::io::split(client);
        Ok(AsideTransport {
            reader: Box::new(read),
            writer: Box::new(write),
            child: None,
        })
    }
}

#[tokio::test(start_paused = true)]
async fn an_open_that_starts_aside_is_bounded_by_the_cold_budget_and_the_callers_deadline() {
    for (deadline, expected) in [
        (Duration::from_secs(60), COLD_DIAGNOSIS_BUDGET),
        (Duration::from_secs(1), Duration::from_secs(1)),
    ] {
        let launcher = Arc::new(SilentLauncher::default());
        let engine = AsideEngine::new("mac", launcher.clone());
        let started = Instant::now();
        let sent = engine
            .send(&key(), open("https://example.com/"), started + deadline)
            .await;
        assert_eq!(refusal(&sent), Some(&ScreenTabRefusalReason::Unavailable));
        let took = started.elapsed();
        assert!(
            took >= expected && took < expected + Duration::from_millis(100),
            "took {took:?}, expected {expected:?}"
        );
        assert_eq!(launcher.launches.load(Ordering::SeqCst), 1);
    }
}
