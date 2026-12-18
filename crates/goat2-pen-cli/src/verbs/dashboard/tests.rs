//! The `dashboard` verb against an in-process Rust daemon with the dashboard lane, on a scratch home: `--no-open`
//! prints the one-time link, the default hands the redirect file to the browser and prints no link, a browser that
//! fails gets the link and the reason, `--stop` closes it (twice: the second finds none), and a positional argument is
//! a usage error. The texts are Go's (`pen/internal/cli/dashboard.go`, `dashboard_test.go`).

use std::sync::{Arc, Mutex};

use goat2_pen_node::dashboard::{DashboardLane, DashboardOptions};
use goat2_pen_node::runtime::{Daemon, Options, StopReason};
use goat2_pen_proto::mesh::record;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;
use goat2_pen_store::mesh_file::MeshFile;

use super::run_with;

/// A browser the test controls.
type Browser = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

fn scratch() -> (tempfile::TempDir, Home) {
    let dir = tempfile::Builder::new()
        .prefix("p2i-cli-")
        .tempdir_in("/tmp")
        .unwrap();
    let home = Home::open_dir_with(
        ChannelTag::Release,
        &dir.path().join("pen"),
        Some(dir.path()),
    )
    .unwrap();
    let (id, _) = home.ensure_identity().unwrap();
    MeshFile::found(
        &home,
        record::EPOCH_SHARED,
        &id,
        "node-a",
        1_700_000_000_000,
    )
    .unwrap();
    (dir, home)
}

/// Runs the verb on a blocking thread: exit code, stdout, stderr.
async fn verb(home: &Home, args: &[&str], browser: Browser) -> (i32, String, String) {
    let home = home.clone();
    let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    tokio::task::spawn_blocking(move || {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let open = || Ok(home.clone());
        let code = run_with(&args, &open, &*browser, &mut out, &mut err);
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_link_is_printed_only_when_no_browser_took_it() {
    let (_dir, home) = scratch();
    let mut o = Options::new(home.clone());
    o.log = Arc::new(|_| {});
    let (tx, rx) = tokio::sync::oneshot::channel();
    o.ready = Some(Box::new(move || {
        let _ = tx.send(());
    }));
    let mut d = Daemon::new(o).unwrap();
    d.install(&DashboardLane::new(DashboardOptions::new()))
        .unwrap();
    let core = Arc::clone(d.core());
    let task = tokio::spawn(async move {
        d.run(std::future::pending())
            .await
            .map_err(|e| e.to_string())
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), rx)
        .await
        .unwrap()
        .unwrap();

    let never: Browser = Arc::new(|_| panic!("no browser for this run"));
    let (code, out, err) = verb(&home, &["--stop"], Arc::clone(&never)).await;
    assert_eq!(
        (code, out.as_str(), err.as_str()),
        (0, "no dashboard was running\n", "")
    );

    let (code, out, err) = verb(&home, &["--no-open"], Arc::clone(&never)).await;
    assert_eq!((code, err.as_str()), (0, ""));
    let link = out
        .strip_prefix("goat2-pen dashboard (this link works once, for 10 minutes, on this machine only):\n  http://127.0.0.1:")
        .unwrap_or_else(|| panic!("{out}"));
    assert!(link.contains("/#t=") && link.ends_with('\n'), "{out}");

    let opened = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&opened);
    let browser: Browser = Arc::new(move |f: &str| {
        seen.lock().unwrap().push(f.to_owned());
        Ok(())
    });
    let (code, out, _) = verb(&home, &[], browser).await;
    assert_eq!(
        (code, out.as_str()),
        (
            0,
            "opened the dashboard in your browser; goat2-pen dashboard --stop closes it and ends every session\n"
        )
    );
    assert_eq!(
        *opened.lock().unwrap(),
        [home.path("dashboard.html").to_string_lossy().into_owned()]
    );

    let no_desktop: Browser = Arc::new(|_| Err("no desktop to open a browser on".into()));
    let (code, out, _) = verb(&home, &[], no_desktop).await;
    assert_eq!(code, 0);
    assert!(
        out.starts_with("goat2-pen dashboard (this link works once"),
        "{out}"
    );
    assert!(
        out.ends_with(
            "\nopen the link above in a browser on this machine (no desktop to open a browser on)\n"
        ),
        "{out}"
    );

    let (code, out, _) = verb(&home, &["--stop"], Arc::clone(&never)).await;
    assert_eq!(
        (code, out.as_str()),
        (0, "the dashboard is closed and every session ended\n")
    );
    let (code, out, err) = verb(&home, &["now"], Arc::clone(&never)).await;
    assert_eq!(
        (code, out.as_str(), err.as_str()),
        (2, "", "usage: goat2-pen dashboard [--no-open] [--stop]\n")
    );

    core.stop(StopReason::Signal);
    assert_eq!(task.await.unwrap(), Ok(StopReason::Signal));
    let (code, _, err) = verb(&home, &["--stop"], never).await;
    assert_eq!(
        (code, err.as_str()),
        (
            1,
            "pen: the pen daemon is not running (goat2-pen up starts it)\n"
        )
    );
}
