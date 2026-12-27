//! The service definitions, what a start may replace, and the systemd and launchd paths, on a fake machine (fake.rs). Go's
//! vectors: pen/internal/cli/service_test.go, service_task_test.go (names, task XML), service_launchd_test.go.

use std::path::Path;
use std::time::Duration;

use goat2_pen_proto::wire::ChannelTag::{Dev, Release};

use super::fake::{Fake, scratch_home};
use super::manager::{
    launchd_print_summary, remove_service, start_note, start_service, stop_service, wait_control,
};
use super::system::user_bus_dir;
use super::templates::*;
use super::*;

const REL: goat2_pen_proto::wire::ChannelTag = Release;

/// What every definition must say, whatever else changes: the program a service starts, with the arguments `up` reads, and
/// how its manager restarts it. The tests below fill them in.
#[test]
fn the_templates_start_this_node_and_restart_it() {
    for (name, template, wants) in [
        (
            "pen.service",
            SERVICE_UNIT,
            &[
                "ExecStart=%h/.local/bin/goat2-pen up --foreground --service\n",
                "Restart=on-failure\n",
                "WantedBy=default.target\n",
            ][..],
        ),
        (
            "si.goat.pen.plist",
            LAUNCHD_PLIST,
            &[
                "<string>up</string>",
                "<string>--foreground</string>",
                "<string>--service</string>",
                "<key>RunAtLoad</key>",
                "<key>KeepAlive</key>",
            ][..],
        ),
        (
            "pen-task.xml",
            TASK_XML,
            &[
                "<LogonTrigger>",
                "up --supervise",
                "<LogonType>InteractiveToken</LogonType>",
            ][..],
        ),
    ] {
        for want in wants {
            assert!(template.contains(want), "{name} lacks {want}:\n{template}");
        }
        assert!(!template.contains('\r'), "{name} has CRLF line ends");
    }
}

#[test]
fn the_plist_keeps_an_executable_path_with_markup_characters_exact() {
    let (exe, home) = ("/Users/x/A & B <c>/pen", "/Users/x & y");
    let doc = fill(LAUNCHD_PLIST, true, Path::new(exe), Path::new(home), REL).unwrap();
    assert!(
        doc.contains("<string>/Users/x/A &amp; B &lt;c&gt;/pen</string>"),
        "{doc}"
    );
    assert!(doc.contains("<string>si.goat.goat2.pen</string>"));
    // the state folder as this OS joins it (launchd runs only on macOS; the template appends /daemon.log)
    let log = |ch| {
        let state = goat2_pen_store::dirs::default_dir_in(ch, Path::new(home));
        format!(
            "<string>{}/daemon.log</string>",
            xml_text(state.to_str().unwrap())
        )
    };
    assert!(doc.contains(&log(REL)), "{doc}");
    assert!(log(REL).starts_with("<string>/Users/x &amp; y"));
    assert_eq!(plist_program(&doc).as_deref(), Some(exe));
    let dev = fill(LAUNCHD_PLIST, true, Path::new(exe), Path::new(home), Dev).unwrap();
    assert!(dev.contains("<string>si.goat.goat2.dev.pen</string>"));
    assert!(dev.contains(&log(Dev)), "{dev}");
    assert!(log(Dev).contains(".goat2-dev"));
}

#[test]
fn launchd_plist_raises_soft_open_file_limit() {
    for ch in [REL, Dev] {
        let doc = fill(
            LAUNCHD_PLIST,
            true,
            Path::new("/opt/goat/bin/goat2-pen-rust"),
            Path::new("/Users/x"),
            ch,
        )
        .unwrap();
        let soft_idx = doc
            .find("<key>SoftResourceLimits</key>")
            .unwrap_or_else(|| panic!("{ch:?} plist missing SoftResourceLimits:\n{doc}"));
        let tail = &doc[soft_idx..];
        let num_idx = tail
            .find("<key>NumberOfFiles</key>")
            .unwrap_or_else(|| panic!("{ch:?} plist missing NumberOfFiles:\n{doc}"));
        let after_num = &tail[num_idx..];
        let int_start = after_num
            .find("<integer>")
            .map(|i| i + "<integer>".len())
            .unwrap_or_else(|| panic!("{ch:?} plist missing <integer> for NumberOfFiles:\n{doc}"));
        let int_end = int_start
            + after_num[int_start..]
                .find("</integer>")
                .unwrap_or_else(|| panic!("{ch:?} plist missing </integer>:\n{doc}"));
        let limit: u64 = after_num[int_start..int_end]
            .trim()
            .parse()
            .unwrap_or_else(|e| panic!("invalid NumberOfFiles integer: {e}"));
        assert!(
            limit >= 10_240,
            "{ch:?} plist NumberOfFiles={limit} must be >= 10240"
        );
    }
}

