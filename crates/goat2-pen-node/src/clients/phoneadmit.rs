//! Account phone admission (`phone_account_admit.go`): a phone signed in to the mesh's account asks to be listed over
//! a kind 0x04 `account-phone` session; the node queues a sanitized card for the person at the desktop
//! (`phone.account.pending`, `phone.account.watch`) with a six-digit code bound to the handshake, and answers
//! `phone.account.answer` with what the host lists. It never admits the phone itself: once approved, the host lists its
//! Noise key and the phone connects as an ordinary, revocable listed client.
//!
//! Owner: lane P2-H (phones and browsers).

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use goat2_pen_net::conn::Link as _;
use goat2_pen_proto::control::answers::{
    PhoneAccountAdmitAnswer, PhoneAccountAdmitView, phone_admits_watch_line,
};
use goat2_pen_proto::control::error_line;
use goat2_pen_proto::identity::{encode_b64url, fill_random, fingerprint};
use goat2_pen_proto::login::Assertion;
use goat2_pen_proto::noise::{pair_code, pair_sas};
use goat2_pen_proto::wire::close_code;
use subtle::ConstantTimeEq as _;
use tokio::sync::mpsc;
use zeroize::Zeroizing;

use super::Clients;
use super::admission::member_or_revoked;
use super::ports::DeniedPhone;
use crate::control::ControlConn;
use crate::sessions::Secure;

/// Queued requests at most, how long one stays actionable, account phone sessions at once, the request's cap, and
/// watchers at most (`MaxPhoneAccountAdmits`, `PhoneAccountAdmitTTL`, `maxAccountPhoneSessions`,
/// `phoneAccountAdmitMaxBody`).
pub const MAX_PHONE_ADMITS: usize = 16;
pub const PHONE_ADMIT_TTL_MS: i64 = 10 * 60_000;
pub const MAX_ACCOUNT_PHONE_SESSIONS: usize = 4;
pub const PHONE_ADMIT_MAX_BODY: usize = 4096;
pub const MAX_ADMIT_WATCHERS: usize = 8;

/// One queued request; the signing key stays in memory for the deny cooldown and is never shown.
#[derive(Clone)]
struct Entry {
    id: String,
    mesh_id: String,
    account_id: String,
    join_gen: u64,
    device_name: String,
    platform: String,
    email: String,
    code: String,
    fingerprint: String,
    noise_pub: String,
    sign_pub: String,
    at: i64,
    expires_at: i64,
}

#[derive(Default)]
struct State {
    list: Vec<Entry>,
    watchers: HashMap<u64, mpsc::Sender<Vec<u8>>>,
    next: u64,
}

/// The book (`phoneAdmitBook`).
#[derive(Default)]
pub struct PhoneAdmitBook(Mutex<State>);

impl std::fmt::Debug for PhoneAdmitBook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PhoneAdmitBook").finish_non_exhaustive()
    }
}

fn views(list: &[Entry]) -> Vec<PhoneAccountAdmitView> {
    list.iter()
        .map(|e| PhoneAccountAdmitView {
            id: e.id.clone(),
            device_name: e.device_name.clone(),
            platform: e.platform.clone(),
            email: e.email.clone(),
            code: e.code.as_str().into(),
            fingerprint: e.fingerprint.clone(),
            at: e.at,
            expires_at: e.expires_at,
        })
        .collect()
}

impl State {
    fn prune(&mut self, now: i64) {
        self.list.retain(|e| now < e.expires_at);
    }

    /// `publishLocked`: a watcher that cannot take the line is dropped.
    fn publish(&mut self) {
        if self.watchers.is_empty() {
            return;
        }
        let line = phone_admits_watch_line(&views(&self.list));
        self.watchers
            .retain(|_, tx| tx.try_send(line.clone()).is_ok());
    }
}

impl PhoneAdmitBook {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn add(&self, e: Entry, now: i64) {
        let mut st = self.lock();
        st.prune(now);
        st.list.retain(|x| x.noise_pub != e.noise_pub);
        st.list.push(e);
        st.list.sort_by_key(|x| x.at);
        let n = st.list.len();
        if n > MAX_PHONE_ADMITS {
            st.list.drain(..n - MAX_PHONE_ADMITS);
        }
        st.publish();
    }

    /// The sanitized requests (`views`).
    pub fn views(&self, now: i64) -> Vec<PhoneAccountAdmitView> {
        let mut st = self.lock();
        st.prune(now);
        views(&st.list)
    }

    fn take(&self, id: &str, now: i64) -> Option<Entry> {
        let mut st = self.lock();
        st.prune(now);
        let i = st.list.iter().position(|e| e.id == id)?;
        let e = st.list.remove(i);
        st.publish();
        Some(e)
    }

