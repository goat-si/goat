use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{Semaphore, watch};

use super::super::manage::tests::*;
use super::WebhookRefusal::{TooLarge, TooOften, Unavailable, Unknown, Unproven, UsedElsewhere};
use super::WebhookTaken::{Before, Now};
use super::*;

const BODY: &str = r#"{"type":"message","id":"m1"}"#;

/// The thread and the bot that can wake up. A wake waits for `go`.
pub(in crate::apps) struct Wakes {
    heard: Mutex<Vec<(String, String)>>,
    refuses: Mutex<bool>,
    begun: watch::Sender<()>,
    /// A wake that has begun goes on with one of these.
    go: Semaphore,
}

impl Default for Wakes {
    fn default() -> Self {
        Self {
            heard: Mutex::default(),
            refuses: Mutex::default(),
            begun: watch::Sender::new(()),
            go: Semaphore::new(1000),
        }
    }
}

#[async_trait]
impl AppWaker for Wakes {
    fn knows(&self, target: &GoatAppWebhookTarget) -> bool {
        let target = json!(target);
        target == json!({"threadId": "thr_1"}) || target == json!({"botId": "bot_1"})
    }
    async fn wake(
        &self,
        target: &GoatAppWebhookTarget,
        text: String,
        key: String,
    ) -> Result<(), String> {
        assert!(key.starts_with("app-webhook:"), "{key}");
        self.begun.send_replace(());
        self.go.acquire().await.unwrap().forget();
        if *self.refuses.lock().unwrap() {
            return Err("busy".into());
        }
        let heard = (json!(target).to_string(), text);
        self.heard.lock().unwrap().push(heard);
        Ok(())
    }
}

fn hmac(key: &str, text: &str) -> String {
    use hmac::{Hmac, Mac as _};
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(key.as_bytes()).unwrap();
    mac.update(text.as_bytes());
    goat2_host_kit::primitives::hex_encode(&mac.finalize().into_bytes())
}

fn request(hook: &str, body: &str, headers: &[(&str, &str)]) -> WebhookRequest {
    let headers = headers.iter();
    let headers = headers.map(|(name, value)| ((*name).to_owned(), (*value).to_owned()));
    WebhookRequest {
        app_id: "bridge".into(),
        hook_id: hook.into(),
        headers: headers.collect::<BTreeMap<_, _>>(),
        body: body.into(),
        from: None,
    }
}

/// A request to the webhook `hook` of the app, signed at `secs` as the server of an app signs.
fn signed(hook: &str, key: &str, secs: u64, body: &str) -> WebhookRequest {
    let signature = format!("sha256={}", hmac(key, &format!("{secs}.{body}")));
    let secs = secs.to_string();
    let headers = [
        ("x-bridge-timestamp", secs.as_str()),
        ("x-bridge-signature", signature.as_str()),
    ];
    request(hook, body, &headers)
}

impl Rig {
    fn heard(&self) -> Vec<(String, String)> {
        std::mem::take(&mut self.wakes.heard.lock().unwrap())
    }
}

