//! Images of another live thread on this host: what shows, and what stays refused.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_contracts::{
    EngineConfig, EngineDriver, EngineRef, FollowUpMode, ThreadCreated, ThreadId, ThreadKind,
};

use crate::assets::{AssetError, AssetService};
use crate::files::file_io::FileFailure;
use crate::store::{LaneAStore, ThreadStore};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89";
const SVG: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"16\" height=\"16\"></svg>";
const BRAIN: &str = "01234567-89ab-cdef-0123-456789abcdef";
const OTHER_BRAIN: &str = "fedcba98-7654-3210-fedc-ba9876543210";

struct Fixture {
    _dir: tempfile::TempDir,
    base: PathBuf,
    data: PathBuf,
    store: Arc<LaneAStore>,
    assets: AssetService,
    viewer: ThreadId,
    other: ThreadId,
}

impl Fixture {
    fn new() -> Self {
        Self::in_dir(tempfile::tempdir().unwrap())
    }

    fn in_dir(dir: tempfile::TempDir) -> Self {
        let base = std::fs::canonicalize(dir.path()).unwrap();
        let data = base.join("goat2-data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(base.join("repo")).unwrap();
        let (store, _) = LaneAStore::open(&data).unwrap();
        let store = Arc::new(store);
        let assets = AssetService::new(data.join("threads"), store.clone(), Some(data.clone()));
        let fixture = Self {
            _dir: dir,
            base,
            data,
            store,
            assets,
            viewer: ThreadId::new("thr-viewer"),
            other: ThreadId::new("thr-other"),
        };
        fixture.create(&fixture.viewer);
        fixture.create(&fixture.other);
        fixture
    }

    fn create(&self, id: &ThreadId) {
        let engine: EngineConfig = serde_json::from_value(serde_json::json!({
            "providerInstanceId": "antigravity-test",
            "modelSelection": {"instanceId": "antigravity-test", "model": "test"},
            "runtimeMode": "full-access",
            "cwd": self.base.join("repo").to_str().unwrap()
        }))
        .unwrap();
        let created = ThreadCreated {
            capability_ceiling: None,
            kind: ThreadKind::User,
            title: "test".into(),
            project_id: None,
            bot_id: None,
            parent: None,
            launched_by: None,
            side_chat_of: None,
            forked_from: None,
            engine_ref: Some(EngineRef {
                driver: EngineDriver::Antigravity,
                id: if *id == self.other {
                    OTHER_BRAIN
                } else {
                    BRAIN
                }
                .into(),
            }),
            workspace: None,
            client_request_id: None,
            request_hash: None,
            engine,
            follow_up_mode: FollowUpMode::Steer,
            bot_work_kind: None,
            google_workspace_connectors: None,
        };
        self.store.create(id, created).unwrap();
    }

    fn folder(&self, id: &ThreadId) -> PathBuf {
        self.data.join("threads").join(id.as_str())
    }

    fn cwd(&self) -> String {
        self.base.join("repo").to_str().unwrap().to_owned()
    }

    /// The token of the URL the viewer's chat gets for `path`.
    fn token(&self, cwd: &str, path: &str) -> Result<String, FileFailure> {
        self.assets
            .mint_workspace_asset(cwd, path, Some(&self.viewer))
            .map(|url| url.relative_url.split('/').nth(3).unwrap().to_owned())
    }

    fn shows(&self, cwd: &str, path: &str, content_type: &str, bytes: &[u8]) {
        let token = self
            .token(cwd, path)
            .unwrap_or_else(|e| panic!("{path} must show: {e:?}"));
        let served = self.assets.serve(&token).unwrap();
        assert_eq!(served.content_type, content_type, "{path}");
        assert_eq!(served.bytes, bytes, "{path}");
    }

    fn refuses(&self, path: &Path) {
        let path = path.to_str().unwrap();
        assert!(
            self.token(&self.cwd(), path).is_err(),
            "{path} must stay refused"
        );
        // The same file named below its working folder, as a client sends it.
        if let Some(short) = path.strip_prefix(&format!("{}/", self.base.display())) {
            let base = self.base.to_str().unwrap();
            assert!(
                self.token(base, short).is_err(),
                "{short} must stay refused"
            );
        }
    }
}

fn put(path: &Path, bytes: &[u8]) -> PathBuf {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
    path.to_owned()
}

#[test]
fn another_live_thread_s_images_show() {
    let f = Fixture::new();
    let blob = put(&f.folder(&f.other).join("blobs/att_1.png"), PNG);
    let made = put(&f.folder(&f.other).join("artifacts/charts/a.png"), PNG);
    let drawing = put(&f.folder(&f.other).join("artifacts/a.svg"), SVG);

    f.shows(&f.cwd(), blob.to_str().unwrap(), "image/png", PNG);
    f.shows(&f.cwd(), made.to_str().unwrap(), "image/png", PNG);
    f.shows(&f.cwd(), drawing.to_str().unwrap(), "image/svg+xml", SVG);
}

#[test]
fn a_path_shortened_below_the_working_folder_shows() {
    let f = Fixture::new();
    let base = f.base.to_str().unwrap().to_owned();
    for (id, name) in [(&f.other, "att_1.png"), (&f.viewer, "own.png")] {
        put(&f.folder(id).join("blobs").join(name), PNG);
        put(&f.folder(id).join("artifacts").join(name), PNG);
        for area in ["blobs", "artifacts"] {
            let short = format!("goat2-data/threads/{}/{area}/{name}", id.as_str());
            f.shows(&base, &short, "image/png", PNG);
        }
    }
}

#[test]
fn a_home_relative_path_shows() {
    let home = crate::files::paths::home_dir().expect("a home folder");
    let dir = tempfile::Builder::new()
        .prefix("goat2-thread-media-")
        .tempdir_in(&home)
        .unwrap();
    let name = dir.path().file_name().unwrap().to_str().unwrap().to_owned();
    let f = Fixture::in_dir(dir);
    put(&f.folder(&f.other).join("blobs/att_1.png"), PNG);
    let path = format!("~/{name}/goat2-data/threads/thr-other/blobs/att_1.png");
    f.shows(&f.cwd(), &path, "image/png", PNG);
}

#[test]
fn a_data_folder_reached_through_a_link_shows() {
    let f = Fixture::new();
    let files = ["blobs/att_1.png", "artifacts/charts/a.png"];
    for file in files {
        put(&f.folder(&f.other).join(file), PNG);
    }
    let link = f.base.join("moved");
    std::os::unix::fs::symlink(&f.data, &link).unwrap();
    let assets = AssetService::new(link.join("threads"), f.store.clone(), Some(link.clone()));
    for (root, file) in [&link, &f.data]
        .into_iter()
        .flat_map(|r| files.map(|n| (r, n)))
    {
        let path = root.join("threads/thr-other").join(file);
        let url = assets
            .mint_workspace_asset(&f.cwd(), path.to_str().unwrap(), Some(&f.viewer))
            .unwrap_or_else(|e| panic!("{}: {e:?}", path.display()));
        let token = url.relative_url.split('/').nth(3).unwrap();
        assert_eq!(assets.serve(token).unwrap().bytes, PNG);
    }
}

#[test]
fn everything_else_in_the_data_folder_stays_refused() {
    let f = Fixture::new();
    let other = f.folder(&f.other);
    let brain = f
        .data
        .join("providers/antigravity")
        .join(crate::assets::sha256_hex(b"antigravity-test"))
        .join("antigravity-acp/brain")
        .join(OTHER_BRAIN);
    // Real image bytes everywhere, so only the place can be the reason.
    for path in [
        other.join("shot.png"),
        other.join("card.png"),
        other.join("blobs/nested/shot.png"),
        other.join("blobs/.hidden.png"),
        other.join("logs/shot.png"),
        other.join("requests/shot.png"),
        other.join("blobs2/shot.png"),
        f.data.join("threads/shot.png"),
        f.data.join("secrets/shot.png"),
        f.data.join("secret-files/shot.png"),
        f.data.join("logs/shot.png"),
        f.data.join("settings/shot.png"),
        f.data.join("deleted-threads/thr-other/blobs/shot.png"),
        f.data.join("uploads/shot.png"),
        f.data.join("tool-output/shot.png"),
        f.data.join("agent-downloads/bucket/shot.png"),
        brain.join("shot.png"),
        // Secret names stay refused inside the folders that show.
        other.join("artifacts/.ssh/shot.png"),
        other.join("artifacts/id_ed25519.png"),
        other.join("artifacts/.env.png"),
        other.join("artifacts/.git/shot.png"),
        other.join("blobs/id_ed25519.png"),
        other.join("blobs/.env.png"),
        other.join("blobs/github-recovery-codes.png"),
    ] {
        f.refuses(&put(&path, PNG));
    }
    for path in [
        other.join("card.json"),
        other.join("goat.jsonl"),
        other.join("assets.json"),
        f.data.join("statev2.sqlite"),
        f.data.join("settings.json"),
        f.data.join("host.json"),
        f.data.join("provider-secrets.json"),
    ] {
        if !path.exists() {
            put(&path, b"{}");
        }
        f.refuses(&path);
        let reason = f.token(&f.cwd(), path.to_str().unwrap()).unwrap_err();
        assert_eq!(reason, FileFailure::WorkspacePathOutsideRoot, "{path:?}");
    }
    // A missing image reads like a refused one, so the answer does not say what exists.
    let missing = other.join("blobs/missing.png");
    let reason = f.token(&f.cwd(), missing.to_str().unwrap()).unwrap_err();
    assert_eq!(reason, FileFailure::WorkspacePathOutsideRoot);
    f.refuses(&other.join("blobs"));
    f.refuses(&other.join("artifacts"));
}

#[test]
fn files_that_are_not_what_they_say_stay_refused() {
    let f = Fixture::new();
    for area in ["blobs", "artifacts"] {
        let folder = f.folder(&f.other).join(area);
        f.refuses(&put(
            &folder.join("page.png"),
            b"<html><script>1</script></html>",
        ));
        f.refuses(&put(
            &folder.join("key.png"),
            b"-----BEGIN PRIVATE KEY-----\n",
        ));
        f.refuses(&put(&folder.join("db.png"), b"SQLite format 3\0"));
        f.refuses(&put(&folder.join("shot.jpg"), PNG));
        f.refuses(&put(&folder.join("empty.png"), b""));
        f.refuses(&put(&folder.join("page.html"), PNG));
        f.refuses(&put(&folder.join("notes.txt"), PNG));
    }
}

#[test]
fn links_and_parent_segments_never_lead_out() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let other = f.folder(&f.other);
    let (blobs, artifacts) = (other.join("blobs"), other.join("artifacts"));
    let shown = put(&blobs.join("att_1.png"), PNG);
    let made = put(&artifacts.join("a.png"), PNG);
    let secret = put(&f.data.join("secrets/shot.png"), PNG);
    let ssh = put(&f.base.join(".ssh/shot.png"), PNG);
    let outside = put(&f.base.join("outside/shot.png"), PNG);

