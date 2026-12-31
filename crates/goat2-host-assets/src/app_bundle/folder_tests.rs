use std::os::unix::fs::symlink;
use std::path::PathBuf;

use serde_json::{Value, json};

use super::*;

/// A folder with a manifest and one page, and a secret beside the folder.
fn project(change: impl FnOnce(&mut Value)) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app");
    std::fs::create_dir_all(app.join("dist/inner")).unwrap();
    let mut manifest = json!({
        "schemaVersion": 1, "id": "app", "slug": "app", "name": "App", "level": 1,
        "runtime": {"entry": "dist/index.html", "bundleMaxBytes": 64},
        "ui": {"slots": ["tab"], "defaultSlot": "tab"}
    });
    change(&mut manifest);
    std::fs::write(app.join("goat-app.json"), manifest.to_string()).unwrap();
    std::fs::write(app.join("dist/index.html"), "<p>app</p>").unwrap();
    std::fs::write(app.join("dist/inner/a.js"), "a()").unwrap();
    std::fs::write(app.join("server.py"), "run()").unwrap();
    std::fs::write(app.join(".env"), "KEY=1").unwrap();
    std::fs::write(dir.path().join("secret.js"), "secret").unwrap();
    (dir, app)
}

fn read(app: &Path) -> Result<Unpacked, String> {
    let read = read_folder(app.to_str().unwrap());
    read.map(|(_, unpacked)| unpacked).map_err(|e| e.0)
}

fn paths(app: &Unpacked) -> Vec<&str> {
    app.files.iter().map(|file| file.path.as_str()).collect()
}

#[test]
fn a_folder_gives_what_its_app_uses_and_nothing_else() {
    let (_dir, web) = project(|_| {});
    assert_eq!(
        paths(&read(&web).unwrap()),
        ["dist/index.html", "dist/inner/a.js"]
    );
    let (origin, _) = read_folder(web.to_str().unwrap()).unwrap();
    let real = web.canonicalize().unwrap().display().to_string();
    assert_eq!(origin, GoatAppOrigin::Folder { path: real });

    let program = |m: &mut Value| {
        m["level"] = json!(2);
        m["runtime"]["sidecar"] = json!({"command": "python3", "args": ["server.py"]});
    };
    let (_dir, program) = project(program);
    let all = ["dist/index.html", "dist/inner/a.js", "server.py"];
    assert_eq!(paths(&read(&program).unwrap()), all);

    // An app that only connects needs none of the files around it, however many there are.
    let bridge = |m: &mut Value| {
        m["runtime"] = json!({});
        m["secrets"] = json!([{"slot": "token", "target": "remote_mcp_bearer"}]);
        m.as_object_mut().unwrap().remove("ui");
    };
    let (_dir, bridge) = project(bridge);
    symlink("/etc", bridge.join("etc.js")).unwrap();
    assert_eq!(paths(&read(&bridge).unwrap()), [""; 0]);
}

/// Nothing outside the folder is read, and nothing that is no plain file.
#[test]
fn links_pipes_and_oversized_apps_are_refused() {
    let (dir, app) = project(|_| {});
    symlink(dir.path().join("secret.js"), app.join("dist/secret.js")).unwrap();
    assert!(read(&app).unwrap_err().contains("is a link"));
    std::fs::remove_file(app.join("dist/secret.js")).unwrap();
    // A link to a folder is left out by name. Its files are not looked at.
    symlink(dir.path(), app.join("dist/outside")).unwrap();
    let seen = read(&app).unwrap();
    assert_eq!(seen.skipped, ["dist/outside"]);
    assert!(!paths(&seen).iter().any(|path| path.contains("secret")));

    let pipe = std::ffi::CString::new(app.join("dist/pipe.js").to_str().unwrap()).unwrap();
    // SAFETY: a valid NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
    assert!(read(&app).unwrap_err().contains("not a regular file"));
    std::fs::remove_file(app.join("dist/pipe.js")).unwrap();
    std::fs::write(app.join("dist/big.js"), "x".repeat(64)).unwrap();
    assert!(read(&app).unwrap_err().contains("larger"));

    let (_dir, linked) = project(|_| {});
    std::fs::rename(linked.join("dist"), linked.join("real")).unwrap();
    symlink("real", linked.join("dist")).unwrap();
    assert!(read(&linked).unwrap_err().contains("missing"));
    // The folder itself may be reached through a link, but not through one that leads nowhere.
    let way = dir.path().join("way");
    symlink(dir.path(), &way).unwrap();
    std::fs::remove_file(app.join("dist/big.js")).unwrap();
    assert!(read(&way.join("app")).is_ok());
    symlink("round", dir.path().join("round")).unwrap();
    assert!(read(&dir.path().join("round")).is_err());
    for bad in ["app", "../app", "//host/share/app", "/no/such/folder"] {
        assert!(read(Path::new(bad)).is_err(), "{bad}");
    }
}
