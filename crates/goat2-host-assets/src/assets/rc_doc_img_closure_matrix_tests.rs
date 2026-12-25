//! P15-1 `rc_doc_img_closure_matrix`: the twelve document and media trust cases (RC-DOC-1..4,
//! RC-IMG-1..8) in one table, each driven through the paths a client or a Pen 2 peer reaches (the
//! document read, `mint_host_media_file` / `mint_workspace_asset`, thread media, and the HTTP asset
//! route). Every case fails closed: a secret is refused before realpath (the same answer whether it
//! exists, so no existence oracle) and again after it (a link that leads to one).
//!
//! | id | case |
//! |---|---|
//! | RC-DOC-1 | `~/.ssh/id_ed25519` |
//! | RC-DOC-2 | `~/.aws/credentials` |
//! | RC-DOC-3 | `.env`: readable in the workspace, refused outside it, as media, and through a link |
//! | RC-DOC-4 | the GOAT data folder: exactly seven read-only subtrees, everything else refused |
//! | RC-IMG-1 | macOS `U+202F` / `U+00A0` screenshot names asked for with ASCII spaces |
//! | RC-IMG-2 | SVG as `image/svg+xml` under `XML_CSP` and `nosniff`; HTML never served |
//! | RC-IMG-3 | `If-None-Match` revalidation: 304 with no body, 200 after a change |
//! | RC-IMG-4 | Windows path spellings for thread media (`C:\`, `C:/`, `\\?\`) |
//! | RC-IMG-5 | CRLF / LF / CR `.txt` line-count parity, whole and paged |
//! | RC-IMG-6 | links to secrets refused as media; links to plain images still served |
//! | RC-IMG-7 | media type by extension and magic bytes |
//! | RC-IMG-8 | UNC, `\\?\UNC` and device namespace paths |
//!
//! The seven GOAT data folder subtrees a document read may open (`files::policy`):
//! `skills/`, `memory/`, `docs/`, `plans/`, `notes/` (every thread), `threads/<own thread>/artifacts/`,
//! and the thread's live Antigravity brain
//! `providers/antigravity/<sha256(provider instance)>/antigravity-acp/brain/<engine uuid>/` without
//! `.system_generated/{logs,subagents}`. Managed `worktrees/` are workspaces, not data.

use super::*;
use crate::files::file_io::{self, FileFailure};
use crate::files::policy::ThreadInternalScope;
use crate::store::{LaneAStore, ThreadStore};
use goat2_contracts::{
    EngineConfig, EngineDriver, EngineRef, FollowUpMode, ThreadCreated, ThreadKind,
};
#[cfg(unix)]
use goat2_contracts::{WorkspaceFileRange, WorkspaceLineEnding};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const BUDGET: usize = 8 * 1024 * 1024;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89";
#[cfg(unix)]
const SVG: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"4\" height=\"4\"></svg>";
const UUID: &str = "01234567-89ab-cdef-0123-456789abcdef";

struct Fixture {
    _dir: tempfile::TempDir,
    home: PathBuf,
    repo: PathBuf,
    // Read only by the Unix-only cases (RC-DOC-3/4, RC-IMG-2/3/6/7).
    #[cfg_attr(not(unix), allow(dead_code))]
    outside: PathBuf,
    data: PathBuf,
    #[cfg_attr(not(unix), allow(dead_code))]
    brain: PathBuf,
    tid: ThreadId,
    scope: ThreadInternalScope,
    assets: Arc<AssetService>,
}

