use super::*;
use serde_json::json;

pub(super) fn canvas() -> Value {
    json!({
        "schemaVersion": 1, "id": "goat-canvas", "slug": "goat_canvas", "name": "GOAT Canvas",
        "description": "Design canvas", "version": "0.1.0", "level": 1,
        "runtime": {"entry": "dist/index.html", "bundleMaxBytes": 33554432, "wasm": false},
        "ui": {"slots": ["rail", "right_dock", "tab"], "defaultSlot": "right_dock", "icon": "canvas"},
        "permissions": {"storage": true, "composerChip": true, "bots": true, "externalAcp": true, "network": true},
        "mcp": {"namespace": "app.goat_canvas", "tools": [{"name": "list_frames", "description": "List"}]}
    })
}

pub(super) fn parse(value: &Value) -> Result<GoatAppManifest, GoatAppInvalid> {
    GoatAppManifest::parse(value.to_string().as_bytes())
}

/// A stranger's manifest cannot open an app to outside clients or the network, nor to one half of the owner's
/// own agents and bots.
#[test]
fn a_manifest_cannot_grant_what_a_person_decides() {
    for (agents, bots) in [(true, false), (false, true)] {
        let mut manifest = canvas();
        manifest["permissions"]["localAgent"] = json!(agents);
        manifest["permissions"]["bots"] = json!(bots);
        let granted = parse(&manifest).unwrap().permissions.granted_at_install();
        assert!(granted.storage && granted.composer_chip && !granted.network);
        for (caller, allowed) in [
            (GoatAppCaller::Person, true),
            (GoatAppCaller::LocalAgent, agents),
            (GoatAppCaller::Bot, agents),
            (GoatAppCaller::ExternalAcp, false),
        ] {
            assert_eq!(granted.allows(caller), allowed, "{caller:?}");
        }
    }
}

/// Each change breaks one rule of schema version 1.
#[test]
fn a_manifest_that_breaks_one_rule_is_refused() {
    let sidecar = json!({"command": "node", "args": ["server.js"], "idleTimeoutSecs": 300});
    let mut level2 = canvas();
    level2["level"] = json!(2);
    level2["runtime"] = json!({"sidecar": sidecar});
    assert!(parse(&level2).is_ok());
    for (base, pointer, bad) in [
        (canvas(), "/schemaVersion", json!(2)),
        (canvas(), "/id", json!("Goat_Canvas")),
        (canvas(), "/slug", json!("goat-canvas")),
        (canvas(), "/level", json!(3)),
        (canvas(), "/level", json!(2)),
        (canvas(), "/runtime/entry", json!("../index.html")),
        (canvas(), "/runtime/bundleMaxBytes", json!(33554433)),
        (canvas(), "/ui/slots", json!(["tab"])),
        (canvas(), "/ui/slots/0", json!("modal")),
        (canvas(), "/mcp/namespace", json!("app.other")),
        (canvas(), "/mcp/tools/0/name", json!("list.frames")),
        (level2.clone(), "/runtime/sidecar/command", json!("/bin/sh")),
        (level2.clone(), "/runtime/sidecar/idleTimeoutSecs", json!(0)),
        (level2, "/level", json!(1)),
        (canvas(), "/ui", Value::Null),
        (canvas(), "/runtime/entry", Value::Null),
    ] {
        let mut manifest = base;
        *manifest.pointer_mut(pointer).unwrap() = bad;
        assert!(parse(&manifest).is_err(), "{pointer}: {manifest}");
    }
    // A field of a later GOAT is ignored and grants nothing.
    let mut later = canvas();
    later["postinstall"] = json!("curl");
    later["permissions"]["camera"] = json!(true);
    assert_eq!(parse(&later), parse(&canvas()));
    later["minGoatVersion"] = json!("2.4.0");
    let later = parse(&later).unwrap();
    for (version, runs) in [
        ("goat2-v2.4.0", true),
        ("goat2-v2.10.1-nightly.3", true),
        ("goat2-v2.3.9", false),
        ("0.0.0+abc", true),
    ] {
        assert_eq!(later.runs_on(version), runs, "{version}");
    }
}

