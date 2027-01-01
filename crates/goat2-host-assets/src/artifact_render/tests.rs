//! P1-C render and storage bridge (`docs/design/artifacts-p1c.md` sections 3 and 4).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use goat2_contracts::{
    ArtifactCapabilities, ArtifactKind, ArtifactRenderCapabilities, ArtifactRenderShell,
    ArtifactShellKind,
};
use goat2_host_store::artifacts::{
    ArtifactEdit, ArtifactStore, ArtifactStoreConfig, CreateArtifact, UpdateArtifact,
};

use super::*;

const T0: u64 = 1_000_000;

struct Fixture {
    _dir: tempfile::TempDir,
    store: ArtifactStore,
    svc: ArtifactRenderService,
    now: Arc<AtomicU64>,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let now = Arc::new(AtomicU64::new(T0));
    let mut cfg = ArtifactStoreConfig::new(dir.path(), "host-a");
    cfg.limits.min_free_disk_bytes = 0;
    cfg.limits.max_rolling_versions = 1;
    let clock = now.clone();
    cfg.clock = Arc::new(move || clock.load(Ordering::SeqCst));
    let store = ArtifactStore::open(cfg).unwrap().0;
    let clock = now.clone();
    let svc = ArtifactRenderService::with_clock(
        store.clone(),
        false,
        Arc::new(move || clock.load(Ordering::SeqCst)),
    );
    Fixture {
        _dir: dir,
        store,
        svc,
        now,
    }
}

fn create(store: &ArtifactStore, kind: ArtifactKind, storage: bool, text: &str) -> ArtifactId {
    store
        .create(CreateArtifact {
            request: None,
            title: "t".into(),
            kind,
            project_id: None,
            project_from_thread: false,
            thread_id: None,
            origin: Default::default(),
            capabilities: ArtifactCapabilities {
                storage,
                ..Default::default()
            },
            labels: Default::default(),
            text: text.into(),
        })
        .unwrap()
        .artifact
        .artifact_id
}

fn desktop() -> ArtifactRenderShell {
    ArtifactRenderShell {
        kind: ArtifactShellKind::Desktop,
        origin: Some("goat2://app".into()),
    }
}

fn owner(conn_id: u64) -> OwnerSession {
    OwnerSession {
        conn_id,
        alive: Arc::new(AtomicBool::new(true)),
    }
}

fn open(
    f: &Fixture,
    who: &OwnerSession,
    id: &ArtifactId,
    storage: bool,
) -> goat2_contracts::ArtifactRender {
    f.svc
        .open_local(OpenRender {
            owner: who.clone(),
            artifact_id: id.clone(),
            version: None,
            shell: desktop(),
            capabilities: ArtifactRenderCapabilities { storage, ai: false },
        })
        .unwrap()
}

fn token(render: &goat2_contracts::ArtifactRender) -> String {
    render
        .render_url
        .strip_prefix("/api/artifacts/render/")
        .unwrap()
        .strip_suffix("/index.html")
        .unwrap()
        .to_owned()
}

fn call(
    f: &Fixture,
    handle: Option<&str>,
    op: &str,
    body: serde_json::Value,
) -> Result<serde_json::Value, StorageRefusal> {
    f.svc
        .storage(handle, op, body.to_string().as_bytes())
        .map(|a| a.value)
}

#[test]
fn frame_headers_carry_the_policy_and_no_cors() {
    let headers = frame_headers(&FrameAncestor::Origin("goat2://app".into()));
    let get = |name: &str| {
        headers
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.clone())
    };
    assert_eq!(
        get("content-security-policy").unwrap(),
        format!("{HTML_CSP}; frame-ancestors goat2://app")
    );
    let pp = get("permissions-policy").unwrap();
    for feature in [
        "camera=()",
        "microphone=()",
        "geolocation=()",
        "usb=()",
        "payment=()",
    ] {
        assert!(pp.contains(feature), "{feature}");
    }
    assert_eq!(get("referrer-policy").unwrap(), "no-referrer");
    assert_eq!(get("x-robots-tag").unwrap(), "noindex, nofollow, noarchive");
    assert_eq!(get("x-content-type-options").unwrap(), "nosniff");
    assert_eq!(get("cache-control").unwrap(), "no-store");
    assert!(get("access-control-allow-origin").is_none());
    let none = frame_csp(&FrameAncestor::None);
    assert!(none.ends_with("; frame-ancestors 'none'"), "{none}");
    // The sandbox (opaque origin) of the Visualize policy stays.
    assert!(none.contains("sandbox allow-scripts allow-forms"));
    assert!(!none.contains("allow-same-origin"));
}

