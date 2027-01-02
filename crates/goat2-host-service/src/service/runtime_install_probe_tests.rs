// discipline-allow: test-no-duplicate-sibling-file runtime_install_tests.rs is at its line cap and shares this harness
use super::*;
use crate::service::fleet_updater::test_support::mk_target;
use crate::service::fleet_updater::{FleetBackend, LiveFleetBackend, RoleRead};
use crate::service::opencodex_home_links::HomeLinksRead;
use crate::ssh::host_prepare::build_provider_diagnosis_command;
use goat2_contracts::fleet_update::OpenCodexRole;
use goat2_engine_api::macos_asks::MACOS_ASKS;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

fn sh(program: &Path, body: &str) {
    exe(program, &format!("#!/bin/sh\n{body}\n"));
}

/// The tools of the scripts. With LOGGED set, a limit is over when the log has that many lines. So nothing here depends on how fast
/// the programs start. Without it a second is a second.
fn tools(m: &Machine) -> PathBuf {
    let (tools, log) = (fixture_tools(&m.root), m.log.display());
    std::fs::remove_file(tools.join("sleep")).unwrap();
    let real = "[ \"$1\" = 1 ] && [ -n \"$LOGGED\" ] || exec /bin/sleep \"$1\"";
    let logged = format!("until [ $(wc -l <'{log}') -ge $LOGGED ]; do /bin/sleep 0.1; done");
    sh(&tools.join("sleep"), &format!("{real}\n{logged}"));
    tools
}

/// Writes a program that never says its version and has a child, which stays as well. `first` comes first in both. Each adds a
/// line to the log when it runs, and another one if nobody ends it. The message comes when both are gone.
fn stuck(m: &Machine, program: &Path, first: &str) -> Receiver<()> {
    let (log, pipe) = (m.log.display(), program.with_extension("pipe"));
    let runs = format!("exec 3>\"{}\"; echo runs >>\"{log}\"", pipe.display());
    let stay = format!("{first}; {runs}; for i in 1 2 3 4 5 6 7 8 9; do /bin/sleep 9; done");
    let stay = format!("{stay}; echo ended by itself >>\"{log}\"");
    sh(program, &format!("sh -c '{stay}' &\n{stay}"));
    Command::new("mkfifo").arg(&pipe).output().unwrap();
    let (tell, told) = channel();
    std::thread::spawn(move || std::fs::read(pipe).map(|_| tell.send(())));
    told
}

fn until_gone(stuck: &Receiver<()>) {
    let gone = stuck.recv_timeout(Duration::from_secs(20));
    assert!(gone.is_ok(), "it still runs");
}

/// It costs nobody else's version, because all are asked at the same time, and a silent npm with them. The probe asks it once although
/// it is recorded and on the PATH, and ends it with its child, also when they ignore SIGTERM. A next copy is still asked after that.
#[test]
fn a_program_that_never_says_its_version_is_ended_with_all_it_started() {
    let m = Machine::new();
    tools(&m);
    let (bin, log) = (m.home.join(".local/bin"), m.log.display());
    let polite = stuck(&m, &bin.join("codex"), ":");
    let deaf = stuck(&m, &bin.join("claude"), "trap \"\" TERM");
    // What agy says comes from grok, which is asked after it, and grok waits for the npm.
    let until = |line| format!("until grep {line} '{log}' || [ $((n = n + 1)) = 200 ]");
    let agy = format!("{}; do sleep 0.1; done\necho agy >>'{log}'", until("grok"));
    sh(&bin.join("agy"), &agy);
    let grok = format!("{}; do sleep 0.1; done >&2", until("npm"));
    let grok = format!("{grok}\necho grok 1.2.3 | /usr/bin/tee -a '{log}'");
    sh(&bin.join("grok"), &grok);
    sh(&bin.join("opencode"), "exit 1");
    let next = m.root.join("next");
    link(&bin.join("grok"), &next.join("opencode"));
    let npm = m.npm_prefix("late", OPENCODEX_PACKAGE, "ocx", "2.0.0", None);
    let late = format!("/bin/sleep 81; exec '{}/bin/npm' \"$@\"", npm.display());
    sh(&bin.join("npm"), &format!("echo npm >>'{log}'; {late}"));
    m.record(&[&bin, &next], &[("codex", &bin.join("codex"))]);
    let script = format!("LOGGED=7; export LOGGED\n{}", m.probe_text(200));
    assert!(script.contains("goat_round \"$(goat_secs 10)\""));
    let rows = installs(&parse_probe(&m.run(&script).1));
    let said = |r: &RuntimeInstall| format!("{} {:?} {}", r.row, r.no_version, r.version_text);
    let said: Vec<_> = rows.iter().map(said).collect();
    let silent = said[..2] == ["codex Late ", "claude Late "];
    let others = ["agy", "opencode", "grok"].map(|name| format!("{name} Unsaid grok 1.2.3"));
    assert!(silent && said[2..] == others, "{said:?}");
    until_gone(&polite);
    until_gone(&deaf);
    assert_eq!(m.log().lines().count(), 8, "{}", m.log());
}