    /// `clearAll`: drops every request (sign-out, deletion, mesh change); how many.
    pub fn clear_all(&self) -> usize {
        let mut st = self.lock();
        let n = st.list.len();
        if n > 0 {
            st.list.clear();
            st.publish();
        }
        n
    }

    fn watch(&self, now: i64) -> Option<(u64, mpsc::Receiver<Vec<u8>>, Vec<u8>)> {
        let mut st = self.lock();
        if st.watchers.len() >= MAX_ADMIT_WATCHERS {
            return None;
        }
        st.prune(now);
        let (tx, rx) = mpsc::channel(16);
        st.next += 1;
        let k = st.next;
        st.watchers.insert(k, tx);
        Some((k, rx, phone_admits_watch_line(&views(&st.list))))
    }

    fn unwatch(&self, k: u64) {
        self.lock().watchers.remove(&k);
    }
}

/// `sanitizePhoneDeviceName`: trimmed, control characters dropped, at most 64 characters, "Phone" when empty.
pub fn sanitize_device_name(raw: &str) -> String {
    let name: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect();
    match name.trim() {
        "" => "Phone".to_owned(),
        n => n.to_owned(),
    }
}

/// `sanitizePhonePlatform`.
pub fn sanitize_platform(raw: &str) -> &'static str {
    match raw.trim().to_lowercase().as_str() {
        "ios" => "ios",
        "android" => "android",
        _ => "mobile",
    }
}

/// The request as Go's `json.Unmarshal` reads `phoneAccountAdmitMsg`: an object (`null` leaves it empty), a repeated
/// member's last value, `null` keeping a member's zero value, a value of the wrong type an error. The assertion is any
/// JSON value, `null` included (`json.RawMessage`), decoded later from its own bytes.
#[derive(Default)]
struct Request {
    t: Option<String>,
    assertion: bool,
    device_name: Option<String>,
    platform: Option<String>,
}

fn read_request(frame: &[u8]) -> Option<Request> {
    let obj = match serde_json::from_slice::<serde_json::Value>(frame).ok()? {
        serde_json::Value::Object(m) => m,
        serde_json::Value::Null => return Some(Request::default()),
        _ => return None,
    };
    let text = |k: &str| match obj.get(k) {
        None | Some(serde_json::Value::Null) => Some(None),
        Some(serde_json::Value::String(s)) => Some(Some(s.clone())),
        Some(_) => None,
    };
    Some(Request {
        t: text("t")?,
        assertion: obj.contains_key("assertion"),
        device_name: text("deviceName")?,
        platform: text("platform")?,
    })
}

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\n' | b'\r') {
        i += 1;
    }
    i
}

