//! `login`: sign in with Google through the login service, then found and bind a mesh, or join the account's mesh
//! (contract "Accounts").
//!
//! The verb runs Go's steps in Go's order with Go's flags, text, exit codes, files and control ops. The login service
//! calls go through `goat2_pen_node::account::client`; the account join's dials run without a daemon over a
//! [`JoinCtx`] built from this home's identity and a [`NetAccountDialer`]. Every control connection passes the
//! implementation check first (`revoke::call`), so a Go daemon is refused before it gets a request.
//!
//! Where Go starts the daemon (`startDaemon`, which runs `goat2-pen up`), the verb runs the same start (`up::start`): a
//! running Rust daemon gets the name and relays, else the node starts in the background, under the OS service unless
//! `--no-service` says otherwise. A start that fails ends the login (`goat2-pen up failed`); what it wrote before that
//! stays, as in Go. Whether that start is allowed is asked first of all (Go finds out after the sign-in and the join).
//!
//! Owner: lane P2-G (account). Ports: `pen/internal/cli/login.go:1-545,628-631` (`RunLogin`, `loginRun`, every
//! helper).

#[path = "login_join.rs"]
mod join;
#[cfg(test)]
#[path = "login_tests.rs"]
mod tests;

use std::io::{self, BufRead, Write};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use goat2_pen_net::clock::Cancel;
use goat2_pen_node::account::client::{
    Client, ClientError, Ctx, DEFAULT_URL, HTTPError, NO_SERVICE_YET, Sentinel, Token,
    fleet_reset_help,
};
use goat2_pen_node::account::{
    AccountDialer, LEFT_MARKER, NetAccountDialer, entitlement_refuses_relay, load_entitlement_token,
};
use goat2_pen_node::standby::StandbyPolicy;
use goat2_pen_proto::identity::{PenIdentity, fingerprint};
use goat2_pen_proto::mesh::{owner, record};
use goat2_pen_proto::noise::PqMode;
use goat2_pen_proto::strictjson::Value as Json;
use goat2_pen_store::Home;
use goat2_pen_store::mesh_file::MeshFile;
use serde_json::{Value, json};

use super::Invocation;
use super::common::{Flags, open_state, sanitize as safe, shown_email};
use super::revoke::{CallError, call, str_of};
use super::up::{self, start_config};
use crate::channel::Channel;
use crate::pq_flag::quote;

/// `loginRetry`: how often a joiner retries while no member is online or its request is queued.
pub(super) const LOGIN_RETRY: Duration = Duration::from_secs(5);
/// `loginPatience`: how long a queued request waits for approval.
pub(super) const LOGIN_PATIENCE: Duration = Duration::from_secs(30 * 60);
/// `memberSyncWait`: bounds one fetch of the member list from one member.
pub(super) const MEMBER_SYNC_WAIT: Duration = Duration::from_secs(2 * 60);
/// `opTimeout` (common.go:61).
pub(super) const OP_TIMEOUT: Duration = Duration::from_secs(60);
/// `loginFile`.
pub(super) const LOGIN_FILE: &str = "login.json";

/// A failure of the login: a login service error (kept, so `join` can look at an HTTP answer's body) or a text.
#[derive(Debug)]
pub(super) enum Failure {
    Client(ClientError),
    Msg(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Client(e) => e.fmt(f),
            Failure::Msg(m) => f.write_str(m),
        }
    }
}

impl From<String> for Failure {
    fn from(s: String) -> Self {
        Failure::Msg(s)
    }
}

impl From<&str> for Failure {
    fn from(s: &str) -> Self {
        Failure::Msg(s.to_owned())
    }
}

impl From<ClientError> for Failure {
    fn from(e: ClientError) -> Self {
        Failure::Client(e)
    }
}

impl From<CallError> for Failure {
    fn from(e: CallError) -> Self {
        Failure::Msg(e.text())
    }
}

/// `defaultLoginURL`: `<PREFIX>LOGIN` (Go's `state.Env("LOGIN")`), else the production service.
pub(super) fn default_login_url(ch: Channel) -> String {
    match std::env::var(format!("{}LOGIN", ch.prefix())) {
        Ok(u) if !u.is_empty() => u,
        _ => DEFAULT_URL.to_owned(),
    }
}