#[test]
fn the_unit_quotes_the_executable_path_for_systemd() {
    let exe = r#"/home/x/My Apps/100%/a"b\c/pen"#;
    let doc = fill(
        SERVICE_UNIT,
        false,
        Path::new(exe),
        Path::new("/home/x"),
        REL,
    )
    .unwrap();
    let want = r#"ExecStart="/home/x/My Apps/100%%/a\"b\\c/pen" up --foreground --service"#;
    assert!(doc.contains(&format!("{want}\n")), "{doc}");
    assert_eq!(
        unit_program(&doc, Path::new("/home/x")).as_deref(),
        Some(exe)
    );
    // Go's own template, unrendered: %h is the home folder
    assert_eq!(
        unit_program(SERVICE_UNIT, Path::new("/home/x")).as_deref(),
        Some("/home/x/.local/bin/goat2-pen")
    );
}

#[test]
fn a_service_is_not_written_for_a_path_it_cannot_carry_exactly() {
    for (plist, exe) in [
        (false, "/home/x/a\nExecStartPre=/bin/evil"),
        (false, "/home/x/$HOME/pen"),
        (false, "/home/x/a\tb/pen"),
        (true, "/Users/x/a\u{1}b/pen"),
    ] {
        let tmpl = if plist { LAUNCHD_PLIST } else { SERVICE_UNIT };
        let err = fill(tmpl, plist, Path::new(exe), Path::new("/home/x"), REL).unwrap_err();
        assert!(
            err.contains("install pen under a path without them"),
            "{exe:?}: {err}"
        );
    }
    // a plist carries $ (launchd does not expand it)
    assert!(
        fill(
            LAUNCHD_PLIST,
            true,
            Path::new("/a/$x/pen"),
            Path::new("/h"),
            REL
        )
        .is_ok()
    );
}

#[test]
fn task_xml_escapes_the_path_and_account_and_refuses_what_task_scheduler_would_change() {
    let (exe, account) = (r"C:\Program Files\R&D <x>\pen.exe", r"D&D\a<b");
    let xml = render_task(Path::new(exe), account).unwrap();
    assert!(xml.contains(r"<Command>C:\Program Files\R&amp;D &lt;x&gt;\pen.exe</Command>"));
    assert_eq!(xml.matches(r"<UserId>D&amp;D\a&lt;b</UserId>").count(), 2);
    assert_eq!(task_program(&xml).as_deref(), Some(exe));
    for bad in [r"C:\Users\100%USERNAME%\pen.exe", "C:\\a\u{1}\\pen.exe"] {
        let err = render_task(Path::new(bad), account).unwrap_err();
        assert!(
            err.contains("install pen under a path without them"),
            "{err}"
        );
    }
    let file = utf16_file("<a/>");
    assert_eq!(&file[..2], &[0xff, 0xfe]);
    assert_eq!(&file[2..6], &[b'<', 0, b'a', 0]);
}

#[test]
fn task_names_keep_accounts_with_the_same_short_name_apart_and_match_go() {
    let (a, b) = (
        task_name(REL, r"DOMAIN1\Alice"),
        task_name(REL, r"DOMAIN2\alice"),
    );
    assert_ne!(a, b);
    assert!(a.starts_with("goat2-pen-alice-") && b.starts_with("goat2-pen-alice-"));
    assert!(task_name(REL, r"PC\Jun Kim (work)").starts_with("goat2-pen-jun-kim-work-"));
    assert!(task_name(Dev, r"PC\jun").starts_with("goat2-dev-pen-jun-"));
    // the host's lookup (goat2-host-mesh pen_node_switch::task_name) names the same task: one vector both pin
    assert_eq!(
        task_name(REL, r"CORP\j.doe_2").len(),
        "goat2-pen-j.doe_2-".len() + 8
    );
}

#[test]
fn the_owner_is_this_channel_s_goat2_pen_rust_and_anything_else_is_go() {
    for (program, owner) in [
        (Some("/opt/goat/bin/goat2-pen-rust"), Owner::Rust),
        (
            Some(r"C:\Users\j\AppData\Local\GOAT\goat2-pen-rust.exe"),
            Owner::Rust,
        ),
        (Some(r"C:\x\GOAT2-PEN-RUST.EXE"), Owner::Rust),
        (Some("/home/x/.local/bin/goat2-pen"), Owner::Go),
        (Some("/opt/goat/bin/goat2-dev-pen-rust"), Owner::Go),
        (Some("/opt/goat2-pen-rust/bin/goat2-pen"), Owner::Go),
        (None, Owner::Go),
    ] {
        assert_eq!(owner_of(REL, program), owner, "{program:?}");
    }
    assert_eq!(owner_of(Dev, Some("/x/goat2-dev-pen-rust")), Owner::Rust);
}