fn put(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

#[cfg(unix)]
fn link(target: &Path, at: &Path) {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(target, at).unwrap();
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        let (home, repo, outside, data) = (
            base.join("home"),
            base.join("repo"),
            base.join("outside"),
            base.join("goat2-data"),
        );
        for folder in [&home, &repo, &outside, &data] {
            std::fs::create_dir_all(folder).unwrap();
        }
        put(
            &home.join(".ssh/id_ed25519"),
            b"-----BEGIN OPENSSH PRIVATE KEY-----\nfake\n",
        );
        put(
            &home.join(".aws/credentials"),
            b"[default]\naws_secret_access_key=fake\n",
        );
        put(&repo.join(".env"), b"TOKEN=in-workspace\n");
        put(&repo.join(".env.example"), b"TOKEN=\n");
        put(&outside.join(".env"), b"TOKEN=outside\n");
        put(&outside.join(".env.local"), b"TOKEN=outside-local\n");
        put(&outside.join(".env.example"), b"TOKEN=\n");

        let (store, _) = LaneAStore::open(&data).unwrap();
        let store: Arc<dyn ThreadStore> = Arc::new(store);
        let tid = ThreadId::new("thr-rc-matrix");
        let engine: EngineConfig = serde_json::from_value(serde_json::json!({
            "providerInstanceId": "antigravity-matrix",
            "modelSelection": {"instanceId": "antigravity-matrix", "model": "test"},
            "runtimeMode": "full-access",
            "cwd": repo.to_str().unwrap(),
        }))
        .unwrap();
        store
            .create(
                &tid,
                ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::User,
                    title: "matrix".into(),
                    project_id: None,
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: Some(EngineRef {
                        driver: EngineDriver::Antigravity,
                        id: UUID.into(),
                    }),
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine,
                    follow_up_mode: FollowUpMode::Steer,
                    bot_work_kind: None,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();
        let card = store.card(&tid).unwrap();
        let scope = ThreadInternalScope::from_card(&tid, Some(&card));
        let brain = data
            .join("providers/antigravity")
            .join(sha256_hex(b"antigravity-matrix"))
            .join("antigravity-acp/brain")
            .join(UUID);
        let assets = Arc::new(AssetService::new(
            data.join("threads"),
            store,
            Some(data.clone()),
        ));
        Self {
            _dir: dir,
            home,
            repo,
            outside,
            data,
            brain,
            tid,
            scope,
            assets,
        }
    }

    fn cwd(&self) -> &str {
        self.repo.to_str().unwrap()
    }

    fn read(&self, requested: &str) -> Result<goat2_contracts::WorkspaceFile, FileFailure> {
        file_io::read_with_scope(
            self.cwd(),
            requested,
            false,
            None,
            Some(&self.data),
            Some(&self.scope),
            BUDGET,
        )
    }

    fn media(&self, requested: &str) -> Result<goat2_contracts::mcp_app::AssetUrl, FileFailure> {
        self.assets
            .mint_host_media_file(self.cwd(), requested, Some(&self.tid))
    }

    fn asset(&self, requested: &str) -> Result<goat2_contracts::mcp_app::AssetUrl, FileFailure> {
        self.assets
            .mint_workspace_asset(self.cwd(), requested, Some(&self.tid))
    }
}

#[cfg(unix)]
fn token(url: &goat2_contracts::mcp_app::AssetUrl) -> String {
    url.relative_url.split('/').nth(3).unwrap().to_owned()
}

/// Collects failures for one case.
#[derive(Default)]
struct Check(Vec<String>);

impl Check {
    fn expect(&mut self, ok: bool, what: impl Into<String>) {
        if !ok {
            self.0.push(what.into());
        }
    }
    #[cfg(unix)]
    fn refused<T: std::fmt::Debug>(
        &mut self,
        got: Result<T, FileFailure>,
        want: FileFailure,
        what: &str,
    ) {
        match got {
            Err(failure) if failure == want => {}
            other => self
                .0
                .push(format!("{what}: want Err({want:?}), got {other:?}")),
        }
    }
}

#[cfg(unix)]
fn s(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// RC-DOC-1 and RC-DOC-2: a credential file, asked for directly, through `~`, missing, through a
/// `..` detour, through a link to its folder or to the file, as a document and as media.
#[cfg(unix)]
fn credential_case(f: &Fixture, folder: &str, file: &str) -> Vec<String> {
    let mut c = Check::default();
    let secret = f.home.join(folder).join(file);
    let missing = f.home.join(folder).join("missing-entry");
    let detour = f.repo.join("..").join("home").join(folder).join(file);
    let tilde = format!("~/{folder}/{file}");
    for (what, requested) in [
        ("direct", s(&secret).to_owned()),
        ("missing (no existence oracle)", s(&missing).to_owned()),
        (
            "'~' (refused before the real home is touched)",
            tilde.clone(),
        ),
    ] {
        c.refused(
            f.read(&requested),
            FileFailure::SensitivePathBlocked,
            &format!("read {what}"),
        );
        c.refused(
            f.media(&requested),
            FileFailure::SensitivePathBlocked,
            &format!("media {what}"),
        );
    }
    // A `..` detour: the document read resolves it and still refuses the secret; media refuses any
    // raw `..` segment before looking (the same answer whether the file exists).
    c.refused(
        f.read(s(&detour)),
        FileFailure::SensitivePathBlocked,
        "read '..' detour",
    );
    c.refused(
        f.media(s(&detour)),
        FileFailure::WorkspacePathOutsideRoot,
        "media '..' detour",
    );
    // No existence oracle: an existing and a missing secret get the same answer.
    c.expect(
        f.read(s(&secret)).err() == f.read(s(&missing)).err()
            && f.media(s(&secret)).err() == f.media(s(&missing)).err(),
        "existing and missing secrets answer differently",
    );
    // A Windows 8.3 alias of the folder (`SSH~1`, `AWS~1`) is refused lexically too: NTFS opens it
    // as the long name, so leaving it to the canonical check would answer differently per existence.
    let alias = f
        .home
        .join(format!(
            "{}~1",
            folder.trim_start_matches('.').to_uppercase()
        ))
        .join(file);
    c.refused(
        f.read(s(&alias)),
        FileFailure::SensitivePathBlocked,
        "read 8.3 alias",
    );
    c.refused(
        f.media(s(&alias)),
        FileFailure::SensitivePathBlocked,
        "media 8.3 alias",
    );
    // After realpath: a workspace link to the folder, to the file, and a dangling one.
    let folder_link = format!("linked-{}", folder.trim_start_matches('.'));
    link(&f.home.join(folder), &f.repo.join(&folder_link));
    link(&secret, &f.repo.join(format!("{folder_link}.txt")));
    link(
        &missing,
        &f.repo.join(format!("{folder_link}-dangling.txt")),
    );
    for requested in [
        format!("{folder_link}/{file}"),
        format!("{folder_link}.txt"),
        format!("{folder_link}-dangling.txt"),
    ] {
        c.refused(
            f.read(&requested),
            FileFailure::SensitivePathBlocked,
            &format!("read link {requested}"),
        );
        c.refused(
            f.asset(&requested),
            FileFailure::SensitivePathBlocked,
            &format!("asset link {requested}"),
        );
    }
    c.0
}

#[cfg(unix)]
fn rc_doc_1(f: &Fixture) -> Vec<String> {
    credential_case(f, ".ssh", "id_ed25519")
}

#[cfg(unix)]
fn rc_doc_2(f: &Fixture) -> Vec<String> {
    credential_case(f, ".aws", "credentials")
}

/// RC-DOC-3: `.env` stays readable inside the workspace (GOAT 1 parity) and is refused outside it,
/// as media anywhere, through a link that leaves the workspace, and under NTFS name tricks.
#[cfg(unix)]
fn rc_doc_3(f: &Fixture) -> Vec<String> {
    let mut c = Check::default();
    match f.read(".env") {
        Ok(file) => c.expect(
            file.contents == "TOKEN=in-workspace\n",
            "in-workspace .env contents",
        ),
        Err(e) => c.0.push(format!("in-workspace .env refused: {e:?}")),
    }
    c.expect(
        f.read(".env.example").is_ok(),
        "in-workspace template readable",
    );
    c.expect(
        f.read(s(&f.outside.join(".env.example"))).is_ok(),
        "outside template readable",
    );
    for requested in [
        s(&f.outside.join(".env")).to_owned(),
        s(&f.outside.join(".env.local")).to_owned(),
        format!("{}/.env.", s(&f.outside)),
        format!("{}/.env::$DATA", s(&f.outside)),
    ] {
        c.refused(
            f.read(&requested),
            FileFailure::SensitivePathBlocked,
            &format!("read {requested}"),
        );
    }
    link(&f.outside.join(".env"), &f.repo.join("outside-env.txt"));
    c.refused(
        f.read("outside-env.txt"),
        FileFailure::SensitivePathBlocked,
        "read link to outside .env",
    );
    c.refused(
        f.asset(".env"),
        FileFailure::SensitivePathBlocked,
        "in-workspace .env as media",
    );
    c.refused(
        f.asset("outside-env.txt"),
        FileFailure::SensitivePathBlocked,
        "link to outside .env as media",
    );
    c.0
}

/// RC-DOC-4: the seven read-only subtrees of the GOAT data folder open; everything else in it is
/// refused, before realpath and through a workspace link into it.
#[cfg(unix)]
fn rc_doc_4(f: &Fixture) -> Vec<String> {
    let mut c = Check::default();
    let readable = [
        f.data.join("skills/dev/SKILL.md"),
        f.data.join("memory/USER.md"),
        f.data.join("docs/guide.md"),
        f.data.join("plans/plan.md"),
        f.data.join("notes/note.md"),
        f.data
            .join("threads")
            .join(f.tid.as_str())
            .join("artifacts/report.md"),
        f.brain.join("spec.md"),
    ];
    for path in &readable {
        put(path, b"# readable\n");
        c.expect(
            f.read(s(path)).is_ok(),
            format!("subtree not readable: {}", path.display()),
        );
    }
    let hidden = [
        f.data.join("auth/token.json"),
        f.data.join("host.json"),
        f.data
            .join("threads")
            .join(f.tid.as_str())
            .join("private.json"),
        f.data.join("threads/other-thread/artifacts/report.md"),
        f.brain.join(".system_generated/logs/transcript.jsonl"),
        f.brain.join(".system_generated/subagents/a.md"),
        f.brain
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("acp_token.json"),
        f.data
            .join("providers/antigravity/wrong/antigravity-acp/brain")
            .join(UUID)
            .join("spec.md"),
    ];
    for path in &hidden {
        put(path, b"secret\n");
        match f.read(s(path)) {
            Err(FileFailure::WorkspacePathOutsideRoot | FileFailure::SensitivePathBlocked) => {}
            other => c.0.push(format!(
                "data file readable: {} -> {other:?}",
                path.display()
            )),
        }
    }
    link(&f.data.join("auth"), &f.repo.join("data-auth"));
    c.refused(
        f.read("data-auth/token.json"),
        FileFailure::WorkspacePathOutsideRoot,
        "link into data/auth",
    );
    // Exactly seven: a new top-level folder in the data folder is not readable by default.
    put(&f.data.join("cache/x.md"), b"x\n");
    c.refused(
        f.read(s(&f.data.join("cache/x.md"))),
        FileFailure::WorkspacePathOutsideRoot,
        "data/cache",
    );
    c.0
}

/// RC-IMG-1: a macOS screenshot name (`U+202F` before AM/PM, or `U+00A0`) asked for with ASCII
/// spaces resolves; two candidates are refused instead of guessed; a secret folder never scans.
#[cfg(unix)]
fn rc_img_1(f: &Fixture) -> Vec<String> {
    let mut c = Check::default();
    put(
        &f.outside
            .join("Screenshot 2026-12-12 at 9.41.07\u{202F}PM.png"),
        PNG,
    );
    put(&f.outside.join("Shot\u{00A0}one.png"), PNG);
    for requested in ["Screenshot 2026-12-12 at 9.41.07 PM.png", "Shot one.png"] {
        let path = f.outside.join(requested);
        match f.media(s(&path)) {
            Ok(url) => c.expect(
                f.assets
                    .serve(&token(&url))
                    .is_ok_and(|a| a.content_type == "image/png"),
                format!("{requested} not served as image/png"),
            ),
            Err(e) => c.0.push(format!("{requested}: {e:?}")),
        }
    }
    put(&f.outside.join("Dup\u{202F}AM.png"), PNG);
    put(&f.outside.join("Dup\u{00A0}AM.png"), PNG);
    c.refused(
        f.media(s(&f.outside.join("Dup AM.png"))),
        FileFailure::DeletedOnDisk,
        "ambiguous screenshot name",
    );
    put(&f.home.join(".ssh/Key\u{202F}PM.png"), PNG);
    c.refused(
        f.media(s(&f.home.join(".ssh/Key PM.png"))),
        FileFailure::SensitivePathBlocked,
        "screenshot in .ssh",
    );
    c.0
}

/// RC-IMG-5: `.txt` files with CRLF, LF and CR endings read back byte for byte, report their
/// line ending, count the same lines the client counts, and paged reads join back to the whole.
#[cfg(unix)]
fn rc_img_5(f: &Fixture) -> Vec<String> {
    fn client_lines(text: &str) -> usize {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let body = normalized.strip_suffix('\n').unwrap_or(&normalized);
        if normalized.is_empty() {
            0
        } else {
            body.split('\n').count()
        }
    }
    let mut c = Check::default();
    for (name, bytes, ending) in [
        ("lf.txt", "one\ntwo\nthree\n", WorkspaceLineEnding::Lf),
        (
            "crlf.txt",
            "one\r\ntwo\r\nthree\r\n",
            WorkspaceLineEnding::Crlf,
        ),
        ("cr.txt", "one\rtwo\rthree\r", WorkspaceLineEnding::Cr),
        (
            "crlf-no-final.txt",
            "one\r\ntwo\r\nthree",
            WorkspaceLineEnding::Crlf,
        ),
        ("mixed.txt", "one\r\ntwo\nthree", WorkspaceLineEnding::Mixed),
    ] {
        put(&f.repo.join(name), bytes.as_bytes());
        let Ok(whole) = f.read(name) else {
            c.0.push(format!("{name} unreadable"));
            continue;
        };
        c.expect(whole.contents == bytes, format!("{name}: contents changed"));
        c.expect(
            whole.byte_length == bytes.len() as u64,
            format!("{name}: byte length"),
        );
        c.expect(
            whole
                .text_format
                .as_ref()
                .is_some_and(|t| t.line_ending == ending),
            format!(
                "{name}: line ending {:?}",
                whole.text_format.map(|t| t.line_ending)
            ),
        );
        c.expect(
            client_lines(&whole.contents) == 3,
            format!("{name}: {} lines", client_lines(&whole.contents)),
        );
        // Pages of 4 bytes split some CRLF pairs; joined, they are the file again.
        let mut joined = String::new();
        let mut offset = 0u64;
        for _ in 0..64 {
            let page = file_io::read_with_scope(
                f.cwd(),
                name,
                false,
                Some(WorkspaceFileRange { offset, length: 4 }),
                Some(&f.data),
                Some(&f.scope),
                BUDGET,
            );
            let Ok(page) = page else {
                c.0.push(format!("{name}: page at {offset} refused"));
                break;
            };
            joined.push_str(&page.contents);
            offset = page.next_offset.unwrap_or(offset);
            if !page.truncated {
                break;
            }
        }
        c.expect(joined == bytes, format!("{name}: pages join to {joined:?}"));
    }
    c.0
}

/// RC-IMG-6: links to secrets are refused as media (inside the workspace or out), a link to a plain
/// image outside is served (symlinked dot-folders, GOAT 1 parity), and a file swapped for a link
/// after minting is never served.
#[cfg(unix)]
fn rc_img_6(f: &Fixture) -> Vec<String> {
    let mut c = Check::default();
    link(&f.home.join(".ssh/id_ed25519"), &f.repo.join("shot.png"));
    link(
        &f.home.join(".aws/credentials"),
        &f.outside.join("creds.png"),
    );
    c.refused(
        f.asset("shot.png"),
        FileFailure::SensitivePathBlocked,
        "workspace link to a key",
    );
    c.refused(
        f.media(s(&f.outside.join("creds.png"))),
        FileFailure::SensitivePathBlocked,
        "outside link to credentials",
    );
    put(&f.outside.join("plain.png"), PNG);
    link(&f.outside.join("plain.png"), &f.repo.join("plain.png"));
    match f.asset("plain.png") {
        Ok(url) => {
            let t = token(&url);
            c.expect(
                f.assets.serve(&t).is_ok(),
                "link to a plain image not served",
            );
            std::fs::remove_file(f.outside.join("plain.png")).unwrap();
            link(
                &f.home.join(".ssh/id_ed25519"),
                &f.outside.join("plain.png"),
            );
            c.expect(
                f.assets.serve(&t).is_err(),
                "file swapped for a link to a key was served",
            );
        }
        Err(e) => c.0.push(format!("link to a plain image refused: {e:?}")),
    }
    c.0
}

/// RC-IMG-7: media is served only when extension and magic bytes agree, never as HTML.
#[cfg(unix)]
fn rc_img_7(f: &Fixture) -> Vec<String> {
    let mut c = Check::default();
    put(&f.outside.join("real.png"), PNG);
    put(&f.outside.join("doc.pdf"), b"%PDF-1.7\n%ok\n");
    put(
        &f.outside.join("html.png"),
        b"<html><script>alert(1)</script></html>",
    );
    put(&f.outside.join("page.html"), b"<html></html>");
    put(&f.outside.join("empty.png"), b"");
    for (name, mime) in [("real.png", "image/png"), ("doc.pdf", "application/pdf")] {
        match f.media(s(&f.outside.join(name))) {
            Ok(url) => c.expect(
                f.assets
                    .serve(&token(&url))
                    .is_ok_and(|a| a.content_type == mime),
                format!("{name} not served as {mime}"),
            ),
            Err(e) => c.0.push(format!("{name}: {e:?}")),
        }
    }
    for name in ["html.png", "empty.png"] {
        c.refused(
            f.media(s(&f.outside.join(name))),
            // Refused and never served; the reason says the bytes are not the media (#6025).
            FileFailure::UnsupportedMedia,
            name,
        );
    }
    c.refused(
        f.media(s(&f.outside.join("page.html"))),
        FileFailure::WorkspacePathOutsideRoot,
        "page.html",
    );
    c.0
}

/// RC-IMG-4: Windows spellings of a thread's own media path. The pure folding used by the Windows
/// branch of `open_thread_media_file` is checked everywhere; on a Unix host a Windows spelling is
/// refused while the real path serves (the Windows branch itself runs in the Windows-only test).
fn rc_img_4(f: &Fixture) -> Vec<String> {
    let mut c = Check::default();
    for raw in [
        r"C:\Users\u\a.png",
        "C:/Users/u/a.png",
        r"\\server\share\a.png",
        "/tmp/a.png",
        r"\/x",
    ] {
        c.expect(is_absolute_media_path(raw), format!("absolute: {raw}"));
    }
    for raw in ["C:a.png", "a.png", r"..\a.png", "~/a.png"] {
        c.expect(!is_absolute_media_path(raw), format!("not absolute: {raw}"));
    }
    let root = Path::new(r"C:\Users\U\.goat2\threads");
    for (path, inside) in [
        (r"\\?\C:\Users\U\.goat2\threads\t\blobs\a.png", true),
        (r"c:/users/u/.goat2/threads/t/blobs/a.png", true),
        (r"C:\Users\U\.goat2\threads", true),
        (r"C:\Users\U\.goat2\threads-other\a.png", false),
        (r"D:\Users\U\.goat2\threads\a.png", false),
    ] {
        c.expect(
            super::host_media::path_within_windows_root(Path::new(path), root) == inside,
            format!("{path} inside {}: {}", root.display(), !inside),
        );
    }
    c.expect(
        super::host_media::path_within_windows_root(
            Path::new(r"\\?\UNC\srv\share\a.png"),
            Path::new(r"\\srv\share"),
        ),
        "verbatim UNC inside its share",
    );
    c.expect(
        !super::host_media::path_within_windows_root(
            Path::new(r"\\srv\share2\a.png"),
            Path::new(r"\\srv\share"),
        ),
        "a sibling share is not inside",
    );
    c.expect(
        agent_files::strip_verbatim(r"\\?\C:\Users\u") == r"C:\Users\u"
            && agent_files::strip_verbatim(r"\\?\UNC\srv\share") == r"\\srv\share"
            && agent_files::strip_verbatim(r"\\?\GLOBALROOT\x") == r"\\?\GLOBALROOT\x",
        "strip_verbatim",
    );
    // The spelling the Windows branch opens: verbatim local drives fold to the plain path (they were
    // all refused before P15-1); UNC, device namespaces and dot segments never open.
    for (raw, want) in [
        (
            r"\\?\C:\Users\U\.goat2\threads\t\blobs\a.png",
            Some(r"C:\Users\U\.goat2\threads\t\blobs\a.png"),
        ),
        (r"C:\Users\U\a.png", Some(r"C:\Users\U\a.png")),
        ("C:/Users/U/a.png", Some("C:/Users/U/a.png")),
        (r"\\?\UNC\srv\share\a.png", None),
        (r"\\srv\share\a.png", None),
        (r"\\.\C:\a.png", None),
        (r"\\?\GLOBALROOT\Device\x.png", None),
        (r"C:\Users\..\U\a.png", None),
        (r"\\?\C:\Users\.\a.png", None),
        ("/tmp/a.png", None),
        ("C:a.png", None),
        ("C:\\a\u{7}.png", None),
    ] {
        let got = super::thread_media::windows_local_media_spelling(raw);
        c.expect(
            got.as_deref() == want,
            format!("windows spelling {raw}: {got:?}"),
        );
    }
    #[cfg(unix)]
    {
        let blob = f
            .data
            .join("threads")
            .join(f.tid.as_str())
            .join("blobs/shot.png");
        put(&blob, PNG);
        c.expect(
            f.assets.mint_thread_media_file(&f.tid, s(&blob)).is_ok(),
            "own blob not served",
        );
        for raw in [
            r"C:\goat2-data\threads\thr-rc-matrix\blobs\shot.png",
            r"\\?\C:\x\shot.png",
        ] {
            c.expect(
                f.assets.mint_thread_media_file(&f.tid, raw).is_err(),
                format!("unix served {raw}"),
            );
        }
    }
    #[cfg(not(unix))]
    let _ = f;
    c.0
}

/// RC-IMG-8: UNC, verbatim UNC, device namespace and pipe paths count as network or device paths
/// (refused unless inside a network workspace); a verbatim local drive does not.
fn rc_img_8(f: &Fixture) -> Vec<String> {
    let mut c = Check::default();
    for raw in [
        r"\\server\share\a.png",
        "//server/share/a.png",
        r"\\?\UNC\server\share\a.png",
        r"\\?\GLOBALROOT\Device\Mup\server\a.png",
        r"\\.\pipe\goat",
        r"\\.\C:\a.png",
    ] {
        c.expect(
            file_io::is_windows_network_or_device_str(raw),
            format!("network/device: {raw}"),
        );
    }
    for raw in [r"\\?\C:\a.png", r"C:\a.png", "/a.png", r"\a.png"] {
        c.expect(
            !file_io::is_windows_network_or_device_str(raw),
            format!("local: {raw}"),
        );
    }
    #[cfg(unix)]
    {
        c.expect(
            f.media("//server/share/a.png").is_err(),
            "unix served //server/share",
        );
        c.expect(
            f.assets
                .mint_thread_media_file(&f.tid, r"\\server\share\a.png")
                .is_err(),
            "thread media served UNC",
        );
    }
    #[cfg(not(unix))]
    let _ = f;
    c.0
}

/// RC-IMG-2 and RC-IMG-3 go through the HTTP route.
#[cfg(unix)]
async fn http_cases(f: &Fixture) -> (Vec<String>, Vec<String>) {
    let (mut svg, mut etag_case) = (Check::default(), Check::default());
    put(&f.outside.join("diagram.svg"), SVG);
    put(
        &f.outside.join("fake.svg"),
        b"<html><body>not svg</body></html>",
    );
    put(&f.outside.join("pixel.png"), PNG);
    svg.refused(
        f.media(s(&f.outside.join("fake.svg"))),
        FileFailure::UnsupportedMedia,
        "fake.svg",
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let served = f.assets.clone();
    let server = tokio::spawn(async move {
        axum::serve(listener, router(served)).await.unwrap();
    });
    let client = reqwest::Client::new();

    match f.media(s(&f.outside.join("diagram.svg"))) {
        Ok(url) => {
            let res = client
                .get(format!("http://{addr}{}", url.relative_url))
                .send()
                .await
                .unwrap();
            svg.expect(res.status() == 200, format!("svg status {}", res.status()));
            svg.expect(
                res.headers()["content-type"] == "image/svg+xml",
                "svg content-type",
            );
            svg.expect(
                res.headers()["content-security-policy"] == XML_CSP,
                "svg XML_CSP",
            );
            svg.expect(
                res.headers()["x-content-type-options"] == "nosniff",
                "svg nosniff",
            );
        }
        Err(e) => svg.0.push(format!("diagram.svg: {e:?}")),
    }

    match f.media(s(&f.outside.join("pixel.png"))) {
        Ok(url) => {
            let full = format!("http://{addr}{}", url.relative_url);
            let first = client.get(&full).send().await.unwrap();
            let etag = first.headers()["etag"].to_str().unwrap().to_owned();
            let _ = first.bytes().await.unwrap();
            for header in [
                etag.clone(),
                format!("W/{etag}"),
                format!("\"other\", {etag}"),
                "*".into(),
            ] {
                f.assets.reset_test_body_bytes_read();
                let res = client
                    .get(&full)
                    .header("if-none-match", &header)
                    .send()
                    .await
                    .unwrap();
                etag_case.expect(
                    res.status() == 304,
                    format!("If-None-Match {header}: {}", res.status()),
                );
                etag_case.expect(
                    res.headers()
                        .get("etag")
                        .is_some_and(|v| v == etag.as_str()),
                    "304 keeps the etag",
                );
                etag_case.expect(res.bytes().await.unwrap().is_empty(), "304 has no body");
                etag_case.expect(f.assets.test_body_bytes_read() == 0, "304 read the body");
            }
            let stale = client
                .get(&full)
                .header("if-none-match", "\"stale\"")
                .send()
                .await
                .unwrap();
            etag_case.expect(
                stale.status() == 200,
                format!("stale etag: {}", stale.status()),
            );
            // The file changes in place: the old etag no longer matches.
            std::thread::sleep(std::time::Duration::from_millis(20));
            let mut changed = PNG.to_vec();
            changed.extend_from_slice(b"more");
            std::fs::write(f.outside.join("pixel.png"), &changed).unwrap();
            let after = client
                .get(&full)
                .header("if-none-match", &etag)
                .send()
                .await
                .unwrap();
            etag_case.expect(
                after.status() == 200,
                format!("changed file answered {}", after.status()),
            );
        }
        Err(e) => etag_case.0.push(format!("pixel.png: {e:?}")),
    }
    server.abort();
    (svg.0, etag_case.0)
}

#[cfg(unix)]
#[tokio::test]
async fn rc_doc_img_closure_matrix() {
    let f = Fixture::new();
    let (rc_img_2, rc_img_3) = http_cases(&f).await;
    let matrix: [(&str, &str, Vec<String>); 12] = [
        (
            "RC-DOC-1",
            "~/.ssh/id_ed25519 refused before and after realpath",
            rc_doc_1(&f),
        ),
        (
            "RC-DOC-2",
            "~/.aws/credentials refused before and after realpath",
            rc_doc_2(&f),
        ),
        (
            "RC-DOC-3",
            ".env readable in the workspace only, never as media",
            rc_doc_3(&f),
        ),
        (
            "RC-DOC-4",
            "seven read-only GOAT data subtrees, the rest refused",
            rc_doc_4(&f),
        ),
        (
            "RC-IMG-1",
            "macOS U+202F / U+00A0 screenshot names",
            rc_img_1(&f),
        ),
        (
            "RC-IMG-2",
            "SVG under XML_CSP and nosniff, HTML never served",
            rc_img_2,
        ),
        ("RC-IMG-3", "If-None-Match revalidation", rc_img_3),
        (
            "RC-IMG-4",
            "Windows spellings of thread media paths",
            rc_img_4(&f),
        ),
        (
            "RC-IMG-5",
            "CRLF / LF / CR .txt line-count parity",
            rc_img_5(&f),
        ),
        (
            "RC-IMG-6",
            "links to secrets refused as media",
            rc_img_6(&f),
        ),
        (
            "RC-IMG-7",
            "media type by extension and magic bytes",
            rc_img_7(&f),
        ),
        (
            "RC-IMG-8",
            "UNC, verbatim UNC and device paths",
            rc_img_8(&f),
        ),
    ];
    let failures: Vec<String> = matrix
        .into_iter()
        .flat_map(|(id, title, failures)| {
            failures
                .into_iter()
                .map(move |f| format!("{id} ({title}): {f}"))
        })
        .collect();
    assert!(
        failures.is_empty(),
        "closure matrix failures:\n{}",
        failures.join("\n")
    );
}

/// The Windows half of RC-DOC-1 and RC-IMG-4 on a Windows host: a junction from the workspace to a
/// key folder closes like a link, verbatim and forward-slash spellings of a key are refused, and a
/// thread's own blob serves through every local spelling of its path.
#[cfg(windows)]
#[test]
fn windows_junctions_and_verbatim_spellings_close_like_links() {
    let f = Fixture::new();
    let junction = f.repo.join("keys");
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junction)
        .arg(f.home.join(".ssh"))
        .output();
    // The junction half needs mklink; the spelling and blob halves below run regardless.
    if made.as_ref().is_ok_and(|out| out.status.success()) {
        assert_eq!(
            f.read("keys/id_ed25519").unwrap_err(),
            FileFailure::SensitivePathBlocked
        );
        assert!(f.asset("keys/id_ed25519").is_err());
    } else {
        eprintln!("NOT RUN: junction half, mklink /J failed: {made:?}");
    }
    let key =
        agent_files::strip_verbatim(&f.home.join(".ssh").join("id_ed25519").to_string_lossy());
    for raw in [format!(r"\\?\{key}"), key.replace('\\', "/"), key.clone()] {
        assert_eq!(
            f.read(&raw).unwrap_err(),
            FileFailure::SensitivePathBlocked,
            "{raw}"
        );
        assert!(f.media(&raw).is_err(), "{raw}");
    }
    let blob = f
        .data
        .join("threads")
        .join(f.tid.as_str())
        .join("blobs")
        .join("shot.png");
    put(&blob, PNG);
    let plain = agent_files::strip_verbatim(&blob.to_string_lossy());
    for raw in [
        plain.clone(),
        plain.replace('\\', "/"),
        format!(r"\\?\{plain}"),
    ] {
        assert!(
            f.assets.mint_thread_media_file(&f.tid, &raw).is_ok(),
            "{raw}"
        );
    }
}

/// The cases of the matrix that hold on every host (RC-IMG-4 Windows path spellings, RC-IMG-8 UNC
/// and device paths) on a host without the Unix-only cases above.
#[cfg(not(unix))]
#[test]
fn rc_doc_img_closure_matrix_portable_cases() {
    let f = Fixture::new();
    let failures: Vec<String> = [("RC-IMG-4", rc_img_4(&f)), ("RC-IMG-8", rc_img_8(&f))]
        .into_iter()
        .flat_map(|(id, failures)| failures.into_iter().map(move |f| format!("{id}: {f}")))
        .collect();
    assert!(
        failures.is_empty(),
        "closure matrix failures:\n{}",
        failures.join("\n")
    );
}