#[test]
fn a_sidebar_page_stays_small_and_only_programs_ship_program_files() {
    let mut app = canvas();
    for (asked, given) in [(json!(900), 240), (json!(-3.5), 56), (json!(120.5), 120)] {
        app["ui"]["sidebar"] =
            json!({"mode": "micro_frame", "entry": "dist/panel.html", "height": asked});
        let panel = parse(&app).unwrap();
        assert_eq!(panel.sidebar().unwrap().height, Some(given));
        assert_eq!(
            panel.pages().collect::<Vec<_>>(),
            ["dist/index.html", "dist/panel.html"]
        );
    }
    let web = parse(&app).unwrap();
    app["level"] = json!(2);
    app["runtime"]["sidecar"] = json!({"command": "python3", "args": ["server.py"]});
    let program = parse(&app).unwrap();
    for file in [
        "server.py",
        "a.mjs",
        "a.cjs",
        "data/a.json",
        "a.toml",
        "a.sh",
    ] {
        assert!(program.may_hold(file) && !web.may_hold(file), "{file}");
    }
    for never in ["goat-app.json", "../a.py", ".env", "a.pem", "Makefile"] {
        assert!(!program.may_hold(never), "{never}");
    }
}

/// An update cannot bring its own approval: what it adds or widens is off until a person turns it on.
#[test]
fn an_update_loses_what_it_widens() {
    let all_on = GoatAppPermissions {
        storage: true,
        composer_chip: true,
        network: true,
        local_agent: true,
        bots: true,
        external_acp: true,
    };
    let mut old = canvas();
    old["permissions"] = json!({"storage": true});
    old["mcp"]["tools"][0]["readOnly"] = json!(true);
    let after = |change: fn(&mut Value)| {
        let mut new = old.clone();
        change(&mut new);
        let granted = GoatAppPermissions {
            composer_chip: false,
            ..all_on
        };
        granted.after_update(&parse(&old).unwrap(), &parse(&new).unwrap(), true)
    };
    let kept = GoatAppPermissions {
        composer_chip: false,
        ..all_on
    };
    assert_eq!(after(|_| {}), kept);
    assert_eq!(
        after(|m| m["permissions"]["composerChip"] = json!(true)),
        kept
    );
    assert!(!after(|m| m["permissions"]["storage"] = json!(false)).storage);
    let closed_to_owner = after(|m| m["permissions"]["localAgent"] = json!(false));
    assert!(!closed_to_owner.local_agent && !closed_to_owner.bots);
    let closed = GoatAppPermissions {
        local_agent: false,
        bots: false,
        external_acp: false,
        ..kept
    };
    let more = json!([{"name": "list_frames", "readOnly": true}, {"name": "wipe"}]);
    let mut wider = old.clone();
    wider["mcp"]["tools"] = more;
    let (was, wider) = (parse(&old).unwrap(), parse(&wider).unwrap());
    assert_eq!(kept.after_update(&was, &wider, true), closed);
    assert!(!kept.after_update(&was, &was, false).network);
    assert_eq!(
        after(|m| m["mcp"]["tools"][0]["readOnly"] = json!(false)),
        closed
    );
}

/// Only a full commit SHA pins code. What an older GOAT stored still reads the same.
#[test]
fn only_a_full_commit_sha_is_a_source() {
    let source = |owner: &str, sha: &str| GoatAppSource {
        owner: owner.into(),
        repo: "goat-canvas".into(),
        commit_sha: sha.into(),
    };
    let sha = "0123456789abcdef0123456789abcdef01234567";
    assert!(source("goat-si", sha).validate().is_ok());
    for bad in ["main", "v1.0.0", &sha[..12], &sha.to_uppercase()] {
        assert!(source("goat-si", bad).validate().is_err(), "{bad}");
    }
    assert!(source("goat-si/../evil", sha).validate().is_err());

    let stored = json!({"owner": "goat-si", "repo": "goat-canvas", "commitSha": sha});
    let github: GoatAppOrigin = serde_json::from_value(stored).unwrap();
    assert_eq!(github, source("goat-si", sha).into());
    assert!(github.is_same_place(&source("Goat-SI", &"f".repeat(40)).into()));
    let folder: GoatAppOrigin = serde_json::from_value(json!({"path": "/home/jun/app"})).unwrap();
    assert!(!folder.is_same_place(&github) && !folder.name().contains("jun"));
    assert_eq!(
        json!(folder.info()),
        json!({"kind": "local_dir", "path": "/home/jun/app"})
    );
    let mut remix = canvas();
    remix["remixOf"] = json!({"repo": "goat-si/goat-canvas", "sha": sha});
    let shown = json!(parse(&remix).unwrap());
    assert_eq!(shown["remixOf"]["commitSha"], sha);
    for path in [
        "../x.js",
        "/x.js",
        "a//b.js",
        "a\\b.js",
        "C:x.js",
        ".git/x.js",
        "a/NUL.js",
        "com1/x.js",
        "",
    ] {
        assert!(!goat_app_path_ok(path), "{path}");
    }
}