/// The end (exclusive) of the string starting at `b[i] == '"'`.
fn string_end(b: &[u8], mut i: usize) -> Option<usize> {
    i += 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'"' => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

/// The end (exclusive) of the value starting at `b[i]` (valid JSON).
fn value_end(b: &[u8], i: usize) -> Option<usize> {
    match *b.get(i)? {
        b'"' => string_end(b, i),
        b'{' | b'[' => {
            let mut depth = 0usize;
            let mut j = i;
            while j < b.len() {
                match b[j] {
                    b'"' => {
                        j = string_end(b, j)?;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(j + 1);
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            None
        }
        _ => {
            let mut j = i;
            while j < b.len() && !matches!(b[j], b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r')
            {
                j += 1;
            }
            Some(j)
        }
    }
}

/// The raw bytes of the last top-level member `name` of the JSON object `b` (already known to be valid JSON), as Go's
/// `json.RawMessage` keeps them: the assertion is checked from its own bytes, so a repeated `body` or `sig` inside it is
/// refused as Go's strict reader refuses it, never folded by an intermediate value.
pub fn raw_member<'a>(b: &'a [u8], name: &str) -> Option<&'a [u8]> {
    let mut i = skip_ws(b, 0);
    if b.get(i) != Some(&b'{') {
        return None;
    }
    i = skip_ws(b, i + 1);
    let mut found = None;
    while b.get(i) == Some(&b'"') {
        let kend = string_end(b, i)?;
        let key: String = serde_json::from_slice(&b[i..kend]).ok()?;
        i = skip_ws(b, kend);
        if b.get(i) != Some(&b':') {
            return None;
        }
        let vstart = skip_ws(b, i + 1);
        let vend = value_end(b, vstart)?;
        if key == name {
            found = Some(&b[vstart..vend]);
        }
        i = skip_ws(b, vend);
        if b.get(i) == Some(&b',') {
            i = skip_ws(b, i + 1);
        }
    }
    found
}

/// The claim a valid assertion makes (`checkAssertion`'s `mesh.Claim`, the members this lane reads).
struct Claim {
    sign_pub: String,
    noise_pub: String,
    email: String,
}

fn rfc3339_secs(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| t.format("%Y-%m-%dT%H:%M:%SZ").to_string())
        .unwrap_or_default()
}

fn account_of(c: &Clients) -> Option<(String, String)> {
    let v = c.core.view();
    let b = c.account.bound(&v)?;
    Some((b.mesh_id, b.account_id))
}

impl Clients {
    /// `checkAssertion`: a member's decision on an account assertion.
    fn check_assertion(&self, raw: &[u8]) -> Result<Claim, String> {
        if self.account.deleting() {
            return Err("account deletion is in progress".into());
        }
        let v = self.core.view();
        let bound = self
            .account
            .bound(&v)
            .ok_or("this mesh is not bound to a Google account")?;
        let a: Assertion = serde_json::from_slice(raw).map_err(|_| "malformed assertion")?;
        a.check(&bound.binding, self.core.now_ms().div_euclid(1000))
            .map_err(|e| e.to_string())?;
        if v.revoked.contains_key(&a.claims.sign_pub) {
            return Err("this key was revoked".into());
        }
        if self.account.denied(&a.claims.sign_pub, self.core.now_ms()) {
            return Err("a member denied this machine; it may ask again later".into());
        }
        Ok(Claim {
            sign_pub: a.claims.sign_pub.clone(),
            noise_pub: a.claims.noise_pub.clone(),
            email: a.claims.email.clone(),
        })
    }

    /// `nodeName`: this node's name in the view, else its configured name, else "pen".
    fn node_name(&self) -> String {
        let v = self.core.view();
        if let Some(m) = v.members.get(&self.core.keys().sign_pub)
            && !m.name.is_empty()
        {
            return m.name.clone();
        }
        let name = self.core.config().name;
        if name.is_empty() { "pen".into() } else { name }
    }

    /// `serveAccountPhone`: one request record in, one `queued` reply out.
    pub(crate) async fn serve_account_phone(self: Arc<Self>, sec: Arc<Secure>) {
        if self
            .account_phone_sessions
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                (n < MAX_ACCOUNT_PHONE_SESSIONS).then_some(n + 1)
            })
            .is_err()
        {
            sec.close(close_code::CAPS).await;
            return;
        }
        let code = self.queue_account_phone(&sec).await;
        self.account_phone_sessions.fetch_sub(1, Ordering::SeqCst);
        if let Some(code) = code {
            sec.close(code).await;
        }
    }

    /// The exchange; the close code when it ends in a refusal (None: answered and closed normally).
    async fn queue_account_phone(&self, sec: &Secure) -> Option<u16> {
        let frame = match tokio::time::timeout(Duration::from_secs(10), sec.recv()).await {
            Ok(Ok(f)) if f.len() <= PHONE_ADMIT_MAX_BODY => Zeroizing::new(f),
            _ => return Some(close_code::CRYPTO),
        };
        let Some(req) = read_request(&frame) else {
            return Some(close_code::CRYPTO);
        };
        if req.t.as_deref() != Some("phone-admit") || !req.assertion {
            return Some(close_code::CRYPTO);
        }
        let snap_gen = {
            let _g = self.account.lock();
            self.account.sign_in().generation
        };
        let Some((snap_mesh, snap_account)) = account_of(self) else {
            return Some(close_code::NOT_ADMITTED);
        };
        let key = sec.remote_b64();
        if member_or_revoked(&self.core.view(), &key) {
            return Some(close_code::NOT_ADMITTED);
        }
        let Ok(claim) = self.check_assertion(raw_member(&frame, "assertion").unwrap_or_default())
        else {
            return Some(close_code::NOT_ADMITTED);
        };
        // The phone holding this session owns the assertion, compared in constant time.
        if claim.noise_pub.len() != key.len()
            || !bool::from(claim.noise_pub.as_bytes().ct_eq(key.as_bytes()))
        {
            return Some(close_code::NOT_ADMITTED);
        }
        let mut raw = [0u8; 12];
        if fill_random(&mut raw).is_err() {
            return Some(close_code::NOT_ADMITTED);
        }
        let now = self.core.now_ms();
        let entry = Entry {
            id: encode_b64url(&raw),
            mesh_id: snap_mesh.clone(),
            account_id: snap_account.clone(),
            join_gen: snap_gen,
            device_name: sanitize_device_name(req.device_name.as_deref().unwrap_or_default()),
            platform: sanitize_platform(req.platform.as_deref().unwrap_or_default()).to_owned(),
            email: claim.email,
            code: pair_code(&pair_sas(sec.handshake_hash())),
            fingerprint: fingerprint(sec.remote_static()),
            noise_pub: key,
            sign_pub: claim.sign_pub.clone(),
            at: now,
            expires_at: now + PHONE_ADMIT_TTL_MS,
        };
        {
            // Logout, deletion and a mesh replacement are checked atomically before the request is queued.
            let _g = self.account.lock();
            if self.account.deleting()
                || self.account.sign_in().generation != snap_gen
                || account_of(self) != Some((snap_mesh, snap_account))
                || self.account.denied(&claim.sign_pub, now)
            {
                return Some(close_code::NOT_ADMITTED);
            }
            self.admits.add(entry.clone(), now);
        }
        #[derive(serde::Serialize)]
        struct Queued<'a> {
            code: &'a str,
            #[serde(rename = "expiresAt")]
            expires_at: String,
            id: &'a str,
            #[serde(rename = "machineName")]
            machine_name: String,
            #[serde(rename = "nodeId")]
            node_id: &'a str,
            #[serde(rename = "noisePub")]
            noise_pub: &'a str,
            t: &'static str,
        }
        let resp = goat2_pen_proto::control::goencode::marshal(&Queued {
            code: &entry.code,
            expires_at: rfc3339_secs(entry.expires_at),
            id: &entry.id,
            machine_name: self.node_name(),
            node_id: &self.core.keys().node_id,
            noise_pub: &self.core.keys().noise_pub,
            t: "queued",
        })
        .unwrap_or_default();
        if sec.send(&resp).await.is_ok() {
            // Let the phone read the reply and close first, so this side's close never races the record.
            let _ = tokio::time::timeout(Duration::from_secs(2), sec.recv()).await;
        }
        sec.close(close_code::NORMAL).await;
        None
    }

    /// `answerPhoneAccountAdmit` (op `phone.account.answer`).
    pub fn answer_phone_admit(
        &self,
        id: &str,
        accept: bool,
    ) -> Result<PhoneAccountAdmitAnswer, String> {
        let id = id.trim();
        if id.is_empty() {
            return Err("phone admit id is required".into());
        }
        let _g = self.account.lock();
        let now = self.core.now_ms();
        let Some(e) = self.admits.take(id, now) else {
            return Ok(PhoneAccountAdmitAnswer {
                id: id.to_owned(),
                state: "absent".into(),
                ..PhoneAccountAdmitAnswer::default()
            });
        };
        if !accept {
            if !e.sign_pub.is_empty() {
                let who = DeniedPhone {
                    sign_pub: &e.sign_pub,
                    fingerprint: &e.fingerprint,
                    name: &e.device_name,
                    noise_pub: &e.noise_pub,
                };
                self.account.deny(&who, now)?;
            }
            return Ok(PhoneAccountAdmitAnswer {
                id: e.id,
                state: "denied".into(),
                ..PhoneAccountAdmitAnswer::default()
            });
        }
        if self.account.deleting()
            || self.account.sign_in().generation != e.join_gen
            || account_of(self) != Some((e.mesh_id.clone(), e.account_id.clone()))
        {
            return Err("this machine's account or mesh changed; request approval again".into());
        }
        if !e.sign_pub.is_empty() && self.account.denied(&e.sign_pub, now) {
            return Err("this device was denied; it may ask again later".into());
        }
        Ok(PhoneAccountAdmitAnswer {
            id: e.id,
            state: "approved".into(),
            mesh_id: e.mesh_id,
            acct_gen: e.join_gen,
            account_id: e.account_id,
            device_name: e.device_name,
            platform: e.platform,
            noise_pub: e.noise_pub,
            email: e.email,
        })
    }

    /// `watchPhoneAccountAdmits` (op `phone.account.watch`): the requests now, then one line per change, until the
    /// client goes, the daemon stops, or the watcher falls 16 lines behind.
    pub(crate) async fn watch_phone_admits(self: Arc<Self>, mut conn: ControlConn) {
        let Some((key, mut rx, first)) = self.admits.watch(self.core.now_ms()) else {
            let _ = conn
                .write(&error_line("too many phone admit watchers"))
                .await;
            return;
        };
        struct Unwatch<'a>(&'a PhoneAdmitBook, u64);
        impl Drop for Unwatch<'_> {
            fn drop(&mut self) {
                self.0.unwatch(self.1);
            }
        }
        let _unwatch = Unwatch(&self.admits, key);
        let mut parts = conn.into_parts();
        let (reader, writer) = (&mut parts.reader, &mut parts.writer);
        if writer.write(&first).await.is_err() {
            return;
        }
        let mut stop = self.core.stop_signal();
        loop {
            tokio::select! {
                line = rx.recv() => match line {
                    Some(l) => if writer.write(&l).await.is_err() { return },
                    None => return,
                },
                () = reader.gone() => return,
                _ = stop.stopped() => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The raw member scanner keeps the last top-level member's bytes, escapes and nesting included.
    #[test]
    fn raw_members() {
        let b = br#" {"t":"x","assertion":{"body":"a\"}","sig":"b","sig":"c"}, "n":[1,{"assertion":2}],"assertion" : 7 } "#;
        assert_eq!(raw_member(b, "assertion"), Some(&b"7"[..]));
        assert_eq!(
            raw_member(br#"{"a\u0073sertion":[1,"]"]}"#, "assertion"),
            Some(&br#"[1,"]"]"#[..])
        );
        assert_eq!(
            raw_member(
                br#"{"assertion":{"body":"x","sig":"y","sig":"z"}}"#,
                "assertion"
            ),
            Some(&br#"{"body":"x","sig":"y","sig":"z"}"#[..])
        );
        assert_eq!(raw_member(b"[1]", "assertion"), None);
        assert_eq!(raw_member(br#"{"t":1}"#, "assertion"), None);
    }

    /// Go's lenient request reading: last duplicate wins, null keeps the zero value, a wrong type fails.
    #[test]
    fn requests_read_as_go_reads_them() {
        let r = read_request(br#"{"t":"x","t":"phone-admit","assertion":null,"platform":null}"#)
            .unwrap();
        assert_eq!(
            (r.t.as_deref(), r.assertion, r.platform),
            (Some("phone-admit"), true, None)
        );
        assert!(read_request(br#"{"t":1}"#).is_none());
        assert!(read_request(b"[]").is_none());
        assert!(!read_request(b"null").unwrap().assertion);
    }

    #[test]
    fn device_names_and_platforms() {
        assert_eq!(sanitize_device_name("  "), "Phone");
        assert_eq!(sanitize_device_name(" a\u{7}b "), "ab");
        assert_eq!(sanitize_device_name(&"é".repeat(70)).chars().count(), 64);
        assert_eq!(sanitize_platform(" IOS "), "ios");
        assert_eq!(sanitize_platform("Android"), "android");
        assert_eq!(sanitize_platform("web"), "mobile");
        assert_eq!(rfc3339_secs(1_700_000_000_123), "2023-11-14T22:13:20Z");
    }

    fn entry(id: &str, key: &str, at: i64) -> Entry {
        Entry {
            id: id.into(),
            mesh_id: String::new(),
            account_id: String::new(),
            join_gen: 0,
            device_name: "d".into(),
            platform: "ios".into(),
            email: String::new(),
            code: "123456".into(),
            fingerprint: String::new(),
            noise_pub: key.into(),
            sign_pub: String::new(),
            at,
            expires_at: at + PHONE_ADMIT_TTL_MS,
        }
    }

    /// One request per phone key (the newer replaces it), at most 16, expired ones pruned, watchers told in order.
    #[test]
    fn book_bounds_and_watchers() {
        let b = PhoneAdmitBook::default();
        let (_, mut rx, first) = b.watch(0).unwrap();
        assert_eq!(first, b"{\"requests\":[],\"t\":\"phone-account-admits\"}\n");
        b.add(entry("a", "k", 1), 1);
        b.add(entry("b", "k", 2), 2);
        assert_eq!(
            b.views(3).iter().map(|v| v.id.as_str()).collect::<Vec<_>>(),
            ["b"]
        );
        assert!(rx.try_recv().is_ok() && rx.try_recv().is_ok());
        for i in 0..20 {
            b.add(entry(&format!("e{i}"), &format!("k{i}"), 10 + i), 10 + i);
        }
        let v = b.views(40);
        assert_eq!(v.len(), MAX_PHONE_ADMITS);
        assert_eq!(v[0].id, "e4");
        assert!(b.views(10 + PHONE_ADMIT_TTL_MS + 20).is_empty());
        assert!(
            b.lock().watchers.is_empty(),
            "a watcher 16 lines behind is dropped"
        );
        let fresh = PhoneAdmitBook::default();
        let held: Vec<_> = (0..MAX_ADMIT_WATCHERS)
            .map(|_| fresh.watch(0).unwrap())
            .collect();
        assert!(fresh.watch(0).is_none(), "at most 8 watchers");
        fresh.unwatch(held[0].0);
        assert!(fresh.watch(0).is_some());
    }
}
