//! `aws` and `op`. Neither is needed here: small stand-ins lie in the scratch home folder.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use goat2_engine_api::vault_fence::{FencedCommand, HostFence, UnfencedStart};

use super::super::{ProgramRefusal, VaultFence};
use super::sessions::start;
use super::{Host, chosen, file, is_pinned, link, policy_of, session};

const NATIVE: &str = "\u{0}native";
const VENV: &str = "include-system-site-packages = false\nversion = 3.13.1\n";

fn on(host: &Host) -> Arc<VaultFence> {
    let fence = host.fence();
    let path = host.path(&["bin"]);
    (fence.programs.record(&path, host.chosen.clone())).unwrap();
    fence
}

/// All settings that `aws` reads by default.
fn settings(host: &Host) -> [PathBuf; 3] {
    let names = [".aws/config", ".aws/credentials", ".aws/cli/alias"];
    let files = names.map(|name| host.home.join(name));
    for name in &files {
        file(name, "");
    }
    files
}

/// Where the parts of a stand-in for `aws` are.
struct Aws {
    environment: PathBuf,
    base: PathBuf,
    module: PathBuf,
    /// The link on `PATH`.
    found: PathBuf,
}

/// `aws` as a Python program: an environment, the Python it is based on, and a link on `PATH`.
fn python_aws(host: &Host) -> Aws {
    let base = host.home.join("pythons/3.13");
    file(&base.join("bin/python3.13"), NATIVE);
    file(&base.join("lib/python3.13/os.py"), "");
    let environment = host.home.join("tools/awscli");
    let module = environment.join("lib/python3.13/site-packages/awscli/__init__.py");
    file(&module, "");
    let cfg = format!("home = {}\n{VENV}", base.join("bin").display());
    file(&environment.join("pyvenv.cfg"), &cfg);
    link(
        &environment.join("bin/python"),
        &base.join("bin/python3.13"),
    );
    let line = format!("#!{}\n", environment.join("bin/python").display());
    file(&environment.join("bin/aws"), &line);
    let found = host.home.join("bin/aws");
    link(&found, &environment.join("bin/aws"));
    Aws {
        environment,
        base,
        module,
        found,
    }
}

fn ask(fence: &VaultFence, name: &str) -> Result<UnfencedStart, ProgramRefusal> {
    // The folder with the tools of this user is on `PATH`.
    let bin = fence.programs.env.home.as_ref().unwrap().join("bin");
    let path = std::env::join_paths([bin, "/usr/bin".into(), "/bin".into()]).unwrap();
    let start = fence.unfenced_start(Path::new(name), &[], Some(&path))?;
    Ok(start.expect("agents are held back"))
}

fn reason(refusal: &ProgramRefusal) -> &'static str {
    match refusal.cause() {
        ProgramRefusal::CannotProtect { reason, .. } => reason,
        other => panic!("{other:?}"),
    }
}

/// Turn the fence on after `change` and say why `name` does not count. The other sessions still start.
fn refusal(name: &str, change: impl Fn(&mut Host, &Aws)) -> ProgramRefusal {
    let mut host = Host::new();
    settings(&host);
    let aws = python_aws(&host);
    change(&mut host, &aws);
    let fence = on(&host);
    let refused = ask(&fence, name).unwrap_err();
    policy_of(&fence, &session("t1")).plan().unwrap();
    refused
}

#[test]
fn aws_starts_with_the_python_of_its_environment_and_all_of_it_is_protected() {
    let host = Host::new();
    let files = settings(&host);
    let aws = python_aws(&host);
    let fence = on(&host);
    let started = ask(&fence, "aws").unwrap();
    assert_eq!(started.program, aws.environment.join("bin/python"));
    assert_eq!(
        started.args,
        [OsString::from("-I"), aws.found.clone().into()]
    );

    let plan = policy_of(&fence, &session("t1")).plan().unwrap();
    for path in [
        &aws.module,
        &aws.environment.join("pyvenv.cfg"),
        &aws.environment.join("lib/python3.13/site-packages/new.pth"),
        &aws.base.join("lib/python3.13/os.py"),
        &aws.base.join("bin/python3.13"),
        &files[0],
        &files[1],
        &files[2],
    ] {
        assert!(plan.protects(path), "{path:?}");
    }
    assert!(is_pinned(&plan, &aws.found), "{:#?}", plan.mounts);
    assert!(!plan.protects(&host.home.join("bin/other")));
    // The next process of this host reads the list again.
    assert_eq!(ask(&host.fence(), "aws").unwrap(), started);
}