fn svc(owner: Owner) -> Installed {
    Installed {
        mode: Mode::Launchd,
        owner,
        program: Some(match owner {
            Owner::Go => "/Users/x/.local/bin/goat2-pen".into(),
            Owner::Rust => "/Users/x/.local/bin/goat2-pen-rust".into(),
        }),
        name: "si.goat.goat2.pen".into(),
    }
}

/// Only a start without a service is refused, and only beside another program's service: it would start that program on
/// this node again. A start with a service replaces it.
#[test]
fn only_a_start_beside_another_programs_service_is_refused() {
    let go = svc(Owner::Go);
    let rust = svc(Owner::Rust);
    for (mode, installed, starts) in [
        (Mode::Launchd, Some(&go), true),
        (Mode::Systemd, Some(&go), true),
        (Mode::Task, Some(&go), true),
        (Mode::None, Some(&go), false),
        (Mode::Launchd, Some(&rust), true),
        (Mode::None, Some(&rust), true),
        (Mode::Launchd, None, true),
        (Mode::Systemd, None, true),
        (Mode::Task, None, true),
        (Mode::None, None, true),
    ] {
        assert_eq!(
            up_guard(mode, installed).is_ok(),
            starts,
            "{mode:?} {installed:?}"
        );
    }
    let why = up_guard(Mode::None, Some(&go)).unwrap_err();
    assert!(
        why.contains("\"/Users/x/.local/bin/goat2-pen\"")
            && why.ends_with("run goat2-pen-rust up without --no-service to replace it"),
        "{why}"
    );
    assert!(!why.contains("GOAT_PEN_IMPL"), "{why}");
}

#[test]
fn service_mode_follows_the_os_and_every_opt_out() {
    let f = Fake::new(Os::Darwin, "/u".into());
    assert_eq!(service_mode(&f, REL, false), Mode::Launchd);
    assert_eq!(service_mode(&f, REL, true), Mode::None);
    let f = Fake::new(Os::Linux, "/u".into());
    assert_eq!(service_mode(&f, REL, false), Mode::Systemd);
    let mut no_manager = Fake::new(Os::Linux, "/u".into());
    no_manager.managers = false;
    assert_eq!(service_mode(&no_manager, REL, false), Mode::None);
    let f = Fake::new(Os::Windows, "/u".into());
    assert_eq!(service_mode(&f, REL, false), Mode::Task);
    f.set_env("GOAT2_PEN_SERVICE", "none");
    assert_eq!(service_mode(&f, REL, false), Mode::None);
    let f = Fake::new(Os::Darwin, "/u".into());
    f.set_env("GOAT2_PEN_HOME", "/tmp/scratch");
    assert_eq!(service_mode(&f, REL, false), Mode::None);
    // the other channel's variables do not opt this one out
    f.env.borrow_mut().clear();
    f.set_env("GOAT2_DEV_PEN_HOME", "/tmp/scratch");
    assert_eq!(service_mode(&f, REL, false), Mode::Launchd);
    assert_eq!(service_mode(&f, Dev, false), Mode::None);
}