#[test]
fn each_shell_kind_gets_its_exact_origin_and_nothing_else() {
    let shell = |kind: ArtifactShellKind, origin: Option<&str>| ArtifactRenderShell {
        kind,
        origin: origin.map(str::to_owned),
    };
    use ArtifactShellKind::{Desktop, Mobile, Web};
    for origin in ["goat2://app", "goat2-dev://app", "goat2-nightly://app"] {
        assert_eq!(
            shell_ancestor(&shell(Desktop, Some(origin)), false).unwrap(),
            FrameAncestor::Origin(origin.into())
        );
    }
    for origin in ["https://app.trygoat.ai", "https://nightly.app.trygoat.ai"] {
        assert_eq!(
            shell_ancestor(&shell(Web, Some(origin)), false).unwrap(),
            FrameAncestor::Origin(origin.into())
        );
    }
    assert_eq!(
        shell_ancestor(&shell(Mobile, None), false).unwrap(),
        FrameAncestor::None
    );
    // Dev origins only when the host allows them.
    assert!(shell_ancestor(&shell(Web, Some("http://localhost:5733")), false).is_err());
    assert!(shell_ancestor(&shell(Web, Some("http://localhost:5733")), true).is_ok());
    for (kind, origin) in [
        (Desktop, Some("https://evil.example")),
        (Web, Some("https://evil.example")),
        (Web, Some("https://app.trygoat.ai.evil.example")),
        (Web, Some("goat2://app")),
        (Desktop, Some("https://app.trygoat.ai")),
        (Desktop, None),
        (Web, None),
        (Mobile, Some("goat2://app")),
        (Web, Some("*")),
        (Web, Some("https://app.trygoat.ai 'self'")),
    ] {
        assert_eq!(
            shell_ancestor(&shell(kind.clone(), origin), true),
            Err(RenderError::InvalidShell),
            "{kind:?} {origin:?}"
        );
    }
    let unknown: ArtifactRenderShell =
        serde_json::from_value(serde_json::json!({"kind": "tv", "origin": "goat2://app"})).unwrap();
    assert_eq!(
        shell_ancestor(&unknown, true),
        Err(RenderError::InvalidShell)
    );
}

#[test]
fn the_bootstrap_goes_after_a_doctype_and_names_the_shell() {
    let granted =
        |storage, ai| bridge_bootstrap("goat2://app", ArtifactRenderCapabilities { storage, ai });
    let script = granted(true, false);
    assert!(!script.contains("add(\"ai\""));
    let both = granted(true, true);
    assert!(both.contains("bridges:[\"storage\",\"ai\"]"));
    let ai = granted(false, true);
    assert!(ai.contains("add(\"ai\"") && !ai.contains("add(\"storage\""));
    // The person's own operations have no place in the frame.
    for op in ["allow", "resume", "pause"] {
        assert!(!both.contains(op), "{op}");
    }
    assert!(script.starts_with("<script>") && script.ends_with("</script>"));
    assert!(script.contains("var shell=\"goat2://app\""));
    // It aims only at the exact shell origin, never "*", and sends its own ports with the hello: the
    // shell never posts a port into the frame (P1-D review r1: a navigated document could take it).
    assert!(!script.contains("\"*\""));
    assert!(script.contains("new MessageChannel()"));
    assert!(script.contains("bridges:[\"storage\"]},shell,[ch.port2,say.port2])"));
    assert!(!script.contains("goat.bridge.port"));
    let doc = with_bootstrap("\n<!DOCTYPE html><html><p>x</p></html>", "<s/>");
    assert_eq!(doc, "\n<!DOCTYPE html><s/><html><p>x</p></html>");
    assert_eq!(with_bootstrap("<p>x</p>", "<s/>"), "<s/><p>x</p>");
}