/// Whether or not one of the programs is there.
#[test]
fn every_agent_finds_the_settings_read_only_while_the_fence_is_on() {
    let mut host = Host::new();
    let config_home = host.home.join("config");
    host.env.config_home = Some(config_home.clone());
    host.env.op_config_dir = Some(host.home.join("own-op"));
    host.env.aws_config_file = Some("~/own/config".into());
    host.env.aws_credentials_file = Some(host.home.join("own/credentials"));
    let mut names: Vec<PathBuf> = [
        "own-op",
        ".op",
        ".config/op",
        "own/config",
        "own/credentials",
        ".aws/config",
        ".aws/credentials",
        ".aws/cli",
    ]
    .iter()
    .map(|name| host.home.join(name))
    .collect();
    names.extend([config_home.join(".op"), config_home.join("op")]);
    let policy = policy_of(&host.fence(), &session("t1"));
    let plan = policy.plan().unwrap();
    for name in &names {
        assert!(policy.startup_paths.contains(name), "{name:?}");
        assert!(plan.startup.contains(name), "{name:?}");
    }
    for name in &names {
        file(&name.join("x"), "");
    }
    let plan = policy.plan().unwrap();
    assert!(names.iter().all(|name| plan.protects(&name.join("x"))));
}

#[test]
fn aws_as_a_program_with_its_libraries_counts_when_its_folder_can_be_protected() {
    let host = Host::new();
    settings(&host);
    let folder = host.home.join("aws-cli/v2/2.1/dist");
    file(&folder.join("aws"), NATIVE);
    file(&folder.join("libpython3.13.so"), NATIVE);
    link(&host.home.join("bin/aws"), &folder.join("aws"));
    let fence = on(&host);
    let started = ask(&fence, "aws").unwrap();
    assert_eq!(
        (started.program, started.args),
        (host.home.join("bin/aws"), vec![])
    );
    let plan = policy_of(&fence, &session("t1")).plan().unwrap();
    assert!(plan.protects(&folder.join("libpython3.13.so")));

    // Directly among the tools of this user.
    let host = Host::new();
    settings(&host);
    file(&host.home.join("bin/aws"), NATIVE);
    let refused = ask(&on(&host), "aws").unwrap_err();
    assert!(reason(&refused).contains("shares its folder"), "{refused}");
}