fn flags(ch: Channel) -> Flags {
    Flags::new("login")
        .string("login-url", &default_login_url(ch), "login service URL")
        .multi(
            "relay",
            "relay URL (https://...); repeat for several relays",
        )
        .string("name", "", "this node's name")
        .string(
            "owner",
            "",
            "mesh owner name (only when initializing a new mesh)",
        )
        .bool(
            "no-service",
            false,
            "never install a systemd or launchd service",
        )
        .bool("yes", false, "found or join without asking (for scripts)")
}

/// The PQ policy of this process (Go's `session` mode: `<PREFIX>PQ`, forced to require by `--require-pq`).
pub(super) fn process_pq(inv: &Invocation<'_>) -> PqMode {
    if inv.require_pq {
        return PqMode::Require;
    }
    let v = std::env::var_os(format!("{}PQ", inv.channel.prefix()))
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    match crate::pq_flag::parse(&v).0 {
        crate::pq_flag::PqMode::Prefer => PqMode::Prefer,
        crate::pq_flag::PqMode::Require => PqMode::Require,
        crate::pq_flag::PqMode::Off => PqMode::Off,
    }
}

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    let mut f = flags(inv.channel);
    if f.parse(inv.args).is_err() {
        return 2;
    }
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => return super::common::fail(e),
    };
    let stdin = io::stdin();
    let (mut out, mut err) = (io::stdout(), io::stderr());
    let (ctx, client_cancel) = Ctx::background().with_cancel();
    let cancel = Cancel::new();
    let on_signal = cancel.clone();
    rt.block_on(async {
        // `loginContext`: Ctrl-C or SIGTERM ends the login.
        tokio::spawn(async move {
            stop_signal().await;
            client_cancel.cancel();
            on_signal.cancel();
        });
        // A home that does not open is reported by the login itself.
        let standby = open_state(inv.channel).map_or_else(
            |_| StandbyPolicy::without_home(super::common::tag(inv.channel)),
            |h| super::pipe::home_standby(&h),
        );
        let setup = Setup {
            channel: inv.channel,
            pq: process_pq(inv),
            ctx,
            cancel,
            dialer: Arc::new(NetAccountDialer::new(standby)),
            timing: Timing::default(),
            settings: Box::new(|home, no_service| up::Start::after(inv, home, no_service)),
            may_start: Box::new(up::may_start),
            start: Box::new(|home, s, err| up::start(home, s, &mut io::sink(), err)),
        };
        run_with(&setup, &f, &mut stdin.lock(), &mut out, &mut err, || {
            open_state(inv.channel)
        })
        .await
    })
}

/// SIGINT or SIGTERM (Ctrl-C on Windows).
async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).ok();
        let terminated = async {
            match term.as_mut() {
                Some(t) => {
                    t.recv().await;
                }
                None => std::future::pending::<()>().await,
            }
        };
        tokio::select! {
            r = tokio::signal::ctrl_c() => if r.is_err() { std::future::pending::<()>().await },
            () = terminated => {}
        }
    }
    #[cfg(not(unix))]
    {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

/// The waits of the login (Go's constants; tests shorten them as Go's tests swap `retryAfter`).
#[derive(Clone, Copy)]
pub(super) struct Timing {
    pub retry: Duration,
    pub patience: Duration,
    pub member_sync_wait: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            retry: LOGIN_RETRY,
            patience: LOGIN_PATIENCE,
            member_sync_wait: MEMBER_SYNC_WAIT,
        }
    }
}

/// The background start's settings for a home and `--no-service` ([up::Start::after]).
type StartSettings<'a> = dyn Fn(&Home, bool) -> up::Start + 'a;
/// Whether the background start may go on ([up::may_start]).
type MayStart<'a> = dyn Fn(&Home, bool) -> Result<(), String> + 'a;
/// The background start ([up::start]); its exit code.
type StartNode<'a> = dyn Fn(&Home, &up::Start, &mut dyn Write) -> i32 + 'a;