    for (n, target) in [&secret, &ssh, &outside, &shown].into_iter().enumerate() {
        for folder in [&blobs, &artifacts] {
            let link = folder.join(format!("link{n}.png"));
            symlink(target, &link).unwrap();
            f.refuses(&link);
        }
        let folder = artifacts.join(format!("dir{n}"));
        symlink(target.parent().unwrap(), &folder).unwrap();
        f.refuses(&folder.join(target.file_name().unwrap()));
    }
    for folder in [&blobs, &artifacts] {
        let hard = folder.join("hard.png");
        std::fs::hard_link(&secret, &hard).unwrap();
        f.refuses(&hard);
        std::fs::remove_file(&hard).unwrap();
    }

    // A thread folder, or an image folder in it, that is itself a link.
    let linked = ThreadId::new("thr-linked");
    f.create(&linked);
    for area in ["blobs", "artifacts"] {
        let folder = f.folder(&linked).join(area);
        let _ = std::fs::remove_dir_all(&folder);
        symlink(outside.parent().unwrap(), &folder).unwrap();
        f.refuses(&folder.join("shot.png"));
    }

    let threads = f.data.join("threads");
    for path in [
        format!(
            "{}/thr-viewer/../thr-other/blobs/att_1.png",
            threads.display()
        ),
        format!("{}/../blobs/att_1.png", blobs.display()),
        format!("{}/../../../secrets/shot.png", blobs.display()),
        format!("{}/../../../secrets/shot.png", artifacts.display()),
    ] {
        f.refuses(Path::new(&path));
    }
    let base = f.base.to_str().unwrap();
    assert!(
        f.token(base, "repo/../goat2-data/threads/thr-other/blobs/att_1.png")
            .is_err()
    );
    f.shows(&f.cwd(), made.to_str().unwrap(), "image/png", PNG);
}