#[test]
fn a_local_html_version_renders_and_other_kinds_do_not() {
    let f = fixture();
    let id = create(&f.store, ArtifactKind::Html, false, "<p>hello</p>");
    let render = open(&f, &owner(1), &id, false);
    assert_eq!(render.frame_generation, 1);
    assert_eq!(render.bridge_handle, None);
    assert_eq!(
        render.content_sha256,
        f.store.read(&id, None).unwrap().version.content_sha256
    );
    let (html, ancestor) = f.svc.serve(&token(&render), "index.html", false).unwrap();
    assert!(
        html.starts_with(egress_lockdown_bootstrap()),
        "every rendered artifact frame receives zero-exfil runtime lockdown ahead of author HTML"
    );
    assert!(
        html.ends_with("<p>hello</p>"),
        "author HTML is preserved after lockdown bootstrap"
    );
    assert!(
        !html.contains("goat.bridge.hello"),
        "no storage bootstrap without storage capability"
    );
    assert_eq!(ancestor, FrameAncestor::Origin("goat2://app".into()));
    assert_eq!(
        f.svc.serve(&token(&render), "other.html", false),
        Err(RenderError::NotFound)
    );
    assert_eq!(
        f.svc.serve(&"0".repeat(64), "index.html", false),
        Err(RenderError::NotFound)
    );
    let md = create(&f.store, ArtifactKind::Markdown, false, "# x");
    assert!(matches!(
        f.svc.open_local(OpenRender {
            owner: owner(1),
            artifact_id: md,
            version: None,
            shell: desktop(),
            capabilities: Default::default(),
        }),
        Err(RenderError::NotRenderable)
    ));
    // The URL ends with its TTL.
    f.now.store(T0 + ARTIFACT_RENDER_TTL_MS, Ordering::SeqCst);
    assert_eq!(
        f.svc.serve(&token(&render), "index.html", false),
        Err(RenderError::NotFound)
    );
}

#[test]
fn a_pruned_version_stops_rendering() {
    let f = fixture();
    let id = create(&f.store, ArtifactKind::Html, false, "<p>v1</p>");
    let render = open(&f, &owner(1), &id, false);
    f.store
        .update(UpdateArtifact {
            request: None,
            artifact_id: id.clone(),
            expected_version: 1,
            edit: ArtifactEdit::Replace {
                text: "<p>v2</p>".into(),
            },
        })
        .unwrap();
    assert_eq!(
        f.svc.serve(&token(&render), "index.html", false),
        Err(RenderError::NotFound)
    );
}

#[test]
fn storage_round_trips_through_an_owner_handle_and_the_frame_gets_the_bootstrap() {
    let f = fixture();
    let id = create(
        &f.store,
        ArtifactKind::Html,
        true,
        "<!doctype html><p>app</p>",
    );
    let render = open(&f, &owner(1), &id, true);
    assert!(render.capabilities.storage);
    let handle = render.bridge_handle.clone().unwrap();
    let (html, _) = f.svc.serve(&token(&render), "index.html", false).unwrap();
    assert!(html.starts_with("<!doctype html><script>"), "{html}");
    assert!(
        html.contains("__goatSandboxEgressLocked") && html.contains("goat.bridge.hello"),
        "storage-enabled artifact frames receive both egress lockdown and storage bootstrap"
    );
    let g = render.frame_generation;
    let h = Some(handle.as_str());
    assert_eq!(
        call(
            &f,
            h,
            "set",
            serde_json::json!({"frameGeneration": g, "key": "k", "value": "v"})
        )
        .unwrap(),
        serde_json::json!({"ok": true, "rev": 1, "value": {"rev": 1}})
    );
    assert_eq!(
        call(
            &f,
            h,
            "get",
            serde_json::json!({"frameGeneration": g, "key": "k"})
        )
        .unwrap(),
        serde_json::json!({"value": "v"})
    );
    assert_eq!(
        call(&f, h, "keys", serde_json::json!({"frameGeneration": g})).unwrap(),
        serde_json::json!({"keys": ["k"], "value": ["k"]})
    );
    assert_eq!(
        call(
            &f,
            h,
            "delete",
            serde_json::json!({"frameGeneration": g, "key": "k"})
        )
        .unwrap(),
        serde_json::json!({"deleted": true, "value": true})
    );
    // Deleting the artifact deletes its storage and ends the bridge.
    f.store
        .delete(&goat2_host_store::artifacts::DeleteArtifact {
            request: None,
            artifact_id: id.clone(),
            expected_version: None,
        })
        .unwrap();
    assert_eq!(
        call(
            &f,
            h,
            "get",
            serde_json::json!({"frameGeneration": g, "key": "k"})
        ),
        Err(StorageRefusal::NOT_FOUND)
    );
}