/// What one login runs with besides its flags (Go's package-level seams: the context, the dialer, the waits, the start).
pub(super) struct Setup<'a> {
    pub channel: Channel,
    pub pq: PqMode,
    pub ctx: Ctx,
    pub cancel: Cancel,
    pub dialer: Arc<dyn AccountDialer>,
    pub timing: Timing,
    pub settings: Box<StartSettings<'a>>,
    pub may_start: Box<MayStart<'a>>,
    /// `startDaemon`.
    pub start: Box<StartNode<'a>>,
}

/// `RunLogin` after the flags parsed: the exit code.
pub(super) async fn run_with(
    setup: &Setup<'_>,
    f: &Flags,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    err: &mut dyn Write,
    open: impl FnOnce() -> Result<Home, String>,
) -> i32 {
    let fail = |err: &mut dyn Write, e: &dyn std::fmt::Display| {
        let _ = writeln!(err, "pen: {e}");
        1
    };
    let owner_name = f.get_str("owner");
    let owner_set = f.passed("owner");
    if owner_set && !owner::valid_owner_name(&owner_name) {
        return fail(
            err,
            &format!(
                "invalid --owner {}: must be 1 to 64 characters, non-empty, and contain no control characters",
                quote(&owner_name)
            ),
        );
    }
    let login_url = f.get_str("login-url");
    if login_url.is_empty() {
        let _ = writeln!(err, "{NO_SERVICE_YET}");
        return 1;
    }
    let home = match open() {
        Ok(h) => h,
        Err(e) => return fail(err, &e),
    };
    if owner_set {
        match MeshFile::load(&home) {
            Ok(Some(_)) => {
                return fail(
                    err,
                    &"--owner can only be used when initializing a new mesh",
                );
            }
            Ok(None) => {}
            Err(e) => return fail(err, &e),
        }
    }
    // Before anything is written or a member admits this machine: a daemon that may not start would leave a node that is
    // joined and not running.
    let no_service = f.get_bool("no-service");
    if let Err(e) = (setup.may_start)(&home, no_service) {
        return fail(err, &e);
    }
    // As goat2-pen join: the left marker goes in the same state-lock hold that makes the identity.
    let id = match home.ensure_identity_clearing(LEFT_MARKER) {
        Ok((id, _)) => Arc::new(id),
        Err(e) => return fail(err, &e),
    };
    let cfg = match start_config(&home, &f.get_multi("relay"), &f.get_str("name"), false) {
        Ok(c) => c,
        Err(e) => return fail(err, &e),
    };
    let mut l = LoginRun {
        setup,
        start: (setup.settings)(&home, no_service),
        home,
        id,
        name: cfg.name.clone(),
        relays: cfg.relay_list(),
        owner: owner_name,
        owner_set,
        yes: f.get_bool("yes"),
        lc: Client::new(&login_url),
        input,
        out,
        err,
        tok: Token::default(),
        signed_in: Instant::now(),
    };
    match l.run().await {
        Ok(()) => 0,
        Err(e) => {
            let _ = writeln!(l.err, "pen: {e}");
            1
        }
    }
}

/// `loginRun`.
pub(super) struct LoginRun<'a> {
    setup: &'a Setup<'a>,
    start: up::Start,
    home: Home,
    id: Arc<PenIdentity>,
    name: String,
    relays: Vec<String>,
    owner: String,
    owner_set: bool,
    yes: bool,
    lc: Client,
    input: &'a mut dyn BufRead,
    out: &'a mut dyn Write,
    err: &'a mut dyn Write,
    tok: Token,
    signed_in: Instant,
}

/// `confirm`: asks a yes/no question on `input`; `--yes` answers for scripts.
pub(super) fn confirm(
    out: &mut dyn Write,
    input: &mut dyn BufRead,
    yes: bool,
    question: &str,
) -> bool {
    let _ = write!(out, "{question} [y/N] ");
    if yes {
        let _ = writeln!(out, "yes (--yes)");
        return true;
    }
    let _ = out.flush();
    let mut line = String::new();
    let _ = input.read_line(&mut line);
    matches!(line.trim().to_lowercase().as_str(), "y" | "yes")
}

