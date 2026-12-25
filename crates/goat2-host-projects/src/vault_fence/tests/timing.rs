//! How long one decision takes with every program there. The stand-ins have the sizes of real installations.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_engine_api::vault_fence::{FenceScope, FencedCommand, HostFence, VaultFenceSupport};

use super::super::{FenceConfig, SessionFence, SessionInput, VaultFence};
use super::binaries::Binary;
use super::{Host, file, link, session};

const TIMES: usize = 200;
/// Libraries that Node of Homebrew is linked with, each in a package of its own.
const LIBRARIES: usize = 20;
const LAST_LIBRARY: usize = LIBRARIES - 1;

/// `count` files in folders of 40.
fn files(folder: &Path, count: usize, extension: &str) {
    for i in 0..count {
        let at = folder.join(format!("part{}/file{i}.{extension}", i / 40));
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, "text\n").unwrap();
    }
}

fn system() -> &'static str {
    if cfg!(target_os = "macos") {
        "/usr/lib/libSystem.B.dylib"
    } else {
        "libc.so.6"
    }
}

/// Everything GOAT can start without the fence: Claude as a program, Gemini as a package of npm, Node and Python of
/// Homebrew, aws in a Python environment, and op.
fn everything() -> (Host, PathBuf) {
    let host = Host::new();
    let home = &host.home;
    let native = Binary {
        needed: &[system()],
        ..Binary::default()
    };
    for version in ["2.1.0", "2.2.0", "2.3.0"] {
        let program = home.join(".local/share/claude/versions").join(version);
        native.write(&program);
        // As large as the real one. The disk keeps only what is written.
        let program = std::fs::File::options().append(true).open(program).unwrap();
        program.set_len(200 << 20).unwrap();
    }
    link(
        &home.join(".local/bin/claude"),
        &home.join(".local/share/claude/versions/2.3.0"),
    );

    let brew = home.join("brew");
    for folder in ["bin", "etc", "lib", "opt", "Frameworks", "Cellar"] {
        std::fs::create_dir_all(brew.join(folder)).unwrap();
    }
    let name = |i: usize| {
        let extension = if cfg!(target_os = "macos") {
            "dylib"
        } else {
            "so"
        };
        format!("lib{i}.{extension}")
    };
    let through_opt = |i: usize| brew.join(format!("opt/package{i}/lib")).join(name(i));
    let texts: Vec<String> = (0..LIBRARIES)
        .map(|i| through_opt(i).to_str().unwrap().to_owned())
        .collect();
    for i in 0..LIBRARIES {
        let version = brew.join(format!("Cellar/package{i}/1.0"));
        let mut needed = vec![system()];
        // Some of them use others.
        needed.extend((i + 1..LIBRARIES.min(i + 4)).map(|other| &*texts[other]));
        let library = Binary {
            needed: &needed,
            ..Binary::default()
        };
        library.write(&version.join("lib").join(name(i)));
        files(&version.join("share"), 100, "txt");
        link(&brew.join(format!("opt/package{i}")), &version);
        link(
            &brew.join("lib").join(name(i)),
            &version.join("lib").join(name(i)),
        );
    }
    let mut needed = vec![system()];
    needed.extend(texts.iter().map(String::as_str));
    let node = brew.join("Cellar/node/24.1.0/bin/node");
    let program = Binary {
        needed: &needed,
        ..Binary::default()
    };
    program.write(&node);
    link(&brew.join("bin/node"), &node);
    let package = brew.join("lib/node_modules/@google/gemini-cli");
    file(&package.join("package.json"), "{}");
    file(&package.join("dist/index.js"), "#!/usr/bin/env node\n");
    files(&package.join("node_modules"), 4000, "js");
    link(&brew.join("bin/gemini"), &package.join("dist/index.js"));

    let python = brew.join("Cellar/python@3.13/3.13.1");
    program.write(&python.join("bin/python3.13"));
    file(&python.join("lib/python3.13/os.py"), "");
    files(&python.join("lib/python3.13"), 5000, "py");
    let module = Binary {
        needed: &[system(), &texts[LAST_LIBRARY]],
        ..Binary::default()
    };
    for i in 0..70 {
        module.write(&python.join(format!("lib/python3.13/lib-dynload/module{i}.so")));
    }
    link(&brew.join("bin/python3"), &python.join("bin/python3.13"));
    let environment = home.join("tools/awscli");
    let packages = environment.join("lib/python3.13/site-packages");
    file(&packages.join("awscli/__init__.py"), "");
    files(&packages.join("botocore"), 9000, "json");
    file(
        &environment.join("pyvenv.cfg"),
        &format!(
            "home = {}\ninclude-system-site-packages = false\n",
            python.join("bin").display()
        ),
    );
    let own_python = environment.join("bin/python");
    link(&own_python, &python.join("bin/python3.13"));
    file(
        &environment.join("bin/aws"),
        &format!("#!{}\n", own_python.display()),
    );
    link(&brew.join("bin/aws"), &environment.join("bin/aws"));
    for name in [".aws/config", ".aws/credentials", ".aws/cli/alias"] {
        file(&home.join(name), "");
    }
    let op = brew.join("Caskroom/1password-cli/2.30/op");
    native.write(&op);
    link(&brew.join("bin/op"), &op);
    std::fs::create_dir_all(home.join(".config/op")).unwrap();
    (host, brew)
}