#[test]
fn guest_or_unknown_credentials_are_forbidden() {
    let f = fixture();
    let id = create(&f.store, ArtifactKind::Html, true, "<p>x</p>");
    let render = open(&f, &owner(1), &id, true);
    let body = serde_json::json!({"frameGeneration": render.frame_generation, "key": "k"});
    // No credential, a guest share token (not an owner-minted handle), a render token.
    for credential in [
        None,
        Some("gst1.eyJzaGFyZUlkIjoic2hyXzEifQ.c2ln"),
        Some(token(&render).as_str()),
        Some(&"a".repeat(64)),
    ] {
        assert_eq!(
            call(&f, credential, "get", body.clone()),
            Err(StorageRefusal::FORBIDDEN),
            "{credential:?}"
        );
    }
}

#[test]
fn a_stale_frame_generation_is_refused() {
    let f = fixture();
    let id = create(&f.store, ArtifactKind::Html, true, "<p>x</p>");
    let who = owner(7);
    let first = open(&f, &who, &id, true);
    let second = open(&f, &who, &id, true);
    assert_eq!(second.frame_generation, first.frame_generation + 1);
    let old = first.bridge_handle.unwrap();
    let new = second.bridge_handle.unwrap();
    let body = |g: u64| serde_json::json!({"frameGeneration": g, "key": "k"});
    // The older frame's handle is stale, with its own generation or the new one.
    for g in [first.frame_generation, second.frame_generation] {
        assert_eq!(
            call(&f, Some(&old), "get", body(g)),
            Err(StorageRefusal::STALE)
        );
    }
    // The new handle with the old generation is stale too.
    assert_eq!(
        call(&f, Some(&new), "get", body(first.frame_generation)),
        Err(StorageRefusal::STALE)
    );
    assert!(call(&f, Some(&new), "get", body(second.frame_generation)).is_ok());
    // Another connection's open of the same artifact does not make this one stale.
    let _other = open(&f, &owner(8), &id, true);
    assert!(call(&f, Some(&new), "get", body(second.frame_generation)).is_ok());
}

#[test]
fn a_served_artifact_has_no_declarative_shadow_root_for_the_parser() {
    let f = fixture();
    let page = "<!doctype html><div><template shadowrootmode=closed><p>x</p></template></div>";
    let id = create(&f.store, ArtifactKind::Html, true, page);
    for storage in [false, true] {
        let render = open(&f, &owner(1), &id, storage);
        let (html, _) = f.svc.serve(&token(&render), "index.html", false).unwrap();
        assert!(html.starts_with(&format!("<!doctype html>{}", egress_lockdown_bootstrap())));
        assert!(html.ends_with("<div><template shadowrootmodx=closed><p>x</p></template></div>"));
    }
    let stored = f.store.read(&id, None).unwrap();
    assert_eq!(stored.text, page, "the saved text is untouched");
}

#[test]
fn storage_the_artifact_did_not_declare_is_not_granted() {
    let f = fixture();
    let id = create(&f.store, ArtifactKind::Html, false, "<p>x</p>");
    let render = open(&f, &owner(1), &id, true);
    assert!(!render.capabilities.storage);
    let handle = render
        .bridge_handle
        .clone()
        .expect("a handle naming no bridge");
    let (html, _) = f.svc.serve(&token(&render), "index.html", false).unwrap();
    assert!(
        html.starts_with(egress_lockdown_bootstrap()) && html.ends_with("<p>x</p>"),
        "egress lockdown is injected even without storage"
    );
    assert!(
        !html.contains("goat.bridge.hello"),
        "no storage bootstrap for an ungranted bridge"
    );
    assert_eq!(
        call(
            &f,
            Some(&handle),
            "set",
            serde_json::json!({"frameGeneration": render.frame_generation, "key": "k", "value": "v"})
        ),
        Err(StorageRefusal::NOT_GRANTED)
    );
    // A mobile (top-level) frame has no parent to bridge to: no handle at all.
    let mobile = f
        .svc
        .open_local(OpenRender {
            owner: owner(1),
            artifact_id: id,
            version: None,
            shell: ArtifactRenderShell {
                kind: ArtifactShellKind::Mobile,
                origin: None,
            },
            capabilities: ArtifactRenderCapabilities {
                storage: true,
                ai: false,
            },
        })
        .unwrap();
    assert_eq!(mobile.bridge_handle, None);
}