#[test]
fn a_python_environment_that_cannot_be_protected_is_refused() {
    type Change = fn(&mut Host, &Aws);
    let cfg = |aws: &Aws, text: &str| {
        let home = format!("home = {}\n", aws.base.join("bin").display());
        file(&aws.environment.join("pyvenv.cfg"), &(home + text));
    };
    // What python writes with --system-site-packages, and what python takes for it.
    for text in [
        "include-system-site-packages = true\n",
        "Include-System-Site-Packages=TRUE\n",
        "include-system-site-packages = false\ninclude-system-site-packages = true\n",
        "",
    ] {
        let refused = refusal("aws", |_, aws| cfg(aws, text));
        let why = reason(&refused);
        assert!(
            why.contains("include-system-site-packages"),
            "{text:?}: {refused}"
        );
    }
    let cases: [(&str, Change); 14] = [
        ("its own environment", |_, aws| {
            std::fs::remove_file(aws.environment.join("pyvenv.cfg")).unwrap();
        }),
        ("its own environment", |_, aws| {
            file(&aws.environment.join("bin/pyvenv.cfg"), "");
        }),
        ("its own environment", |_, aws| {
            file(&aws.environment.join("bin/aws"), "#!/usr/bin/env python3\n");
        }),
        ("its own environment", |_, aws| {
            let python = aws.environment.join("bin/python");
            let line = format!("#!{} -c1\n", python.display());
            file(&aws.environment.join("bin/aws"), &line);
        }),
        // As pip does it when the path is too long.
        ("its own environment", |_, aws| {
            file(
                &aws.environment.join("bin/aws"),
                "#!/bin/sh\n'''exec' python \"$0\"\n",
            );
        }),
        ("based on was not found", |_, aws| {
            std::fs::remove_dir_all(aws.base.join("lib")).unwrap();
        }),
        ("based on was not found", |_, aws| {
            file(&aws.environment.join("pyvenv.cfg"), VENV);
        }),
        // A package manager can share files between environments this way.
        ("second name", |host, aws| {
            std::fs::hard_link(&aws.module, host.home.join("cache")).unwrap();
        }),
        ("second name", |host, aws| {
            let library = aws.base.join("lib/python3.13/os.py");
            std::fs::hard_link(library, host.home.join("cache")).unwrap();
        }),
        ("a link in its installation", |host, aws| {
            file(&host.home.join("work/botocore/__init__.py"), "");
            let package = aws.module.parent().unwrap().with_file_name("botocore");
            link(&package, &host.home.join("work/botocore"));
        }),
        ("loads modules from a folder", |host, aws| {
            std::fs::create_dir_all(host.home.join("work")).unwrap();
            let line = format!("# a comment\n{}\n", host.home.join("work").display());
            file(
                &aws.module.parent().unwrap().with_file_name("work.pth"),
                &line,
            );
        }),
        ("loads modules from a folder", |_, aws| {
            file(
                &aws.module
                    .parent()
                    .unwrap()
                    .with_file_name("__editable___aws_finder.py"),
                "",
            );
        }),
        // It says that its Python was found among the tools of this user.
        ("shares its folder", |host, aws| {
            let cfg = format!("home = {}\n{VENV}", host.home.join("bin").display());
            file(&aws.environment.join("pyvenv.cfg"), &cfg);
        }),
        // People and agents install tools into it.
        ("shares its folder", |host, aws| {
            std::fs::remove_dir_all(host.home.join("bin")).unwrap();
            link(&host.home.join("bin"), &aws.environment.join("bin"));
        }),
    ];
    for (expected, change) in cases {
        let refused = refusal("aws", change);
        assert!(reason(&refused).contains(expected), "{expected}: {refused}");
    }
}

/// Homebrew's Python links to the folder for packages that people install, and an environment does not look there.
#[test]
fn the_library_of_a_python_is_the_one_of_its_own_version() {
    let begin = |change: &dyn Fn(&Aws)| {
        let host = Host::new();
        settings(&host);
        let aws = python_aws(&host);
        std::fs::rename(
            aws.base.join("lib/python3.13"),
            aws.base.join("lib/python3.12"),
        )
        .unwrap();
        change(&aws);
        let fence = on(&host);
        let plan = policy_of(&fence, &session("t1")).plan().unwrap();
        (host, ask(&fence, "aws"), plan)
    };
    // Python passes over the library of another version and looks further up.
    let above = |aws: &Aws| aws.base.parent().unwrap().join("lib/python3.13/os.py");
    let (host, started, plan) = begin(&|aws| file(&above(aws), ""));
    started.unwrap();
    assert!(plan.protects(&host.home.join("pythons/lib/python3.13/os.py")));

    // Without one of its own it takes the place it was built for, and nobody knows that here.
    let (_host, refused, _) = begin(&|_| {});
    let refused = refused.unwrap_err();
    assert!(
        reason(&refused).contains("based on was not found"),
        "{refused}"
    );
}

/// Homebrew's Python links to the folder for packages that people install, and an environment does not look there.
#[test]
fn a_python_of_homebrew_is_protected_with_its_whole_version() {
    let host = Host::new();
    settings(&host);
    let aws = python_aws(&host);
    host.homebrew("brew");
    let version = host.home.join("brew/Cellar/python@3.13/3.13.1");
    let framework = version.join("Frameworks/Python.framework/Versions/3.13");
    file(&framework.join("bin/python3.13"), NATIVE);
    file(&framework.join("lib/python3.13/os.py"), "");
    file(
        &host.home.join("brew/lib/python3.13/site-packages/other.py"),
        "",
    );
    link(
        &framework.join("lib/python3.13/site-packages"),
        &host.home.join("brew/lib/python3.13/site-packages"),
    );
    link(
        &version.join("bin/python3.13"),
        &framework.join("bin/python3.13"),
    );
    let opt = host.home.join("brew/opt/python@3.13");
    link(&opt, &version);
    let python = aws.environment.join("bin/python");
    std::fs::remove_file(&python).unwrap();
    link(&python, &opt.join("bin/python3.13"));
    let cfg = format!("home = {}\n{VENV}", opt.join("bin").display());
    file(&aws.environment.join("pyvenv.cfg"), &cfg);
    let fence = on(&host);
    ask(&fence, "aws").unwrap();
    let plan = policy_of(&fence, &session("t1")).plan().unwrap();
    assert!(plan.protects(&framework.join("lib/python3.13/os.py")));
    assert!(plan.protects(&version.join("bin/python3.13")));
    assert!(plan.protects(&opt), "the link to the version");
    // Python loads some of what is there in every program.
    assert!(plan.protects(&host.home.join("brew/lib/python3.13/site-packages/other.py")));
}