/// Each signed request wakes whom the owner chose, once and at one webhook, also over a restart and when its sender
/// hangs up. Everything else wakes nobody. What the server repeats of its secrets reaches nobody either.
#[tokio::test]
async fn a_signed_webhook_wakes_whom_the_owner_chose_once() {
    let r = rig(&[]);
    r.bridge().await;
    let now = now_ms() / 1000;
    let ask = |request| r.hub.webhook(request);
    let of = |app: &str, hook: &str| WebhookRequest {
        app_id: app.into(),
        ..signed(hook, KEY, now, BODY)
    };
    let timed = format!("{now}.{BODY}");
    let hex = hmac(KEY, &timed);
    let without_time = |body: &str| request("in", body, &[("x-bridge-signature", &hex)]);
    let large = " ".repeat(MAX_WEBHOOK_BYTES + 1);
    let (missing, wrong) = ("signature_missing", "signature_refused");
    for (request, refused) in [
        (request("in", BODY, &[]), Unproven(missing)),
        (signed("in", "another key", now, BODY), Unproven(wrong)),
        (
            signed("in", KEY, now - 400, BODY),
            Unproven("timestamp_refused"),
        ),
        // The time was signed. It cannot be left out or moved into the body.
        (without_time(BODY), Unproven(wrong)),
        (without_time(&timed), Unproven(wrong)),
        (signed("in", KEY, now, &large), TooLarge),
        (of("nowhere", "in"), Unknown),
        (of("bridge", "nothing"), Unknown),
    ] {
        assert_eq!(ask(request).await, Err(refused));
    }
    let bind = async |target: Value| {
        let bind = json!({"hookId": "also", "target": target});
        r.set("bind_webhook", bind).await.unwrap();
    };
    bind(Value::Null).await;
    assert_eq!(ask(of("bridge", "also")).await, Err(Unknown));
    bind(json!({"botId": "bot_1"})).await;
    assert!(r.heard().is_empty());

    let careless = json!({"id": "m1", "mine": BEARER, "yours": KEY}).to_string();
    let careless = signed("also", KEY, now, &careless);
    assert_eq!(ask(careless).await, Ok(Now));
    assert_eq!(ask(of("bridge", "in")).await, Ok(Now));
    // Both webhooks have one key. What was sent to one of them does not count at the other.
    assert_eq!(ask(of("bridge", "also")).await, Err(UsedElsewhere));
    let heard = r.heard();
    let to: Vec<_> = heard.iter().map(|(to, _)| to.as_str()).collect();
    assert_eq!(to, [r#"{"botId":"bot_1"}"#, r#"{"threadId":"thr_1"}"#]);
    let scrubbed = r#""mine":"[REDACTED]","yours":"[REDACTED]""#;
    assert!(heard[0].1.contains(scrubbed), "{}", heard[0].1);
    let text = &heard[1].1;
    let marker = crate::untrusted::UNTRUSTED_EXTERNAL_APP_MARKER;
    assert!(
        text.contains(marker) && text.contains("bridge/in"),
        "{text}"
    );
    assert!(text.contains(r#""id":"m1""#) && !text.contains(KEY));

    let source = Arc::new(Commits(HashMap::new()));
    let (dir, programs) = (r.dir.path(), &r.programs);
    let restarted = hub(dir, None, source, programs, &r.servers, &r.wakes);
    for again in [&r.hub, &restarted] {
        assert_eq!(again.webhook(of("bridge", "in")).await, Ok(Before));
    }

    // Nobody took it, so the sender may send it again.
    let next = || signed("in", KEY, now, r#"{"id":"m2"}"#);
    *r.wakes.refuses.lock().unwrap() = true;
    assert_eq!(ask(next()).await, Err(Unavailable));
    *r.wakes.refuses.lock().unwrap() = false;
    assert_eq!(ask(next()).await, Ok(Now));

    // The sender sends it twice at once, hangs up while the thread wakes up, and tries again.
    let last = || signed("in", KEY, now, r#"{"id":"m3"}"#);
    let permits = r.wakes.go.available_permits();
    r.wakes.go.forget_permits(permits);
    let mut begun = r.wakes.begun.subscribe();
    let begun = tokio::time::timeout(Duration::from_secs(20), begun.changed());
    tokio::select! {
        answers = async { tokio::join!(ask(last()), ask(last())) } => panic!("{answers:?}"),
        begun = begun => begun.unwrap().unwrap(),
    }
    r.wakes.go.add_permits(permits);
    assert_eq!(ask(last()).await, Ok(Before));
    assert_eq!(r.heard().len(), 2);

    let empty = |hook: &str| signed(hook, KEY, now, "{}");
    r.fence(true);
    assert_eq!(ask(empty("in")).await, Err(Unavailable));
    r.fence(false);
    // Three were taken above.
    for n in 3..60 {
        let body = json!({ "n": n }).to_string();
        assert_eq!(ask(signed("in", KEY, now, &body)).await, Ok(Now), "{n}");
    }
    let over = ask(empty("in")).await;
    assert!(matches!(over, Err(TooOften(1..=60))), "{over:?}");
    assert_eq!(ask(empty("also")).await, Ok(Now), "a budget of its own");
}