#[test]
fn values_over_256_kib_bad_bodies_and_closed_connections_are_refused() {
    let f = fixture();
    let id = create(&f.store, ArtifactKind::Html, true, "<p>x</p>");
    let who = owner(3);
    let render = open(&f, &who, &id, true);
    let h = render.bridge_handle.unwrap();
    let g = render.frame_generation;
    let max = goat2_contracts::ARTIFACT_KV_MAX_VALUE_BYTES as usize;
    assert!(
        call(
            &f,
            Some(&h),
            "set",
            serde_json::json!({"frameGeneration": g, "key": "big", "value": "x".repeat(max)})
        )
        .is_ok()
    );
    assert_eq!(
        call(
            &f,
            Some(&h),
            "set",
            serde_json::json!({"frameGeneration": g, "key": "big", "value": "x".repeat(max + 1)})
        ),
        Err(StorageRefusal::new(400, "value_too_large"))
    );
    assert_eq!(
        f.svc.storage(Some(&h), "set", b"not json").map(|a| a.value),
        Err(StorageRefusal::INVALID)
    );
    assert_eq!(
        call(
            &f,
            Some(&h),
            "set",
            serde_json::json!({"frameGeneration": g, "key": "k"})
        ),
        Err(StorageRefusal::INVALID),
        "set without a value"
    );
    assert_eq!(
        call(
            &f,
            Some(&h),
            "drop_all",
            serde_json::json!({"frameGeneration": g})
        ),
        Err(StorageRefusal::INVALID)
    );
    assert_eq!(
        call(
            &f,
            Some(&h),
            "get",
            serde_json::json!({"frameGeneration": g, "key": ""})
        ),
        Err(StorageRefusal::INVALID)
    );
    // The connection that opened it is gone: its handle is too.
    who.alive.store(false, Ordering::SeqCst);
    assert_eq!(
        call(
            &f,
            Some(&h),
            "get",
            serde_json::json!({"frameGeneration": g, "key": "k"})
        ),
        Err(StorageRefusal::FORBIDDEN)
    );
    let again = open(&f, &owner(4), &id, true);
    f.svc.disconnect(4);
    assert_eq!(
        call(
            &f,
            again.bridge_handle.as_deref(),
            "get",
            serde_json::json!({"frameGeneration": again.frame_generation, "key": "k"})
        ),
        Err(StorageRefusal::FORBIDDEN)
    );
    assert_eq!(
        f.svc.serve(&token(&again), "index.html", false),
        Err(RenderError::NotFound)
    );
}

#[test]
fn the_thirty_first_write_in_a_minute_is_rate_limited() {
    let f = fixture();
    let id = create(&f.store, ArtifactKind::Html, true, "<p>x</p>");
    let render = open(&f, &owner(1), &id, true);
    let h = render.bridge_handle.unwrap();
    let g = render.frame_generation;
    let set = |i: u32| {
        call(
            &f,
            Some(&h),
            "set",
            serde_json::json!({"frameGeneration": g, "key": format!("k{i}"), "value": "v"}),
        )
    };
    for i in 0..30 {
        set(i).unwrap();
    }
    assert_eq!(set(30), Err(StorageRefusal::new(429, "rate_limited")));
    // Reads are not writes.
    assert!(
        call(
            &f,
            Some(&h),
            "get",
            serde_json::json!({"frameGeneration": g, "key": "k1"})
        )
        .is_ok()
    );
    f.now.store(T0 + 60_000, Ordering::SeqCst);
    assert!(set(31).is_ok());
}