#[test]
fn both_threads_must_be_live() {
    let f = Fixture::new();
    let unknown = put(&f.data.join("threads/thr-unknown/blobs/shot.png"), PNG);
    f.refuses(&unknown);

    let blob = put(&f.folder(&f.other).join("blobs/att_1.png"), PNG);
    let made = put(&f.folder(&f.other).join("artifacts/a.png"), PNG);
    let missing = ThreadId::new("thr-missing");
    for path in [&blob, &made] {
        let path = path.to_str().unwrap();
        for viewer in [None, Some(&missing)] {
            assert!(
                f.assets
                    .mint_workspace_asset(&f.cwd(), path, viewer)
                    .is_err(),
                "{path} for {viewer:?}"
            );
        }
    }

    // A URL handed out earlier ends with the thread that owns the image.
    let tokens: Vec<String> = [&blob, &made]
        .map(|path| f.token(&f.cwd(), path.to_str().unwrap()).unwrap())
        .into();
    // The same files (same inode) come back, so only the missing thread can be the reason.
    let kept = [f.base.join("kept-blob"), f.base.join("kept-made")];
    for (path, kept) in [&blob, &made].into_iter().zip(&kept) {
        std::fs::rename(path, kept).unwrap();
    }
    f.store.delete(&f.other).unwrap();
    for ((token, path), kept) in tokens.iter().zip([&blob, &made]).zip(&kept) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::rename(kept, path).unwrap();
        assert_eq!(f.assets.serve(token).unwrap_err(), AssetError::Outside);
        f.refuses(path);
    }
}