/// User and system time of this process.
fn processor_time() -> (Duration, Duration) {
    // SAFETY: `usage` is a plain structure that the call fills in.
    let usage = unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        assert_eq!(libc::getrusage(libc::RUSAGE_SELF, &mut usage), 0);
        usage
    };
    let of = |time: libc::timeval| {
        Duration::from_secs(time.tv_sec as u64) + Duration::from_micros(time.tv_usec as u64)
    };
    (of(usage.ru_utime), of(usage.ru_stime))
}

fn load() -> f64 {
    let mut loads = [0f64; 3];
    // SAFETY: there is room for three.
    assert_eq!(unsafe { libc::getloadavg(loads.as_mut_ptr(), 3) }, 3);
    loads[0]
}

fn measure(name: &str, mut decide: impl FnMut()) -> Duration {
    decide();
    let load = load();
    let before = processor_time();
    let mut all: Vec<Duration> = (0..TIMES)
        .map(|_| {
            let start = Instant::now();
            decide();
            start.elapsed()
        })
        .collect();
    let after = processor_time();
    all.sort();
    let ms = |time: Duration| time.as_secs_f64() * 1000.0;
    let each = |now: Duration, then: Duration| ms(now - then) / TIMES as f64;
    println!(
        "{name}: median {:.2} ms, p95 {:.2} ms, most {:.2} ms, user {:.2} ms, system {:.2} ms, load {load:.1}",
        ms(all[TIMES / 2]),
        ms(all[TIMES * 95 / 100]),
        ms(all[TIMES - 1]),
        each(after.0, before.0),
        each(after.1, before.1),
    );
    all[TIMES * 95 / 100]
}

#[test]
#[ignore = "measures time: run it in a release build on a quiet machine, with --nocapture"]
fn the_time_of_one_decision() {
    let (host, brew) = everything();
    let fence: Arc<VaultFence> = host.fence();
    let path = host.path(&[".local/bin", "brew/bin"]);
    fence.programs.record(&path, host.chosen.clone()).unwrap();
    for name in ["claude", "gemini", "node", "python3", "aws", "op"] {
        let start = fence.unfenced_start(Path::new(name), &[], Some(&path));
        assert!(start.is_ok(), "{name}: {start:?}");
    }
    let p95 = measure("a session behind the fence", || {
        assert!(matches!(
            fence.for_session(&session("t1")),
            SessionFence::Request { .. }
        ));
    });
    for (name, program) in [
        ("a session of Claude", host.home.join(".local/bin/claude")),
        ("a session of a package of npm", brew.join("bin/gemini")),
    ] {
        let input = SessionInput {
            support: VaultFenceSupport::KeychainSignIn,
            program: Some(&program),
            ..session("t2")
        };
        measure(name, || {
            let answer = fence.for_session(&input);
            assert!(matches!(answer, SessionFence::Unavailable(_)), "{answer:?}");
        });
    }
    for name in ["aws", "op"] {
        measure(name, || {
            let start = fence.unfenced_start(Path::new(name), &[], Some(&path));
            assert!(start.is_ok(), "{start:?}");
        });
    }
    if !cfg!(debug_assertions) {
        assert!(p95 < Duration::from_millis(30), "{p95:?}");
    }
}