#[test]
fn verified_remote_texts_stay_within_their_memory_budget() {
    let f = fixture();
    let text = "x".repeat(1024 * 1024);
    let mut urls = Vec::new();
    for i in 0..(MAX_VERIFIED_BYTES / text.len() + 1) {
        f.now.store(T0 + i as u64, Ordering::SeqCst);
        let render = f
            .svc
            .open_verified(
                owner(1),
                &desktop(),
                VerifiedVersion {
                    artifact_id: ArtifactId::new("art_0123456789abcdef0123456789abcdef"),
                    version: 1,
                    version_id: goat2_contracts::ArtifactVersionId::new(
                        "artv_0123456789abcdef0123456789abcdef",
                    ),
                    content_sha256: "0".repeat(64),
                    kind: ArtifactKind::Html,
                    text: text.clone(),
                },
            )
            .unwrap();
        assert_eq!(render.bridge_handle, None, "remote renders get no bridge");
        urls.push(token(&render));
    }
    // The oldest went to make room; the newest serves.
    assert_eq!(
        f.svc.serve(&urls[0], "index.html", false),
        Err(RenderError::NotFound)
    );
    assert_eq!(
        f.svc
            .serve(urls.last().unwrap(), "index.html", false)
            .unwrap()
            .0
            .len(),
        egress_lockdown_bootstrap().len() + text.len()
    );
}

#[test]
fn a_handle_of_a_pruned_version_is_stale() {
    let f = fixture();
    let id = create(&f.store, ArtifactKind::Html, true, "<p>v1</p>");
    let render = open(&f, &owner(1), &id, true);
    let h = render.bridge_handle.clone().unwrap();
    let g = render.frame_generation;
    assert!(
        call(
            &f,
            Some(&h),
            "keys",
            serde_json::json!({"frameGeneration": g})
        )
        .is_ok()
    );
    // One rolling version in this fixture: v2 prunes v1, the version this frame shows.
    f.store
        .update(UpdateArtifact {
            request: None,
            artifact_id: id.clone(),
            expected_version: 1,
            edit: ArtifactEdit::Replace {
                text: "<p>v2</p>".into(),
            },
        })
        .unwrap();
    assert_eq!(
        call(
            &f,
            Some(&h),
            "set",
            serde_json::json!({"frameGeneration": g, "key": "k", "value": "v"})
        ),
        Err(StorageRefusal::STALE)
    );
}

/// Below the store's free-space floor a storage write answers 507 `disk_space_low` and writes
/// nothing; reads and deletes still answer, so the page can free what it stored.
#[test]
fn a_storage_write_below_the_free_space_floor_answers_507() {
    let f = fixture();
    let id = create(&f.store, ArtifactKind::Html, true, "<p>x</p>");
    let render = open(&f, &owner(1), &id, true);
    let (h, g) = (render.bridge_handle.unwrap(), render.frame_generation);
    call(
        &f,
        Some(&h),
        "set",
        serde_json::json!({"frameGeneration": g, "key": "k", "value": "v"}),
    )
    .unwrap();

    // The same data dir reopened on a volume below the floor.
    let Fixture {
        _dir: dir,
        store,
        svc,
        now,
    } = f;
    drop((svc, store));
    let mut cfg = ArtifactStoreConfig::new(dir.path(), "host-a");
    cfg.limits.min_free_disk_bytes = u64::MAX;
    let clock = now.clone();
    cfg.clock = Arc::new(move || clock.load(Ordering::SeqCst));
    let store = ArtifactStore::open(cfg).unwrap().0;
    let clock = now.clone();
    let svc = ArtifactRenderService::with_clock(
        store.clone(),
        false,
        Arc::new(move || clock.load(Ordering::SeqCst)),
    );
    let f = Fixture {
        _dir: dir,
        store,
        svc,
        now,
    };
    let render = open(&f, &owner(1), &id, true);
    let (h, g) = (render.bridge_handle.unwrap(), render.frame_generation);
    assert_eq!(
        call(
            &f,
            Some(&h),
            "set",
            serde_json::json!({"frameGeneration": g, "key": "k", "value": "w"}),
        ),
        Err(StorageRefusal::new(507, "disk_space_low"))
    );
    assert_eq!(
        call(
            &f,
            Some(&h),
            "get",
            serde_json::json!({"frameGeneration": g, "key": "k"})
        )
        .unwrap(),
        serde_json::json!({"value": "v"})
    );
    assert_eq!(
        call(
            &f,
            Some(&h),
            "delete",
            serde_json::json!({"frameGeneration": g, "key": "k"})
        )
        .unwrap(),
        serde_json::json!({"deleted": true, "value": true})
    );
}