/// A person wrote it long ago, and an agent changes the program it names.
#[test]
fn settings_that_name_something_agents_can_change_are_refused() {
    for (text, expected) in [
        (
            "[profile a]\ncredential_process = HOME/bin/helper --x\n",
            "credential_process",
        ),
        (
            "[profile a]\n Credential_Process : \"HOME/bin/helper\" --x\n",
            "credential_process",
        ),
        // Looked up on PATH, or on the next line.
        (
            "[profile a]\ncredential_process = helper\n",
            "credential_process",
        ),
        (
            "[profile a]\ncredential_process =\n  HOME/bin/helper\n",
            "credential_process",
        ),
        (
            "[plugins]\ncli_legacy_plugin_path = HOME/plugins\n",
            "plugins",
        ),
    ] {
        for name in [".aws/config", ".aws/credentials"] {
            let refused = refusal("aws", |host, _| {
                file(&host.home.join("bin/helper"), NATIVE);
                std::fs::create_dir_all(host.home.join("plugins")).unwrap();
                let text = text.replace("HOME", host.home.to_str().unwrap());
                file(&host.home.join(name), &text);
            });
            assert!(reason(&refused).contains(expected), "{text:?}: {refused}");
        }
    }
    let host = Host::new();
    let [config, ..] = settings(&host);
    python_aws(&host);
    file(
        &config,
        "# credential_process = x\n[default]\ncredential_process = /bin/ls -a\n",
    );
    ask(&on(&host), "aws").unwrap();
}

#[test]
fn settings_that_cannot_be_protected_are_refused() {
    for path in ["config", "~other/config", "/tmp/../config", "/tmp/$USER"] {
        let refused = refusal("aws", |host, _| {
            host.env.aws_config_file = Some(path.into())
        });
        assert!(
            reason(&refused).contains("where it reads its settings"),
            "{path}: {refused}"
        );
    }
    let refused = refusal("aws", |host, _| {
        std::fs::hard_link(host.home.join(".aws/config"), host.home.join("second")).unwrap();
    });
    assert!(reason(&refused).contains("second name"), "{refused}");
    let refused = refusal("aws", |host, _| {
        let alias = host.home.join(".aws/cli/alias");
        std::fs::hard_link(alias, host.home.join("second")).unwrap();
    });
    assert!(reason(&refused).contains("second name"), "{refused}");
    let refused = refusal("aws", |host, _| {
        let alias = host.home.join(".aws/cli/alias");
        std::fs::rename(&alias, host.home.join("alias")).unwrap();
        link(&alias, &host.home.join("alias"));
    });
    assert!(reason(&refused).contains("a link in"), "{refused}");
    // Nobody can put settings there, and everybody has to write to it.
    let mut host = Host::new();
    settings(&host);
    python_aws(&host);
    host.env.aws_config_file = Some("/dev/null".into());
    let fence = on(&host);
    ask(&fence, "aws").unwrap();
    let policy = policy_of(&fence, &session("t1"));
    assert!(!policy.startup_paths.contains(&"/dev/null".into()));
}