#[test]
fn installed_reads_the_program_and_the_owner_on_each_os() {
    let user = tempfile::tempdir().unwrap();
    let node = goat2_pen_store::dirs::default_dir_in(REL, user.path());
    let f = Fake::new(Os::Darwin, user.path().into());
    assert_eq!(installed(&f, REL, &node), None);
    let plist = fill(
        LAUNCHD_PLIST,
        true,
        Path::new("/Users/x/.local/bin/goat2-pen"),
        user.path(),
        REL,
    )
    .unwrap();
    let path = plist_path(user.path(), REL);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, plist).unwrap();
    let got = installed(&f, REL, &node).unwrap();
    assert_eq!((got.mode, got.owner), (Mode::Launchd, Owner::Go));
    assert_eq!(
        got.program.as_deref(),
        Some("/Users/x/.local/bin/goat2-pen")
    );
    // a GOAT2_PEN_HOME that names the default folder still finds its service (review r1 finding 9)
    f.set_env("GOAT2_PEN_HOME", &node.display().to_string());
    assert_eq!(installed(&f, REL, &node).map(|s| s.owner), Some(Owner::Go));
    // any other folder has none
    assert_eq!(installed(&f, REL, &user.path().join("scratch/pen")), None);

    let f = Fake::new(Os::Linux, user.path().into());
    let unit = fill(
        SERVICE_UNIT,
        false,
        Path::new("/opt/g/goat2-pen-rust"),
        user.path(),
        REL,
    )
    .unwrap();
    let path = unit_path(user.path(), REL);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, unit).unwrap();
    let got = installed(&f, REL, &node).unwrap();
    assert_eq!(
        (got.mode, got.owner, got.name.as_str()),
        (Mode::Systemd, Owner::Rust, "goat2-pen.service")
    );

    let f = Fake::new(Os::Windows, user.path().into());
    assert_eq!(installed(&f, REL, &node), None);
    let xml = render_task(Path::new(r"C:\g\goat2-pen.exe"), r"PC\jun").unwrap();
    f.output_for("schtasks /Query /TN goat2-pen-jun-", &xml);
    let got = installed(&f, REL, &node).unwrap();
    assert_eq!((got.mode, got.owner), (Mode::Task, Owner::Go));
    assert!(f.cmds()[0].ends_with(" /XML"), "{:?}", f.cmds());
}

/// A task definition as schtasks may print it: UTF-16 (NULs between the bytes), a quoted or padded path.
#[test]
fn a_task_program_is_read_from_utf16_and_quoted_output() {
    let xml = render_task(Path::new(r"C:\g\goat2-pen-rust.exe"), r"PC\jun").unwrap();
    let utf16ish: String = xml.chars().flat_map(|c| [c, '\0']).collect();
    assert_eq!(
        task_program(&utf16ish).as_deref(),
        Some(r"C:\g\goat2-pen-rust.exe")
    );
    let quoted = "<Command> \"C:\\Program Files\\G\\goat2-pen-rust.exe\" </Command>";
    let program = task_program(quoted);
    assert_eq!(
        program.as_deref(),
        Some(r"C:\Program Files\G\goat2-pen-rust.exe")
    );
    assert_eq!(owner_of(REL, program.as_deref()), Owner::Rust);
}

#[test]
fn launchd_start_writes_the_job_for_this_executable_and_kickstarts_it() {
    let user = tempfile::tempdir().unwrap();
    let (_d, home) = scratch_home();
    let f = Fake::new(Os::Darwin, user.path().into());
    f.answers_after("launchctl kickstart", 1, Answer::Rust(42));
    start_service(&f, &home, Mode::Launchd).unwrap();
    let target = "gui/501/si.goat.goat2.pen";
    let plist = plist_path(user.path(), REL);
    assert_eq!(
        f.cmds(),
        vec![
            format!("launchctl bootout {target}"),
            format!("launchctl enable {target}"),
            format!("launchctl bootstrap gui/501 {}", plist.display()),
            format!("launchctl kickstart {target}"),
        ]
    );
    let text = std::fs::read_to_string(&plist).unwrap();
    assert_eq!(
        plist_program(&text).as_deref(),
        Some("/opt/goat/bin/goat2-pen-rust")
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            std::fs::metadata(&plist).unwrap().permissions().mode() & 0o777,
            0o644
        );
    }
}

#[test]
fn a_launchd_start_that_never_answers_says_what_launchd_reports_without_its_environment() {
    let user = tempfile::tempdir().unwrap();
    let (_d, home) = scratch_home();
    let f = Fake::new(Os::Darwin, user.path().into());
    let target = "gui/501/si.goat.goat2.pen";
    f.output_for(
        "launchctl print",
        &format!(
            "{target} = {{\n\tactive count = 0\n\tstate = not running\n\tenvironment = {{\n\t\tSECRET_TOKEN => super-secret-value\n\t}}\n\truns = 0\n\tlast exit code = (never exited)\n\tresource coalition = {{\n\t\tstate = active\n\t}}\n}}\n"
        ),
    );
    let err = start_service(&f, &home, Mode::Launchd).unwrap_err();
    for want in [
        target,
        "state = not running",
        "runs = 0",
        "last exit code = (never exited)",
        &format!("launchctl print {target}"),
        &format!("launchctl kickstart {target}"),
        &home.path("daemon.log").display().to_string(),
    ] {
        assert!(err.contains(want), "{err} lacks {want}");
    }
    for forbid in ["state = active", "SECRET_TOKEN", "super-secret-value"] {
        assert!(!err.contains(forbid), "{err} has {forbid}");
    }
    // the whole 20 s wait went by on the fake clock
    assert!(f.elapsed.get() >= Duration::from_secs(20));

    let f = Fake::new(Os::Darwin, user.path().into());
    f.fail("launchctl print", "Could not find service");
    let err = start_service(&f, &home, Mode::Launchd).unwrap_err();
    assert!(
        err.contains("launchctl print failed") && err.contains("Could not find service"),
        "{err}"
    );

    let f = Fake::new(Os::Darwin, user.path().into());
    f.fail("launchctl kickstart", "boom");
    let err = start_service(&f, &home, Mode::Launchd).unwrap_err();
    assert!(
        err.starts_with(&format!(
            "launchd service {target} failed to kickstart (boom)"
        )),
        "{err}"
    );
}

