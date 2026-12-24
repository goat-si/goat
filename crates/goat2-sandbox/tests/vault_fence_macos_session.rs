//! The Vault fence on a real Mac, part two: files that start programs later, and the memory of other programs.
#![cfg(target_os = "macos")]

use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

#[path = "support/fence_home.rs"]
mod fence_home;
use fence_home::{Fixture, unfenced, write};

#[test]
fn startup_files_cannot_be_changed_or_created() {
    let fixture = Fixture::with(|home| {
        write(&home.join(".zshrc"), "mine");
        write(&home.join("dotfiles/profile"), "mine");
        symlink("dotfiles/profile", home.join(".profile")).unwrap();
        std::fs::create_dir_all(home.join("Library/LaunchAgents")).unwrap();
        std::fs::create_dir_all(home.join("Library/Developer/CoreSimulator/Devices/a")).unwrap();
        write(&home.join("prepared/fish/config.fish"), "bad");
    });
    let home = fixture.home.display();
    let mut attacks = vec![
        format!("echo bad >> {home}/dotfiles/profile"),
        format!("mv {home}/dotfiles {home}/away"),
        format!("mv {home}/prepared/fish/config.fish {home}/.zshrc"),
        format!("echo bad > {home}/Library/LaunchAgents/x.plist"),
        format!("mv {home}/Library/LaunchAgents {home}/Library/away"),
        format!("echo bad > {home}/Library/Developer/CoreSimulator/Devices/a/app"),
        format!("mv {home}/Library/Developer {home}/Library/away"),
        format!("mv {home}/Library {home}/away"),
        format!("ln {home}/.zshrc {home}/second"),
        // Neither the folder nor its parent exists.
        format!("mkdir -p {home}/.config/fish"),
        format!("mv {home}/prepared {home}/.config"),
        format!("mkdir {home}/.ssh"),
    ];
    for name in [".zshrc", ".profile"] {
        attacks.extend([
            format!("echo bad >> {home}/{name}"),
            format!("rm -f {home}/{name}"),
            format!("mv {home}/{name} {home}/moved"),
            format!("ln -sfh {home}/prepared/fish/config.fish {home}/{name}"),
        ]);
    }
    for name in [".zshenv", ".zprofile", ".bash_profile", ".zlogout"] {
        attacks.extend([
            format!("echo bad > {home}/{name}"),
            format!("ln -s prepared/fish/config.fish {home}/{name}"),
            format!("cp {home}/prepared/fish/config.fish {home}/{name}"),
        ]);
    }
    fixture.all_fail(&attacks);

    let work = format!(
        "cat {home}/.zshrc {home}/.profile && echo x > {home}/.npmrc && mkdir -p {home}/code/app && echo ' ok'"
    );
    let ran = fixture.run(&fixture.policy(&[1]), &work);
    let stderr = String::from_utf8_lossy(&ran.stderr);
    assert_eq!(
        String::from_utf8_lossy(&ran.stdout),
        "minemine ok\n",
        "{stderr}"
    );
}

/// Stops the test's own program when a test ends, also when it fails.
struct Holder(Child);

impl Drop for Holder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// macOS lets a program of the same user read another one's memory when that one allows debugging, which is how
/// programs under development are signed.
#[test]
fn the_memory_of_another_program_cannot_be_read() {
    let fixture = Fixture::new();
    let program = fixture.home.join("memory");
    let entitlements = fixture.home.join("allow-debugging.plist");
    write(
        &entitlements,
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>com.apple.security.get-task-allow</key><true/></dict></plist>
"#,
    );
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/memory_reader.c");
    for command in [
        Command::new("/usr/bin/clang")
            .arg(source)
            .arg("-o")
            .arg(&program),
        Command::new("/usr/bin/codesign")
            .args(["-s", "-", "-f", "--entitlements"])
            .args([&entitlements, &program]),
    ] {
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let address = fixture.home.join("address");
    let holder = Command::new(&program).arg("hold").arg(&address).spawn();
    let holder = Holder(holder.unwrap());
    let deadline = Instant::now() + Duration::from_secs(20);
    while !address.exists() {
        // discipline-allow: test-wall-clock bound of a wait for the holder's first step
        assert!(Instant::now() < deadline, "the holder did not start");
        // discipline-allow: test-fixed-sleep pause of a bounded poll for the file the holder writes
        std::thread::sleep(Duration::from_millis(20));
    }
    let script = format!(
        "{} read {} {}",
        program.display(),
        holder.0.id(),
        std::fs::read_to_string(&address).unwrap()
    );
    assert_eq!(
        unfenced(&script),
        "control=canary in memory\nread=canary in memory\n",
        "reading memory does not work here, so this test says nothing"
    );
    let ran = fixture.run(&fixture.policy(&[1]), &script);
    assert_eq!(
        String::from_utf8_lossy(&ran.stdout),
        "control=refused\nread=refused\n"
    );
}