/// One call of git in `folder`, as GOAT makes it.
fn git(fence: Option<&VaultFence>, folder: &Path, args: &[&str]) {
    let program = "/usr/bin/git";
    let output = match fence {
        None => {
            let mut command = std::process::Command::new(program);
            command.args(args).current_dir(folder).output().unwrap()
        }
        Some(fence) => {
            let scope = FenceScope::Work {
                folder,
                private_folders: &[],
            };
            let request = fence.decide(scope).request().unwrap().unwrap();
            let mut command = FencedCommand::new(request, program).args(args);
            command.as_std_mut().current_dir(folder);
            let child = command.spawn_std().unwrap().confirm_blocking().unwrap();
            child.wait_with_output().unwrap()
        }
    };
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{errors}");
}

/// Repositories as many as a busy machine works in.
const REPOSITORIES: usize = 30;

#[test]
#[ignore = "measures time: build goat2-sandbox and run it in a release build on a quiet machine, with --nocapture"]
fn the_time_of_git_behind_the_fence() {
    for (all, (host, brew)) in [
        ("no provider", {
            let host = Host::new();
            let brew = host.home.join("brew");
            (host, brew)
        }),
        ("a full set of providers", everything()),
    ] {
        println!("{all}");
        for i in 0..500 {
            file(&host.data.join(format!("secrets/{i}.bin")), "secret");
        }
        let repositories: Vec<PathBuf> = (0..REPOSITORIES)
            .map(|i| {
                let folder = host.home.join(format!("work/{i}"));
                files(&folder, 40, "txt");
                git(None, &folder, &["init", "-q"]);
                git(None, &folder, &["add", "-A"]);
                folder
            })
            .collect();
        let status = ["status", "--porcelain"];
        let real = host.with_the_real_launcher();
        let path = host.path(&[".local/bin", "brew/bin"]);
        let start = |config: FenceConfig| {
            let fence = VaultFence::new(config);
            fence.programs.record(&path, host.chosen.clone()).unwrap();
            if brew.exists() {
                for name in ["claude", "gemini", "node", "python3", "aws", "op"] {
                    let start = fence.unfenced_start(Path::new(name), &[], Some(&path));
                    assert!(start.is_ok(), "{name}: {start:?}");
                }
            }
            fence
        };
        let each = |fence: Option<&VaultFence>, name: &str| {
            let mut next = repositories.iter().cycle();
            measure(name, || git(fence, next.next().unwrap(), &status))
        };
        each(None, "git status without a fence");
        let text = start(FenceConfig {
            compile: host.config().compile,
            ..real.clone()
        });
        each(Some(&text), "behind it, the text compiled each time");
        let compiled = start(real);
        git(Some(&compiled), &repositories[0], &status);
        while compiled.compiled.is_working() {
            // discipline-allow: test-fixed-sleep pause between two looks in a measurement that is run by hand
            std::thread::sleep(Duration::from_millis(10));
        }
        each(Some(&compiled), "behind it, compiled before");
        let scope = |folder| FenceScope::Work {
            folder,
            private_folders: &[],
        };
        measure("of that the decision", || {
            drop(compiled.decide(scope(&repositories[0])));
        });
        each(None, "git status without a fence, again");
    }
}