#[test]
fn a_file_swapped_after_the_url_was_made_is_not_served() {
    let f = Fixture::new();
    let secret = put(&f.data.join("secrets/shot.png"), PNG);
    for area in ["blobs", "artifacts"] {
        let path = put(&f.folder(&f.other).join(area).join("att_1.png"), PNG);
        let token = f.token(&f.cwd(), path.to_str().unwrap()).unwrap();
        assert!(f.assets.serve(&token).is_ok());
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&secret, &path).unwrap();
        assert!(f.assets.serve(&token).is_err(), "{area}: a link");
        std::fs::remove_file(&path).unwrap();
        std::fs::hard_link(&secret, &path).unwrap();
        assert!(f.assets.serve(&token).is_err(), "{area}: a hard link");
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, b"<html></html>").unwrap();
        assert!(
            matches!(
                f.assets.serve(&token),
                Err(AssetError::Outside | AssetError::NotFound | AssetError::UnsupportedType)
            ),
            "{area}: other bytes"
        );
        std::fs::remove_file(&path).unwrap();
    }
}

fn say(f: &Fixture, id: &ThreadId, text: String) {
    use goat2_contracts::{
        AssistantMessagePhase, ItemCompleted, ItemId, LogEvent, MessageId, RunId, TurnItem,
        TurnItemBody, TurnItemStatus,
    };
    let item = LogEvent::ItemCompleted(Box::new(ItemCompleted {
        run_id: RunId::new("run-1"),
        item: TurnItem {
            id: ItemId::new("item-1"),
            thread_id: id.clone(),
            run_id: Some(RunId::new("run-1")),
            provider_thread_id: None,
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 1,
            status: TurnItemStatus::Completed,
            title: None,
            started_at: None,
            completed_at: None,
            updated_at: "2026-12-29T00:00:00Z".into(),
            body: TurnItemBody::AssistantMessage {
                phase: Some(AssistantMessagePhase::FinalAnswer),
                delivery: None,
                message_id: MessageId::new("a-1"),
                text,
                attachments: None,
                streaming: false,
            },
        },
        engine_locator: None,
        blob: None,
        full_item: None,
    }));
    f.store.append(id, vec![item]).unwrap();
}