/// A second check does not join one that does not end. On another machine a script ends itself with what it started, because
/// nobody does that there when the connection breaks, and it takes its folder along.
#[test]
fn a_version_check_waits_for_an_earlier_one_and_ends_without_its_connection() {
    let m = Machine::new();
    let (tools, work) = (tools(&m), m.root.join("work"));
    let path = format!("{}:/usr/bin:/bin", tools.display());
    let codex = m.home.join(".local/bin/codex");
    let stuck = stuck(&m, &codex, ":");
    m.record(&[codex.parent().unwrap()], &[]);
    let there = |script: &str| ends_itself(script, Duration::from_secs(60));
    let ask = format!("'{}' --version", codex.display());
    let mut first = Command::new("sh");
    first.args(["-c", &there(&ask)]).env("PATH", &path);
    let mut first = first.env("LOGGED", "3").spawn().unwrap();
    std::fs::remove_file(tools.join("mktemp")).unwrap();
    let folder = format!("mkdir '{0}' && echo '{0}'", work.display());
    sh(&tools.join("mktemp"), &folder);
    let log = m.log.display();
    let both_run = format!("[ $(wc -l <'{log}') = 2 ] || [ $((n = n + 1)) = 200 ]");
    let wait = format!("PATH='{path}'; until {both_run}; do sleep 0.1; done");
    let second = m.run(&format!("{wait}\n{}", there(&m.probe_text(10))));
    let found = row(&installs(&parse_probe(&second.1)), "codex").no_version;
    let folder = work.exists();
    assert_eq!((second.0, found, folder), (0, NoVersion::Busy, false));
    std::fs::write(&m.log, "runs\nruns\nthe time is over\n").unwrap();
    until_gone(&stuck);
    assert!(!first.wait().unwrap().success());
    assert_eq!(m.log().lines().count(), 3, "a second check was started");
}

/// What GOAT asks on this machine after the probe. Nothing answers about the latest version.
fn live(m: &Machine) -> LiveFleetBackend {
    LiveFleetBackend::new("local", "0.0.0", None, Arc::new(Vec::new))
        .with_ssh_config_path(None)
        .with_data_dir(Some(m.data.clone()))
        .with_runtime_home(m.home.clone())
        .with_runtime_app_dirs(m.apps())
        .with_opencodex_latest_url("http://127.0.0.1:9/none")
}