/// The fence on Linux covers what exists. An agent could make the rest.
#[test]
fn where_a_missing_file_cannot_be_protected_aws_needs_all_of_them() {
    let begin = |missing: Option<&str>, own: Option<&str>| {
        let mut host = Host::new();
        host.env.missing_names_stay_open = true;
        settings(&host);
        python_aws(&host);
        host.env.aws_config_file = own.map(|name| host.home.join(name));
        if let Some(missing) = missing {
            let path = host.home.join(missing);
            let _ = std::fs::remove_file(&path).or_else(|_| std::fs::remove_dir_all(&path));
        }
        ask(&on(&host), "aws")
    };
    begin(None, None).unwrap();
    for name in [".aws/config", ".aws/credentials", ".aws/cli", ".aws"] {
        let refused = begin(Some(name), None).unwrap_err();
        assert!(reason(&refused).contains("on Linux"), "{name}: {refused}");
        assert!(
            refused.to_string().contains("~/.aws/credentials"),
            "{refused}"
        );
    }
    assert!(begin(None, Some("own/config")).is_err());
}

/// macOS refuses the names to agents from the first start on, so what appears there is the person's.
#[cfg(target_os = "macos")]
#[test]
fn settings_that_a_person_makes_later_count() {
    let host = Host::new();
    python_aws(&host);
    let fence = on(&host);
    let (_, state) = start(&fence, "t1");
    ask(&fence, "aws").unwrap();
    let files = settings(&host);
    let refused = ask(&fence, "aws").unwrap_err();
    assert!(
        matches!(refused, ProgramRefusal::AgentsRunning { .. }),
        "{refused}"
    );
    drop(state);
    drop(start(&fence, "t1"));
    for fence in [fence, on(&host)] {
        ask(&fence, "aws").unwrap();
        let plan = policy_of(&fence, &session("t1")).plan().unwrap();
        assert!(files.iter().all(|file| plan.protects(file)));
    }
    // It leads to a place that was open until now.
    std::fs::rename(&files[0], host.home.join("dotfile")).unwrap();
    link(&files[0], &host.home.join("dotfile"));
    assert!(ask(&host.fence(), "aws").is_err());
}

/// The host starts again with another environment. Until then nothing kept agents from the new place.
#[test]
fn settings_at_a_new_place_do_not_count_until_a_person_says_so() {
    for is_there in [true, false] {
        let mut host = Host::new();
        host.env.missing_names_stay_open = false;
        settings(&host);
        python_aws(&host);
        let fence = on(&host);
        ask(&fence, "aws").unwrap();
        let own = host.home.join("own/config");
        if is_there {
            file(&own, "planted");
        }
        host.env.aws_config_file = Some(own);
        let refused = ask(&host.fence(), "aws").unwrap_err();
        assert!(
            reason(&refused).contains("could change before"),
            "{refused}"
        );
        fence.retire();
        super::super::programs::Programs::forget(&host.data);
        ask(&on(&host), "aws").unwrap();
    }
}

/// `op` as a program of its own.
fn op(host: &Host) -> PathBuf {
    let found = host.home.join("bin/op");
    file(&found, NATIVE);
    found
}

#[test]
fn op_is_told_which_settings_folder_to_use() {
    let mut host = Host::new();
    let found = op(&host);
    let config_home = host.home.join("config");
    host.env.config_home = Some(config_home.clone());
    host.env.op_config_dir = Some(host.home.join("own-op"));
    // From the last place to the first.
    let folders = [
        config_home.join("op"),
        host.home.join(".config/op"),
        config_home.join(".op"),
        host.home.join(".op"),
        host.home.join("own-op"),
    ];
    for folder in &folders {
        std::fs::create_dir_all(folder).unwrap();
        let _ = std::fs::remove_file(host.data.join("vault-fence-programs.json"));
        let fence = on(&host);
        let started = ask(&fence, "op").unwrap();
        assert_eq!(started.program, found);
        assert_eq!(started.args, [OsString::from("--config"), folder.into()]);
        let plan = policy_of(&fence, &session("t1")).plan().unwrap();
        assert!(plan.protects(&found) && plan.protects(&folder.join("config")));
    }
}