#[test]
fn a_paired_machine_gets_only_images_the_reply_names_in_full() {
    let f = Fixture::new();
    let blobs = f.folder(&f.other).join("blobs");
    let artifacts = f.folder(&f.other).join("artifacts");
    let named = put(&blobs.join("named.png"), PNG);
    let made = put(&artifacts.join("named.png"), PNG);
    let unnamed = put(&blobs.join("unnamed.png"), PNG);
    let in_folder = put(&artifacts.join("unnamed.png"), PNG);
    say(
        &f,
        &f.viewer,
        format!(
            "![a]({}) ![b]({}) and the folder `{}`",
            named.display(),
            made.display(),
            artifacts.display()
        ),
    );
    let base = f.base.to_str().unwrap();
    // The thread's own images need no naming here, however the client spells them.
    for area in ["blobs", "artifacts"] {
        let own = put(&f.folder(&f.viewer).join(area).join("own.png"), PNG);
        let short = own.strip_prefix(&f.base).unwrap().to_str().unwrap();
        for (cwd, asked) in [(f.cwd().as_str(), own.to_str().unwrap()), (base, short)] {
            let peer = f.assets.mint_peer_workspace_asset(cwd, asked, &f.viewer);
            assert!(peer.is_ok(), "{asked}: {peer:?}");
        }
    }
    for (path, shows) in [
        (&named, true),
        (&made, true),
        (&unnamed, false),
        (&in_folder, false),
    ] {
        let short = path.strip_prefix(&f.base).unwrap().to_str().unwrap();
        for (cwd, asked) in [(f.cwd().as_str(), path.to_str().unwrap()), (base, short)] {
            let peer = f.assets.mint_peer_workspace_asset(cwd, asked, &f.viewer);
            assert_eq!(peer.is_ok(), shows, "{asked}");
            assert!(
                f.token(cwd, asked).is_ok(),
                "{asked} shows in the owner's app"
            );
        }
        let referenced = f
            .assets
            .mint_thread_referenced_media_file(path.to_str().unwrap(), &f.viewer);
        assert_eq!(referenced.is_ok(), shows, "{}", path.display());
    }
}