#[test]
fn launchd_print_summary_reads_only_top_level_fields_once() {
    let out = "x = {\n\tstate = running\n\tpid = 7\n\tsub = {\n\t\tstate = nested\n\t}\n\tstate = again\n\truns = 3\n}\n";
    assert_eq!(
        launchd_print_summary(out),
        "state = running, pid = 7, runs = 3"
    );
}

#[test]
fn systemd_start_stop_and_remove() {
    let user = tempfile::tempdir().unwrap();
    let (_d, home) = scratch_home();
    let f = Fake::new(Os::Linux, user.path().into());
    f.answers_after("systemctl --user enable", 1, Answer::Rust(7));
    start_service(&f, &home, Mode::Systemd).unwrap();
    assert_eq!(
        f.cmds(),
        vec![
            "systemctl --user daemon-reload",
            "systemctl --user enable --now goat2-pen.service"
        ]
    );
    let unit = std::fs::read_to_string(unit_path(user.path(), REL)).unwrap();
    assert!(
        unit.contains("ExecStart=\"/opt/goat/bin/goat2-pen-rust\" up --foreground --service\n")
    );
    stop_service(&f, &home, Mode::Systemd).unwrap();
    assert_eq!(
        f.cmds().last().unwrap(),
        "systemctl --user stop goat2-pen.service"
    );
    f.fail("systemctl --user disable", "not loaded");
    remove_service(&f, &home, Mode::Systemd).unwrap();
    assert!(!unit_path(user.path(), REL).exists());
    assert_eq!(f.cmds().last().unwrap(), "systemctl --user daemon-reload");
}

#[test]
fn wait_control_takes_only_a_rust_daemon() {
    let (_d, home) = scratch_home();
    let f = Fake::new(Os::Linux, "/u".into());
    *f.answer.borrow_mut() = Answer::Go("the daemon at x is Go goat2-pen".into());
    assert_eq!(
        wait_control(&f, &home).unwrap_err(),
        "the daemon at x is Go goat2-pen"
    );
    *f.answer.borrow_mut() = Answer::None;
    assert_eq!(
        wait_control(&f, &home).unwrap_err(),
        "the goat2-pen service did not answer within 20s"
    );
}

#[test]
fn start_notes() {
    let f = Fake::new(Os::Linux, "/u".into());
    let note = start_note(&f, Mode::None, false).unwrap();
    assert!(
        note.contains("(systemctl --user)")
            && note.contains("uid 501")
            && note.contains("@reboot '/opt/goat/bin/goat2-pen-rust' up"),
        "{note}"
    );
    assert_eq!(start_note(&f, Mode::None, true), None);
    assert_eq!(
        start_note(&Fake::new(Os::Windows, "/u".into()), Mode::None, false),
        None
    );
    assert_eq!(start_note(&f, Mode::Systemd, false), None);
    f.output_for("loginctl show-user 501", "no\n");
    assert!(
        start_note(&f, Mode::Systemd, false)
            .unwrap()
            .ends_with("sudo loginctl enable-linger 501")
    );
}

#[test]
fn the_user_bus_is_found_only_when_the_session_does_not_name_it() {
    let root = tempfile::tempdir().unwrap();
    assert_eq!(user_bus_dir(None, root.path(), "501"), None);
    std::fs::create_dir_all(root.path().join("501")).unwrap();
    std::fs::write(root.path().join("501/bus"), b"").unwrap();
    assert_eq!(
        user_bus_dir(None, root.path(), "501"),
        Some(root.path().join("501"))
    );
    assert_eq!(
        user_bus_dir(Some(""), root.path(), "501"),
        Some(root.path().join("501"))
    );
    assert_eq!(
        user_bus_dir(Some("/run/user/501"), root.path(), "501"),
        None
    );
}