/// macOS asks a person before it opens a downloaded program for the first time, and every start waits for the answer. GOAT leaves it
/// alone and looks at its mark again each time. Here the mark of a file is in the file beside it, and xattr logs all it does but read.
#[tokio::test]
async fn a_program_that_macos_asks_about_is_not_started_until_a_person_allowed_it() {
    let m = Machine::new();
    let (bin, fakes) = (m.home.join(".local/bin"), m.home.join(".bun/bin"));
    let (log, tools) = (m.log.display(), tools(&m));
    let read =
        "[ \"$1 $2\" = '-p com.apple.quarantine' ] && exec cat \"$(readlink -f \"$3\").mark\"";
    let xattr = format!("{read}\necho \"xattr $*\" >>'{log}'");
    sh(&fakes.join("xattr"), &xattr);
    let spctl = |does: &str| sh(&fakes.join("spctl"), does);
    spctl("echo assessments enabled");
    let mark = |at: &str, flags: &str| {
        std::fs::write(m.root.join(format!("{at}.mark")), format!("{flags};0;;")).unwrap();
    };
    for (at, flags, first) in [
        ("files/pi", "0181", ""),
        ("alone/ocx", "0181", ""),
        // A person may have allowed an app or the program in it.
        ("Codex.app/codex", "0081", ""),
        ("Agy.app/agy", "01c1", ""),
        // macOS asks about no script, and a mark without flags says nothing.
        ("files/claude", "0181", "#!/bin/sh\n"),
        ("files/opencode", "", ""),
    ] {
        let file = m.root.join(at);
        exe(&file, &format!("{first}echo {at} >>'{log}'\necho 1.2.3\n"));
        link(&file, &bin.join(file.file_name().unwrap()));
        mark(at, flags);
    }
    mark("Codex.app", "03c1");
    mark("Agy.app", "0181");
    m.record(&[&bin, &fakes], &[]);
    // As on another machine, where nobody sees the question.
    let script = ends_itself(&m.probe_text(60), Duration::from_secs(60));
    let held = || {
        let mut rows = installs(&parse_probe(&m.run(&script).1));
        assert_eq!(rows.len(), 6, "{rows:?}");
        rows.retain(|r| r.version_text != "1.2.3");
        assert!(rows.iter().all(|r| r.no_version == NoVersion::Held));
        rows
    };
    let rows = held();
    assert_eq!(rows.len(), 2, "{rows:?}");
    // An update can bring such a file. The diagnosis of a machine starts none either.
    let again = version_command(row(&rows, "pi"), &m.login_path());
    let (code, _, why) = m.run(&again);
    assert_eq!((code, why.trim()), (1, MACOS_ASKS));
    let diagnosis = m.run(&build_provider_diagnosis_command()).1;
    assert_eq!(diagnosis.matches(MACOS_ASKS).count(), 2, "{diagnosis}");
    // OpenCodex may belong to a Child at work. It is asked nothing else.
    m.record(&[&m.root.join("alone"), &fakes], &[]);
    let target = mk_target("local", "local", "local", true, &[]);
    let live = live(&m);
    let rows = live.probe_runtimes(&target).await.unwrap();
    assert_eq!(rows[0].open_codex_role, Some(RoleRead::Silent));
    let sync = live.sync_opencodex(&target, OpenCodexRole::Home).await;
    assert!(sync.unwrap_err().ends_with(MACOS_ASKS));
    assert_eq!(live.local_home_links().await, HomeLinksRead::Unreadable);
    for never in ["files/pi", "alone/ocx", "xattr"] {
        assert!(!m.log().contains(never), "{}", m.log());
    }
    m.record(&[&bin, &fakes], &[]);
    // While Gatekeeper is off, macOS asks about nothing.
    spctl("echo assessments disabled");
    assert_eq!(held().len(), 0);
    // The answer changes the mark. macOS 12 has no realpath, and a silent spctl holds nothing up.
    mark("files/pi", "01c1");
    std::fs::remove_file(tools.join("realpath")).unwrap();
    spctl("exec sleep 99");
    assert_eq!(held().len(), 1);
    assert_eq!(m.run(&again).1, "1.2.3\n");
}

/// What GOAT asks after the probe, it asks for all rows at the same time, so what hangs there takes no time from the others. An ocx that
/// says only its version may be a Child at work. It counts as silent.
#[tokio::test]
async fn an_ocx_that_says_only_its_version_is_silent() {
    let m = Machine::new();
    let shim = m.desktop("");
    let hang = format!("echo \"$1\" >>'{}'; exec /bin/sleep 60", m.log.display());
    let version = "[ \"$1\" != --version ] || { echo opencodex 2.100.12; exit; }";
    let cli = m.root.join("Desktop it's/OpenCodex/ocx-cli");
    sh(&cli, &format!("{version}\n{hang}"));
    m.record(&[shim.parent().unwrap()], &[]);
    let live = live(&m);
    let target = mk_target("local", "local", "local", true, &[]);
    // When both questions are asked, the clock jumps to their limits.
    let asked = async {
        for _ in 0..1200 {
            if m.log().lines().count() == 2 {
                break;
            }
            // discipline-allow: test-fixed-sleep bounded poll for the two lines that the fake writes
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        tokio::time::pause();
        m.log()
    };
    let (rows, asked) = tokio::join!(live.probe_runtimes(&target), asked);
    let mut asked: Vec<_> = asked.lines().collect();
    asked.sort_unstable();
    assert_eq!(asked, ["link", "update"]);
    let ocx = rows.unwrap().remove(0);
    assert_eq!(ocx.current_version.as_deref(), Some("2.100.12"));
    assert_eq!(ocx.open_codex_role, Some(RoleRead::Silent));
}