/// One small file of each kind, with the bytes its name promises.
const DOCUMENTS: &[(&str, &str, &[u8])] = &[
    ("report.pdf", "application/pdf", b"%PDF-1.7\n%ok\n"),
    (
        "clip.mp4",
        "video/mp4",
        b"\0\0\0\x18ftypisom\0\0\0\0isomiso2",
    ),
    (
        "clip.mov",
        "video/quicktime",
        b"\0\0\0\x14ftypqt  \0\0\0\0qt  ",
    ),
    (
        "clip.webm",
        "video/webm",
        b"\x1a\x45\xdf\xa3\x42\x82\x84webm",
    ),
    ("song.mp3", "audio/mpeg", b"ID3\x04\0\0\0\0\0\0"),
    ("voice.wav", "audio/wav", b"RIFF\x24\0\0\0WAVEfmt "),
    (
        "voice.m4a",
        "audio/mp4",
        b"\0\0\0\x18ftypM4A \0\0\0\0M4A mp42",
    ),
    ("voice.flac", "audio/flac", b"fLaC\0\0\0\x22"),
    ("voice.ogg", "audio/ogg", b"OggS\0\x02\0\0OpusHead"),
];

#[test]
fn another_live_thread_s_video_audio_and_pdf_open() {
    let f = Fixture::new();
    let base = f.base.to_str().unwrap().to_owned();
    // The thread's own files open by the same rules.
    for id in [&f.other, &f.viewer] {
        for area in ["blobs", "artifacts"] {
            for (name, content_type, bytes) in DOCUMENTS {
                let path = put(&f.folder(id).join(area).join(name), bytes);
                f.shows(&f.cwd(), path.to_str().unwrap(), content_type, bytes);
                let short = path.strip_prefix(&f.base).unwrap().to_str().unwrap();
                f.shows(&base, short, content_type, bytes);
            }
        }
    }
}

#[test]
fn text_and_secrets_named_as_video_audio_or_pdf_stay_refused() {
    let f = Fixture::new();
    let disguised: [&[u8]; 10] = [
        // UTF-16 text as Windows writes it, and text that begins or goes on like a media header.
        b"\xff\xfeA\0P\0I\0_\0K\0E\0Y\0",
        b"\xfe\xff\0A\0P\0I\0_\0K\0E\0Y",
        b"ID3=abc secret=def and more text",
        b"def ftype_check(): return token",
        b"-----BEGIN PRIVATE KEY-----\nAAAA\n",
        b"API_TOKEN=abc\n",
        b"SQLite format 3\0",
        b"{\"token\":\"abc\"}",
        b"<html><script>1</script></html>",
        b"\n%PDF-1.7 after a blank line",
    ];
    for area in ["blobs", "artifacts"] {
        let folder = f.folder(&f.other).join(area);
        for (name, content_type, _) in DOCUMENTS {
            for bytes in disguised {
                f.refuses(&put(&folder.join(name), bytes));
            }
            f.refuses(&put(&folder.join(name), b""));
            // Another kind's real bytes do not count either.
            for (_, other_type, bytes) in DOCUMENTS {
                if other_type != content_type {
                    f.refuses(&put(&folder.join(name), bytes));
                }
            }
            std::fs::remove_file(folder.join(name)).unwrap();
        }
        f.refuses(&put(&folder.join("page.html"), b"<html></html>"));
        f.refuses(&put(&folder.join("notes.txt"), b"notes"));
        f.refuses(&put(&folder.join("data.zip"), b"PK\x03\x04"));
        // Real documents under the name of a secret.
        for name in ["github-recovery-codes.pdf", "id_ed25519.pdf"] {
            f.refuses(&put(&folder.join(name), DOCUMENTS[0].2));
        }
    }
    // A blob is served as raster media only.
    f.refuses(&put(&f.folder(&f.other).join("blobs/a.svg"), SVG));
}