/// Milliseconds since the Unix epoch now.
pub(super) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// `multiMemberRefusal`: why goat2-pen login leaves a mesh of several machines alone when the account is registered
/// with another mesh, and the ways on (issue #6233).
pub(super) fn multi_member_refusal(
    mesh_id: &str,
    members: usize,
    bound: Option<&record::Account>,
    tok: &Token,
) -> String {
    let offered = tok.mesh.as_ref().map_or("", |m| m.mesh_id.as_str());
    let head = format!(
        "this machine is in mesh {mesh_id} with {members} members, and {} is registered with mesh {offered} (an account holds one mesh); to join that mesh, goat2-pen leave first",
        shown_email(&tok.account.email)
    );
    if let Some(a) = bound
        && a.sub != tok.account.sub
    {
        return format!("{head}. Mesh {mesh_id} is bound to another account");
    }
    format!(
        "{head}. To keep this mesh instead, {}; after the reset, run goat2-pen login again here to bind this mesh",
        fleet_reset_help(offered)
    )
}

/// A mesh account binding (Go's `mesh.Account`; `accountId` and `provider` omitted when empty).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Binding {
    pub login_url: String,
    pub kid: String,
    pub key: String,
    pub sub: String,
    pub account_id: String,
    pub provider: String,
}

impl Binding {
    fn from_json(v: &Value) -> Option<Binding> {
        if !v.is_object() {
            return None;
        }
        Some(Binding {
            login_url: str_of(v, "loginUrl").into(),
            kid: str_of(&v["loginKey"], "kid").into(),
            key: str_of(&v["loginKey"], "pub").into(),
            sub: str_of(v, "sub").into(),
            account_id: str_of(v, "accountId").into(),
            provider: str_of(v, "provider").into(),
        })
    }

    fn to_json(&self) -> Value {
        let mut m = serde_json::Map::new();
        m.insert("loginUrl".into(), json!(self.login_url));
        m.insert("loginKey".into(), json!({"kid": self.kid, "pub": self.key}));
        m.insert("sub".into(), json!(self.sub));
        if !self.account_id.is_empty() {
            m.insert("accountId".into(), json!(self.account_id));
        }
        if !self.provider.is_empty() {
            m.insert("provider".into(), json!(self.provider));
        }
        Value::Object(m)
    }
}

/// `bindAgainQuestion`: asks to bind a mesh bound to `cur` (none: unbound) to `want` instead.
pub(super) fn bind_again_question(
    mesh_id: &str,
    cur: Option<&Binding>,
    want: &Binding,
    email: &str,
) -> String {
    match cur {
        None => format!(
            "Mesh {mesh_id} is not bound to a Google account. Bind it to {} again?",
            shown_email(email)
        ),
        Some(c) if c.sub == want.sub => format!(
            "Mesh {mesh_id} is bound to an older login key ({}). Bind it to the service's current key {}?",
            c.kid, want.kid
        ),
        Some(c) => format!(
            "Mesh {mesh_id} is bound to another Google account (sub {}). Bind it to {} instead?",
            safe(&c.sub),
            shown_email(email)
        ),
    }
}

/// `otherAccountWarning`.
pub(super) fn other_account_warning(mesh_id: &str, sub: &str) -> String {
    format!(
        "warning: mesh {mesh_id} is bound to another Google account (sub {}); binding replaces it",
        safe(sub)
    )
}

/// `noMembers`: the ways on when the account's mesh has no machine to join through (issue #6233).
pub(super) fn no_members(mesh_id: &str, why: &str) -> String {
    format!(
        "mesh {mesh_id} {why}. Run goat2-pen login on one of its machines to list it again and retry here, or {}; after the reset, run goat2-pen login here to bind this machine's mesh",
        fleet_reset_help(mesh_id)
    )
}