/// A release is pinned by the SHA-256 of its file. A commit in it does not make it a commit, and both are one place.
#[test]
fn a_release_keeps_what_pins_it_and_is_of_its_repository() {
    let commit = "0123456789abcdef0123456789abcdef01234567";
    let stored = json!({
        "owner": "Goat-SI", "repo": "goat-canvas", "tag": "v1.2.3",
        "assetName": "goat-canvas-v1.2.3.zip", "assetSha256": "a".repeat(64), "commitSha": commit
    });
    let release: GoatAppOrigin = serde_json::from_value(stored.clone()).unwrap();
    assert_eq!(json!(release), stored);
    assert_eq!(
        json!(release.info()),
        json!({
            "kind": "github_release", "sourceRepo": "goat-si/goat-canvas",
            "repoUrl": "https://github.com/Goat-SI/goat-canvas", "releaseTag": "v1.2.3",
            "assetName": "goat-canvas-v1.2.3.zip", "assetSha256": "a".repeat(64), "commitSha": commit
        })
    );
    let GoatAppOrigin::GitHubRelease(source) = release.clone() else {
        panic!("a release was read as {release:?}");
    };
    assert_eq!(source.validate(), Ok(()));

    let github = |repo: &str| -> GoatAppOrigin {
        let url = format!("https://github.com/goat-si/{repo}");
        GoatAppSource::from_url(&url, commit).unwrap().into()
    };
    let mut next = source.clone();
    next.tag = "v2.0.0".into();
    for same in [next.into(), github("GOAT-canvas")] {
        assert!(release.is_same_place(&same) && same.is_same_place(&release));
    }
    let folder = GoatAppOrigin::Folder {
        path: "goat-si/goat-canvas".into(),
    };
    for other in [github("other"), folder] {
        assert!(!release.is_same_place(&other) && !other.is_same_place(&release));
    }

    let with = |field: &str, value: &str| {
        let mut changed = stored.clone();
        changed[field] = json!(value);
        let changed: GoatAppReleaseSource = serde_json::from_value(changed).unwrap();
        changed.validate()
    };
    for (field, good) in [
        ("tag", "1.2.3"),
        ("tag", "v10.0.1-beta.1-x"),
        ("target", "release/1.x"),
        ("assetName", "app_darwin-arm64.zip"),
    ] {
        assert_eq!(with(field, good), Ok(()), "{field}: {good}");
    }
    for (field, bad) in [
        ("owner", "goat-si/../evil"),
        ("repo", ".github"),
        ("tag", "latest"),
        ("tag", "v1.2"),
        ("tag", "v1.2.3.4"),
        ("tag", "vv1.2.3"),
        ("tag", "v1.2.3+build"),
        ("tag", "v1.2.3-"),
        ("tag", "v1.2.3-a/b"),
        ("assetName", "app.tar.gz"),
        ("assetName", ".zip"),
        ("assetName", "../app.zip"),
        ("assetName", "a\\app.zip"),
        ("assetSha256", "abc"),
        ("commitSha", "main"),
        ("target", "a\nb"),
    ] {
        assert!(with(field, bad).is_err(), "{field}: {bad}");
    }
    assert!(with("assetSha256", &"A".repeat(64)).is_err());
}

#[test]
fn mime_types_allow_fonts_and_images_strictly() {
    for (path, expected) in [
        ("index.html", Some("text/html; charset=utf-8")),
        ("app.js", Some("text/javascript; charset=utf-8")),
        ("style.css", Some("text/css; charset=utf-8")),
        ("core.wasm", Some("application/wasm")),
        ("icon.svg", Some("image/svg+xml")),
        ("hero.png", Some("image/png")),
        ("photo.jpg", Some("image/jpeg")),
        ("banner.webp", Some("image/webp")),
        ("fonts/sans.woff2", Some("font/woff2")),
        ("fonts/mono.ttf", Some("font/ttf")),
        ("fonts/serif.otf", Some("font/otf")),
        ("photo.JPG", None),
        ("fonts/sans.WOFF2", None),
        ("archive.zip", None),
        ("dir.png/noext", None),
        ("noext", None),
    ] {
        assert_eq!(goat_app_mime(path), expected, "{path}");
    }
    let web = parse(&canvas()).unwrap();
    for asset in [
        "fonts/sans.woff2",
        "fonts/mono.ttf",
        "fonts/serif.otf",
        "images/photo.jpg",
        "images/banner.webp",
    ] {
        assert!(web.may_hold(asset), "{asset}");
    }
}