#[test]
fn links_to_video_audio_and_pdf_stay_refused() {
    let f = Fixture::new();
    let secret = put(&f.data.join("secrets/report.pdf"), DOCUMENTS[0].2);
    f.refuses(&secret);
    for area in ["blobs", "artifacts"] {
        let folder = f.folder(&f.other).join(area);
        for (name, _, bytes) in DOCUMENTS {
            put(&folder.join(name), bytes);
        }
        // Under another name, in the same folder: not the file that was asked for.
        put(&folder.join("real.png"), PNG);
        for (link, target) in [
            ("report.png", "report.pdf"),
            ("alias.png", "real.png"),
            ("alias.pdf", "report.pdf"),
            ("alias.mp4", "clip.mp4"),
        ] {
            std::os::unix::fs::symlink(folder.join(target), folder.join(link)).unwrap();
            f.refuses(&folder.join(link));
        }
        let hard = folder.join("hard.pdf");
        std::fs::hard_link(&secret, &hard).unwrap();
        f.refuses(&hard);
        std::fs::remove_file(&hard).unwrap();

        // Swapped after the URL was made.
        let path = folder.join("report.pdf");
        let token = f.token(&f.cwd(), path.to_str().unwrap()).unwrap();
        std::fs::write(&path, b"API_TOKEN=abc\n").unwrap();
        assert!(f.assets.serve(&token).is_err(), "{area}: other bytes");
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&secret, &path).unwrap();
        assert!(f.assets.serve(&token).is_err(), "{area}: a link");
    }
}

#[test]
fn a_paired_machine_gets_only_the_documents_the_reply_names() {
    let f = Fixture::new();
    for area in ["blobs", "artifacts"] {
        let folder = f.folder(&f.other).join(area);
        let named: Vec<PathBuf> = DOCUMENTS
            .iter()
            .map(|(name, _, bytes)| put(&folder.join(name), bytes))
            .collect();
        let links: Vec<String> = named
            .iter()
            .map(|path| format!("[file]({})", path.display()))
            .collect();
        say(&f, &f.viewer, links.join(" "));
        for path in &named {
            let peer =
                f.assets
                    .mint_peer_workspace_asset(&f.cwd(), path.to_str().unwrap(), &f.viewer);
            assert!(peer.is_ok(), "{}: {peer:?}", path.display());
            let unnamed = path.with_file_name(format!(
                "unnamed-{}",
                path.file_name().unwrap().to_str().unwrap()
            ));
            std::fs::copy(path, &unnamed).unwrap();
            let peer =
                f.assets
                    .mint_peer_workspace_asset(&f.cwd(), unnamed.to_str().unwrap(), &f.viewer);
            assert!(peer.is_err(), "{}", unnamed.display());
        }
    }
}

/// Only an image stands in for a tool's image: a PDF or a clip it viewed cannot be drawn in its place.
#[test]
fn a_tool_s_image_is_kept_when_the_viewed_file_is_no_image() {
    let f = Fixture::new();
    let blobs = f.folder(&f.viewer).join("blobs");
    let image = put(&blobs.join("own.png"), PNG);
    assert!(
        f.assets
            .can_serve_viewed_image_path(&f.viewer, image.to_str().unwrap())
    );
    for (name, _, bytes) in DOCUMENTS {
        let path = put(&blobs.join(name), bytes);
        let path = path.to_str().unwrap();
        assert!(
            !f.assets.can_serve_viewed_image_path(&f.viewer, path),
            "{name}"
        );
    }
}

/// An engine's image that lives in another thread is still copied into the thread that shows it, so
/// it outlives the other thread.
#[test]
fn a_tool_s_image_in_another_thread_is_still_copied() {
    let f = Fixture::new();
    let blob = put(&f.folder(&f.other).join("blobs/att_1.png"), PNG);
    let made = put(&f.folder(&f.other).join("artifacts/a.png"), PNG);
    for path in [&blob, &made] {
        let path = path.to_str().unwrap();
        assert!(!f.assets.can_serve_viewed_image_path(&f.viewer, path));
    }
}

#[test]
fn folder_names_in_another_case_stay_refused() {
    let f = Fixture::new();
    put(&f.folder(&f.other).join("blobs/att_1.png"), PNG);
    // On a disk that tells case apart these are other files, on one that does not the same file.
    for path in ["THR-OTHER/blobs/att_1.png", "thr-other/BLOBS/att_1.png"] {
        f.refuses(&put(&f.data.join("threads").join(path), PNG));
    }
}