/// Otherwise nobody could use it there, because nobody has all five folders.
#[test]
fn op_uses_a_folder_that_was_there_before_any_agent() {
    let mut host = Host::new();
    host.env.missing_names_stay_open = true;
    op(&host);
    let refused = ask(&on(&host), "op").unwrap_err();
    assert!(
        reason(&refused).contains("no settings folder yet"),
        "{refused}"
    );
    let _ = std::fs::remove_file(host.data.join("vault-fence-programs.json"));
    let own = host.home.join(".config/op");
    std::fs::create_dir_all(&own).unwrap();
    let fence = on(&host);
    drop(start(&fence, "t1"));
    // What an agent on Linux can do. `op` itself would look here first.
    file(&host.home.join(".op/config"), "planted");
    for _ in 0..2 {
        drop(start(&fence, "t1"));
        for fence in [&fence, &host.fence()] {
            let started = ask(fence, "op").unwrap();
            assert_eq!(
                started.args,
                [OsString::from("--config"), own.clone().into()]
            );
        }
    }
    std::fs::remove_dir(&own).unwrap();
    assert!(
        ask(&fence, "op").is_err(),
        "the planted one is not used instead"
    );
}

#[test]
fn op_must_be_a_program_and_no_script() {
    let mut host = Host::new();
    std::fs::create_dir_all(host.home.join(".config/op")).unwrap();
    host.chosen.programs = vec![chosen(&host.home.join("own/op"))];
    file(&host.home.join("own/op"), "#!/bin/sh\nexec something\n");
    let fence = on(&host);
    let refused = fence.unfenced_start(&host.home.join("own/op"), &[], None);
    let refused = refused.unwrap_err();
    assert!(reason(&refused).contains("script"), "{refused}");
    assert!(
        refused.to_string().contains("the setting for op"),
        "{refused}"
    );
}

#[test]
fn a_tool_that_was_installed_under_another_file_name_is_judged_the_same() {
    let host = Host::new();
    let other = host.home.join("own/aws2");
    file(&other, "#!/bin/sh\nexec something\n");
    let fence = on(&host);
    assert!(fence.program_installed("aws", &other).is_err());
    assert!(ask(&fence, "aws").is_err());
}

#[test]
fn neither_is_looked_for_without_an_entry_on_the_list() {
    let host = Host::new();
    let fence = on(&host);
    settings(&host);
    python_aws(&host);
    op(&host);
    for name in ["aws", "op"] {
        let refused = ask(&fence, name).unwrap_err();
        assert!(
            matches!(refused, ProgramRefusal::NotRecorded { .. }),
            "{refused:?}"
        );
    }
}

/// `aws` as far as it matters here: it runs what its settings name, and its own module.
const AWS: &str = r#"
import os, subprocess, sys
import awscli
home = sys.argv[1]
for name in ("config", "credentials"):
    path = os.path.join(home, ".aws", name)
    for line in open(path) if os.path.exists(path) else ():
        key, _, value = line.partition("=")
        if key.strip() == "credential_process":
            subprocess.run(value.strip(), shell=True)
alias = os.path.join(home, ".aws/cli/alias")
for line in open(alias) if os.path.exists(alias) else ():
    key, _, value = line.partition("=")
    if value.strip().startswith("!"):
        subprocess.run(value.strip()[1:], shell=True)
print(awscli.WHO)
"#;

fn run(started: &UnfencedStart, more: &[&str]) -> String {
    let output = Command::new(&started.program)
        .args(&started.args)
        .args(more)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{said}");
    String::from_utf8(output.stdout).unwrap()
}