impl LoginRun<'_> {
    async fn run(&mut self) -> Result<(), Failure> {
        let ctx = self.setup.ctx.clone();
        let s = match self.lc.start(&ctx, Some(&self.id), &self.name).await {
            Ok(s) => s,
            Err(e) => {
                return Err(format!(
                    "could not start a sign-in at {} ({e}); check --login-url, or try again later if the service is down",
                    self.lc.url
                )
                .into());
            }
        };
        let _ = writeln!(
            self.out,
            "To sign in, open {} and type the code {}",
            s.verification_uri, &*s.user_code
        );
        let _ = write!(
            self.out,
            "  this machine: {}, fingerprint {}\n  waiting for the sign-in...\n",
            self.name,
            fingerprint(self.id.noise_pub())
        );
        let _ = self.out.flush();
        self.tok = self.lc.wait(&ctx, &self.id, &s).await?;
        self.signed_in = Instant::now();
        let _ = writeln!(
            self.out,
            "signed in as {}",
            shown_email(&self.tok.account.email)
        );
        let cur = MeshFile::load(&self.home).map_err(|e| e.to_string())?;
        let offered = self
            .tok
            .mesh
            .as_ref()
            .map(|m| m.mesh_id.clone())
            .unwrap_or_default();
        if offered.is_empty() {
            return self.found_and_bind(cur).await;
        }
        if self.owner_set {
            return Err("--owner cannot be used when joining an existing mesh".into());
        }
        if let Some(cur) = &cur
            && cur.set.mesh_id == offered
            && cur
                .set
                .compute_view()
                .members
                .contains_key(&self.id.sign_pub_b64())
        {
            let _ = writeln!(
                self.out,
                "this machine is already a member of mesh {}",
                cur.set.mesh_id
            );
            self.start_daemon()?;
            self.bind_again(&cur.set.mesh_id)?;
            return self.register(&cur.set.mesh_id).await;
        }
        if let Some(cur) = &cur {
            let v = cur.set.compute_view();
            if v.members.len() > 1 {
                return Err(multi_member_refusal(
                    &cur.set.mesh_id,
                    v.members.len(),
                    v.account.as_ref(),
                    &self.tok,
                )
                .into());
            }
        }
        self.join().await
    }

    /// `account`: the binding this sign-in vouches for.
    fn account(&self) -> Binding {
        Binding {
            login_url: self.lc.url.clone(),
            kid: self.tok.login_key.kid.clone(),
            key: self.tok.login_key.public.clone(),
            sub: self.tok.account.sub.clone(),
            ..Binding::default()
        }
    }

    fn email(&self) -> String {
        shown_email(&self.tok.account.email)
    }

    /// `bindAgain`: offers to bind a member's mesh again when it is unbound, bound to an older login key or bound to
    /// another account.
    fn bind_again(&mut self, mesh_id: &str) -> Result<(), Failure> {
        let ls = call(&self.home, &json!({"op": "ls"}), None)?;
        let cur = Binding::from_json(&ls["account"]);
        let want = self.account();
        if cur.as_ref() == Some(&want) {
            return Ok(());
        }
        let q = bind_again_question(mesh_id, cur.as_ref(), &want, &self.tok.account.email);
        if !confirm(self.out, self.input, self.yes, &q) {
            let _ = writeln!(self.out, "the mesh's binding is unchanged");
            return Ok(());
        }
        call(
            &self.home,
            &json!({"op": "login-bind", "account": want.to_json()}),
            None,
        )?;
        let _ = writeln!(
            self.out,
            "mesh {mesh_id} is bound to {} again",
            self.email()
        );
        Ok(())
    }

    /// `foundAndBind`: binds this node's mesh (founding one if there is none) to the account.
    async fn found_and_bind(&mut self, cur: Option<MeshFile>) -> Result<(), Failure> {
        if cur.is_some() && self.owner_set {
            return Err("--owner can only be used when initializing a new mesh".into());
        }
        let email = self.email();
        let mut q = format!(
            "No mesh is registered for {email}. Found a mesh with this machine and bind it to {email}?"
        );
        if let Some(cur) = &cur {
            let v = cur.set.compute_view();
            let n = v.members.len();
            if n > 1 {
                let _ = writeln!(
                    self.out,
                    "warning: mesh {} has {} other members; binding it lets every machine that signs in as {email} join them",
                    cur.set.mesh_id,
                    n - 1
                );
                q = format!(
                    "No mesh is registered for {email}. Bind this machine's mesh {} ({n} members) to {email}?",
                    cur.set.mesh_id
                );
            }
            if let Some(a) = &v.account
                && a.sub != self.tok.account.sub
            {
                let _ = writeln!(
                    self.out,
                    "{}",
                    other_account_warning(&cur.set.mesh_id, &a.sub)
                );
            }
        }
        if !confirm(self.out, self.input, self.yes, &q) {
            return Err("nothing changed".into());
        }
        if cur.is_none() {
            let now = now_ms();
            let founded = if self.owner_set {
                MeshFile::found_with_owner(
                    &self.home,
                    &self.id,
                    &self.name,
                    &self.owner,
                    "",
                    "",
                    now,
                )
            } else {
                MeshFile::found(&self.home, record::EPOCH_SHARED, &self.id, &self.name, now)
            };
            founded.map_err(|e| e.to_string())?;
        }
        self.start_daemon()?;
        let r = call(
            &self.home,
            &json!({"op": "login-bind", "account": self.account().to_json()}),
            None,
        )?;
        let mesh_id = str_of(&r["status"], "meshId").to_owned();
        self.register(&mesh_id).await?;
        let _ = writeln!(
            self.out,
            "mesh {mesh_id} is bound to {email}; other machines join it with goat2-pen login"
        );
        Ok(())
    }

    /// `register`: lists this node under the account and `mesh_id`, hands a fresh entitlement to the daemon, and saves
    /// login.json.
    pub(super) async fn register(&mut self, mesh_id: &str) -> Result<(), Failure> {
        let ctx = self.setup.ctx.clone();
        let mut post = String::new();
        let Some(a) = self.tok.assertion.clone() else {
            return Err("login: the sign-in carries no assertion".into());
        };
        match self
            .lc
            .register_with_result(&ctx, &self.id, &a, mesh_id)
            .await
        {
            Err(e) if e.is(Sentinel::OtherMesh) => {
                return Err(format!("{e} meanwhile; run goat2-pen login again").into());
            }
            // The same node signing in again within a second gets a byte-identical assertion, which already
            // registered it.
            Err(e) if e.is(Sentinel::AssertionUsed) => {}
            Err(e) => return Err(e.into()),
            Ok(reg) => post = reg.entitlement.trim().to_owned(),
        }
        if post.is_empty() {
            let acct = self.tok.account.canonical_account_id().to_owned();
            if !acct.is_empty()
                && let Ok(r) = self
                    .lc
                    .refresh_entitlement(&ctx, Some(&self.id), &acct, SystemTime::now())
                    .await
            {
                post = r.entitlement.trim().to_owned();
            }
        }
        if !post.is_empty() {
            self.tok.entitlement = post.as_str().into();
            let _ = call(
                &self.home,
                &json!({"op": "entitlement.set", "token": post}),
                None,
            );
        }
        self.save_login(mesh_id)
    }

    /// `saveLogin`: login.json, mode 0600.
    pub(super) fn save_login(&self, mesh_id: &str) -> Result<(), Failure> {
        let v = Json::Object(vec![
            ("loginUrl".into(), Json::String(self.lc.url.clone())),
            ("sub".into(), Json::String(self.tok.account.sub.clone())),
            ("email".into(), Json::String(self.tok.account.email.clone())),
            ("meshId".into(), Json::String(mesh_id.to_owned())),
        ]);
        self.home
            .write_json(LOGIN_FILE, &v, 0o600)
            .map_err(|e| Failure::Msg(e.to_string()))
    }

    /// `relayContext`: the entitlement the joiner's relay dials carry: a relay-allowed token, else the account-scoped
    /// onboarding token, else none.
    pub(super) fn relay_entitlement(&self) -> Option<String> {
        let mut fallback = None;
        for tok in [
            self.tok.entitlement.to_string(),
            load_entitlement_token(Some(&self.home)),
        ] {
            let tok = tok.trim();
            if tok.is_empty() {
                continue;
            }
            if !entitlement_refuses_relay(tok) {
                return Some(tok.to_owned());
            }
            if fallback.is_none() {
                fallback = Some(tok.to_owned());
            }
        }
        fallback
    }

    /// `startDaemon`: a failed start is `goat2-pen up failed` after the start's own line.
    fn start_daemon(&mut self) -> Result<(), Failure> {
        if (self.setup.start)(&self.home, &self.start, self.err) != 0 {
            return Err("goat2-pen up failed".into());
        }
        Ok(())
    }

    /// Whether the HTTP error `e` is the registry's refusal of an expired assertion.
    fn expired_answer(e: &Failure) -> bool {
        matches!(e, Failure::Client(ClientError::Http(HTTPError { body, .. })) if body.contains("expired"))
    }
}