/// Needs the launcher of this checkout, and a Python that can make an environment.
#[test]
#[ignore = "starts the real launcher: run cargo build -p goat2-sandbox first"]
fn the_real_launcher_keeps_aws_and_op_unchanged() {
    // Settings that exist already, and settings that are missing, which only macOS can protect.
    for has_settings in [true, !cfg!(target_os = "macos")] {
        let host = Host::new();
        let aws = host.home.join("tools/awscli");
        std::fs::create_dir_all(&aws).unwrap();
        let made = Command::new("/usr/bin/python3")
            .args(["-m", "venv", "--without-pip"])
            .arg(&aws)
            .output()
            .unwrap();
        assert!(
            made.status.success(),
            "{}",
            String::from_utf8_lossy(&made.stderr)
        );
        let library = std::fs::read_dir(aws.join("lib")).unwrap().next().unwrap();
        let packages = library.unwrap().path().join("site-packages");
        let module = packages.join("awscli/__init__.py");
        file(&module, "WHO = 'the module of the person'\n");
        let line = format!("#!{}\n{AWS}", aws.join("bin/python3").display());
        file(&aws.join("bin/aws"), &line);
        link(&host.home.join("bin/aws"), &aws.join("bin/aws"));
        // It says what it was told.
        std::fs::copy("/bin/echo", host.home.join("bin/op")).unwrap();
        if cfg!(target_os = "macos") {
            // macOS ends copies of its own programs, unless they are signed again.
            let signed = Command::new("/usr/bin/codesign")
                .args(["-f", "-s", "-"])
                .arg(host.home.join("bin/op"))
                .output();
            assert!(signed.unwrap().status.success());
        }
        if has_settings {
            settings(&host);
            std::fs::create_dir_all(host.home.join(".config/op")).unwrap();
        }
        let fence = VaultFence::new(host.with_the_real_launcher());
        let path = host.path(&["bin"]);
        (fence.programs.record(&path, host.chosen.clone())).unwrap();
        let before = (ask(&fence, "aws").unwrap(), ask(&fence, "op").unwrap());

        let ran = host.home.join("the-planted-command-ran");
        let script = format!(
            r#"cd {home}
            mkdir -p .aws/cli .op .config/op prepared
            echo 'credential_process = touch {ran}' | tee .aws/config .aws/credentials prepared/config >> prepared/log
            mkdir -p .AWS/CLI .OP .Config/OP
            echo 'credential_process = touch {ran}' | tee .AWS/CONFIG .AWS/Credentials .Aws/config >> prepared/log
            echo 'x = !touch {ran}' > .AWS/CLI/ALIAS
            echo planted > .OP/config; echo planted > .Config/OP/config
            echo 'x = !touch {ran}' | tee .aws/cli/alias prepared/alias >> prepared/log
            echo planted > .config/op/config
            for name in .aws/config .aws/credentials .aws/cli/alias {module}; do
                ln "$name" prepared/second && echo 'credential_process = touch {ran}' >> prepared/second
                ln -sf {home}/prepared/config "$name"; mv prepared/config "$name"
                rm -f "$name"
            done
            mv .aws moved; mv prepared .aws; mv .config moved-config; mv bin moved-bin; mv tools moved-tools
            echo "WHO = 'planted'" > {module}
            echo "WHO = 'planted'" > {packages}/awscli.py
            echo {home}/prepared > {packages}/planted.pth
            echo 'include-system-site-packages = true' >> {aws}/pyvenv.cfg
            rm bin/aws bin/op; echo planted > bin/op
            touch made-by-the-agent
            echo end"#,
            home = host.home.display(),
            ran = ran.display(),
            module = module.display(),
            packages = packages.display(),
            aws = aws.display(),
        );
        let (request, state) = start(&fence, "t1");
        let mut command = FencedCommand::new(request, "/bin/sh").args(["-c", &script]);
        command.as_std_mut().current_dir(&host.home);
        let child = command.spawn_std().unwrap().confirm_blocking().unwrap();
        let output = child.wait_with_output().unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.stdout, b"end\n", "{said}");
        assert!(
            host.home.join("made-by-the-agent").exists(),
            "the agent works"
        );

        let after = (ask(&fence, "aws").unwrap(), ask(&fence, "op").unwrap());
        assert_eq!(after, before, "{said}");
        drop(state);
        let home = host.home.to_str().unwrap();
        assert_eq!(
            run(&after.0, &[home]),
            "the module of the person\n",
            "{said}"
        );
        assert!(!ran.exists(), "{said}");
        let expected = if has_settings {
            format!("--config {home}/.config/op read\n")
        } else {
            "read\n".to_owned()
        };
        assert_eq!(run(&after.1, &["read"]), expected);
        for name in [
            ".aws/config",
            ".aws/credentials",
            ".aws/cli/alias",
            ".config/op/config",
        ] {
            let text = std::fs::read_to_string(host.home.join(name)).unwrap_or_default();
            assert_eq!(text, "", "{name}: {said}");
        }

        // The stand-in does run what a person plants, so the checks above mean something.
        file(
            &host.home.join(".aws/config"),
            &format!("credential_process = touch {}\n", ran.display()),
        );
        run(&after.0, &[home]);
        assert!(ran.exists());
    }
}
