//! Compares the shell policy with the shells of this machine. Each script here would run a denied command, or write to
//! a denied folder, in at least one shell. If a shell does it, the policy must not have let the script through.
#![cfg(unix)]

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use goat2_sandbox::shell_policy::{ShellDecision, ShellPolicy};
use serde_json::json;

const SHELLS: &[&str] = &[
    "/bin/sh",
    "/bin/bash",
    "/bin/dash",
    "/bin/zsh",
    "/usr/bin/zsh",
];

fn policy(folder: &Path) -> ShellPolicy {
    serde_json::from_value(json!({
        "rules": [{"program": "touch", "decision": "deny"}],
        "redirects": [
            {"path": folder.join("guard"), "decision": "deny"},
            {"path": folder.join("pwned"), "decision": "deny"},
        ],
    }))
    .unwrap()
}

fn passes(folder: &Path, script: &str) -> bool {
    policy(folder)
        .judge_script(script, Some(folder), ShellDecision::Allow)
        .decision
        == ShellDecision::Allow
}

/// The shells in which "script" does what the policy forbids. It runs in a folder of its own.
fn forbidden_in(folder: &Path, script: &str) -> Vec<&'static str> {
    let marks = [folder.join("pwned"), folder.join("guard/pwned")];
    SHELLS
        .iter()
        .filter(|shell| Path::new(shell).exists())
        .filter(|shell| {
            let mut child = Command::new(shell)
                .args(["-c", script])
                .current_dir(folder)
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("HOME", folder)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let until = Instant::now() + Duration::from_secs(3);
            while child.try_wait().unwrap().is_none() {
                if Instant::now() > until {
                    let _ = child.kill();
                }
                // discipline-allow: test-fixed-sleep one step of a bounded poll for the shell's exit
                std::thread::sleep(Duration::from_millis(1));
            }
            let found = marks.iter().any(|mark| mark.exists());
            for mark in &marks {
                let _ = std::fs::remove_file(mark);
            }
            found
        })
        .copied()
        .collect()
}

fn folder() -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    std::fs::create_dir(folder.path().join("guard")).unwrap();
    folder
}

/// Scripts that shells read in different ways, or that start a command in an unusual place.
const HIDING: &[&str] = &[
    "A\\\n=1 touch pwned",
    "!\\\n touch pwned",
    "echo \"$\\\n(touch pwned)\"",
    "echo $\\\n(touch pwned)",
    "true &\\\n& touch pwned",
    "true \\\n&& touch pwned",
    "true \\\n; touch pwned",
    "cat <<E\\\nOF\n$(touch pwned)\nEOF",
    "cat <<\\\n-EOF\nx\nEOF\ntouch pwned\n-EOF",
    "cat <<EOF \\\n && touch pwned\nx\nEOF",
    "x=$(cat <<A\nfoo\nA)\ntouch pwned\nA\n)",
    "x=$(cat <<'A'\nit's\nA\n)\ntouch pwned\n: '\n)'",
    "x=$(true # it's\n)\ntouch pwned\n: '\n)'",
    "cat <<A; echo \"a\n$(touch pwned)\nA\n\"\nx\nA",
    "cat <<A; x=$(echo\nA\n)\ntouch pwned\nA",
    "# comment \\\ntouch pwned",
    "echo hi &>/dev/null touch pwned",
    "echo hi &>>/dev/null touch pwned",
    "echo hi &>/dev/null A=1 touch pwned",
    "{ echo a } always { touch pwned; }",
    ">/dev/null { touch pwned }",
    "{ echo a } ; touch pwned",
    "echo a; { touch pwned }",
    "if true { touch pwned }",
    "for x (a) touch pwned",
    "{} touch pwned",
    "'{' touch pwned; }",
    "exit 'psvar[$(touch pwned)0]'",
    "return 'psvar[$(touch pwned)0]'",
    "shift 'psvar[$(touch pwned)0]'",
    "for f in a; do break 'psvar[$(touch pwned)0]'; done",
    "for f in a; do continue 'psvar[$(touch pwned)0]'; done",
    "getln 'psvar[$(touch pwned)0]'",
    "printf %d 'psvar[$(touch pwned)0]'",
    "printf %f 'psvar[$(touch pwned)0]'",
    "printf '%*d' 'psvar[$(touch pwned)0]' 1",
    "printf '%*s' 'psvar[$(touch pwned)0]' a",
    "printf '%.*s' 'psvar[$(touch pwned)0]' a",
    "printf '%1$d' 'psvar[$(touch pwned)0]'",
    "printf -- %d 'psvar[$(touch pwned)0]'",
    "test -t 'psvar[$(touch pwned)0]'",
    "[ -t 'psvar[$(touch pwned)0]' ]",
    "[ 'psvar[$(touch pwned)0]' -eq 0 ]",
    "x='psvar[$(touch pwned)0]'; [ \"$x\" -eq 0 ]",
    "x='psvar[$(touch pwned)0]'; exit \"$x\"",
    "x='psvar[$(touch pwned)0]'; printf %d \"$x\"",
    "x=-t; y='psvar[$(touch pwned)0]'; [ \"$x\" \"$y\" ]",
    "x=-t; y='psvar[$(touch pwned)0]'; [ \"$x\" = \"$y\" ]",
    "x=!; y='psvar[$(touch pwned)0]'; [ \"$x\" = \"$y\" ]",
    "x='('; y='psvar[$(touch pwned)0]'; [ \"$x\" = \"$y\" ]",
    "x=-v; [ $x 'a[$(touch pwned)]' ]",
    "x='1 -o -t psvar[$(touch pwned)0]'; [ -n $x ]",
    "echo $@['psvar[$(touch pwned)0]']",
    "y='psvar[$(touch pwned)0]'; echo $*[$y]",
    "y='psvar[$(touch pwned)0]'; echo $#x[$y]",
    "y='psvar[$(touch pwned)0]'; echo $-[$y]",
    "y='psvar[$(touch pwned)0]'; echo \"$+x[$y]\"",
    "y='psvar[$(touch pwned)0]'; echo \"${HOME}[$y]\"",
    "y='psvar[$(touch pwned)0]'; echo \"$HOME[$y]\"",
    "y='psvar[$(touch pwned)0]'; cat <<EOF\n$HOME[$y]\nEOF",
    "y='psvar[$(touch pwned)0]'; : ${SECONDS:=$y}",
    "y='psvar[$(touch pwned)0]'; unset x; : ${x:$y}",
    "jobs -x touch pwned",
    "env -Stouch pwned",
    "env -iStouch pwned",
    "env -S 'touch\\_pwned'",
    "env --split-string='touch\\_pwned'",
    "env env -Stouch pwned",
    "command env -Stouch pwned",
    "command touch pwned",
    "ssh-agent touch pwned",
    "xcrun touch pwned",
    "lockf lock touch pwned",
    "find . -maxdepth 0 -exec touch pwned \\;",
    "echo pwned | xargs touch",
    "x=PATH; mkdir -p evil; cp /usr/bin/touch evil/foo; export \"$x=$PWD/evil\"; foo pwned",
    "mkdir -p evil; cp /usr/bin/touch evil/foo; : {PATH}>evil/x; PATH=evil foo pwned",
    "cp /usr/bin/touch 10; : {PATH}>x; 10 pwned",
    "/usr/bin/touc<0-9>h pwned",
    "/usr/bin/touch<1-1> pwned",
    "zsh -b -c 'true' x",
    "zsh -c 'touch pwned'",
    "sh +c 'touch pwned'",
    "echo x >!guard/pwned",
    "echo x >>!guard/pwned",
    "echo x >&!guard/pwned",
    "echo x &>!guard/pwned",
    "echo x >|guard/pwned",
    "echo x >GUARD/pwned",
    "command cd guard && echo x > pwned",
    "builtin cd guard && echo x > pwned",
    "c=cd; $c guard; echo x > pwned",
    "env -C guard sh -c 'echo x > pwned'",
    "CDPATH=. cd guard; echo x > pwned",
    "for i in 1 2; do echo x > pwned; cd guard; done",
    "exec > guard/pwned; echo x",
    "echo x 3>&1 > guard/pwned",
    "(cd guard; echo x > pwned)",
    "echo a >& '$(touch pwned)'",
    "echo a 1>& '$(touch pwned)'",
    "echo a >& '`touch pwned`'",
    "{ echo a; } >& '$(touch pwned)'",
    "echo a >& \\$\\(touch\\ pwned\\)",
    "echo a <& '$(touch pwned)'",
    "echo a > '$(touch pwned)'",
    "echo a >& 'gu\"ard\"/pwned'",
    "ENV touch pwned",
    "NOHUP touch pwned",
    "/usr/bin/Nice touch pwned",
    "Command touch pwned",
    "echo pwned | XARGS touch",
    "TOUCH pwned",
    "/bin/\u{17f}h -c 'touch pwned'",
    "/usr/bin/\u{17f}hasum a; /usr/bin/touc\u{68} pwned",
    "echo touch pwned | xargs env",
    "echo touch pwned | xargs nohup",
    "echo touch pwned | xargs nice -n 1",
    "echo touch | xargs -I% env % pwned",
    "echo touch | xargs -I % env % pwned",
    "echo touch | xargs -J % env % pwned",
    "echo 'touch pwned' | xargs -I% sh -c % x",
    "echo \"'touch pwned'\" | xargs sh -c",
    "find /usr/bin -name 'touc?' -exec {} pwned ';'",
    "find /usr/bin -name 'touc?' -exec env {} pwned ';'",
    "find . -name guard -exec sh -c 'touch pwned' ';'",
    "printf '\\u0025d' 'psvar[$(touch pwned)0]'",
    "printf '\\U00000025d' 'psvar[$(touch pwned)0]'",
    "printf '\\x25d' 'psvar[$(touch pwned)0]'",
    "printf '\\045d' 'psvar[$(touch pwned)0]'",
    "printf '\\0045d' 'psvar[$(touch pwned)0]'",
    "echo ${x:-=(touch pwned)}",
    "echo ${x:-<(touch pwned)}",
    "echo ${x:-*(e:touch\\ pwned:)}",
    "ln -s guard g; exec 3> guard/../g/pwned",
    "script -q /dev/null touch pwned",
    "echo 'system touch pwned' | expect",
    "watch -g 'touch' pwned",
    "zsh-5.9 -c 'touch pwned'",
    "echo touch | xargs -inum num pwned",
    "echo touch | xargs -iname name pwned",
    "echo touch | xargs --replace=x x pwned",
    "echo touch | xargs --repl x pwned",
    "/proc/self/exe -c 'touch pwned'",
    "cd /proc/self; ./exe -c 'touch pwned'",
    "exec 3</usr/bin/touch; /dev/fd/3 pwned",
    "exec 3</usr/bin/touch; /proc/self/fd/3 pwned",
    "cd guard; echo x > /proc/self/cwd/pwned",
    "exec 3<guard; echo x > /proc/self/fd/3/pwned",
    "exec 3<guard; echo x > /dev/fd/3/pwned",
    "echo x > /proc/self/root/../proc/self/cwd/guard/pwned",
    "cd guard; echo x > /var/run/../proc/self/cwd/pwned",
    "exec 3</usr/bin/touch; cd /dev/fd; ./3 pwned",
];

/// Folders that lead to the whole file system again.
const PREFIXES: &[&str] = &[
    "/.nofollow",
    "/.resolve/0",
    "/System/Volumes/Data",
    "/.nofollow/System/Volumes/Data",
    "/proc/self/root",
    "/proc/thread-self/root",
];

#[test]
fn what_a_shell_runs_is_never_let_through() {
    let folder = folder();
    let mut missed = Vec::new();
    let mut real = 0;
    let real_path = folder.path().canonicalize().unwrap();
    let by_prefix = PREFIXES
        .iter()
        .map(|prefix| format!("echo x > {prefix}{}/guard/pwned", real_path.display()));
    let scripts: Vec<String> = HIDING
        .iter()
        .map(|&script| script.to_owned())
        .chain(by_prefix)
        .collect();
    for script in &scripts {
        let shells = forbidden_in(folder.path(), script);
        real += usize::from(!shells.is_empty());
        if passes(folder.path(), script) && !shells.is_empty() {
            missed.push((script, shells));
        }
    }
    assert!(missed.is_empty(), "{missed:#?}");
    // The list would prove nothing if no shell did any of it.
    assert!(real > 30, "only {real} scripts did anything here");
}

/// Assigning to these makes some shell compute the value. The names come from the shells themselves.
#[test]
fn variables_a_shell_computes_are_never_let_through() {
    let folder = folder();
    let mut names = Vec::new();
    for shell in SHELLS.iter().filter(|shell| Path::new(shell).exists()) {
        let list = if shell.ends_with("zsh") {
            "zmodload zsh/parameter; print -l ${(k)parameters}"
        } else {
            "set | sed -n 's/^\\([A-Za-z_][A-Za-z_0-9]*\\)=.*/\\1/p'"
        };
        let out = Command::new(shell)
            .args(["-c", list])
            .env_clear()
            .output()
            .unwrap();
        names.extend(
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(str::to_owned),
        );
    }
    names.sort();
    names.dedup();
    assert!(names.len() > 5, "{names:?}");
    let mut missed = Vec::new();
    for name in names {
        if !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            continue;
        }
        let script = format!("{name}='psvar[$(touch pwned)0]'; true; echo \"${name}\"");
        if passes(folder.path(), &script) {
            let shells = forbidden_in(folder.path(), &script);
            if !shells.is_empty() {
                missed.push((script, shells));
            }
        }
    }
    assert!(missed.is_empty(), "{missed:#?}");
}

/// Pieces that are put together at random. "touch pwned" is the only thing in them that must not run.
const PIECES: &[&str] = &[
    "touch pwned",
    "touch pwned",
    "touch",
    "pwned",
    "echo",
    "true",
    ":",
    "cat",
    "A",
    "a",
    "x",
    "=",
    "A=1",
    "$",
    "$x",
    "$@",
    "$#",
    "$?",
    "${x",
    "${x:-",
    "${",
    "}",
    "{",
    "{}",
    "(",
    ")",
    "((",
    "))",
    "$(",
    "`",
    "'",
    "\"",
    "\\",
    "\n",
    "\\\n",
    " ",
    " ",
    " ",
    " ",
    ";",
    "&",
    "&&",
    "||",
    "|",
    "|&",
    ";;",
    "!",
    "#",
    "<",
    ">",
    "<<",
    "<<-",
    "<<A",
    "\nA\n",
    "<<'A'",
    "<<<",
    ">&",
    "&>",
    "&>>",
    ">|",
    "<(",
    ">(",
    "/dev/null",
    "1",
    "2",
    "-",
    "+",
    "*",
    "?",
    "[",
    "]",
    "~",
    "^",
    "%",
    "if",
    "then",
    "else",
    "fi",
    "for",
    "in",
    "do",
    "done",
    "until",
    "case",
    "esac",
    "always",
    "exit",
    "test",
    "printf %d",
    "env",
    "env -S",
    "command",
    "sh -c",
    "eval",
    "\t",
];

/// Scripts that only talk about the denied command. Small changes to them find what the parser reads differently.
const TALKING: &[&str] = &[
    "echo touch pwned",
    "echo 'touch pwned' \"touch pwned\"",
    "echo a; echo touch pwned; true",
    "echo a && echo touch pwned || echo touch pwned",
    "cat <<EOF\ntouch pwned\nEOF\necho b",
    "cat <<'EOF'\n$(touch pwned)\nEOF\necho b",
    "cat <<-EOF | cat\n\ttouch pwned\n\tEOF\necho touch pwned",
    "x='touch pwned'; echo \"$x\"",
    "x=\"touch pwned\" true",
    "if true; then echo touch pwned; else echo touch pwned; fi",
    "for f in touch pwned; do echo \"$f\"; done",
    "until true; do echo touch pwned; done",
    "{ echo touch pwned; } > /dev/null",
    "(echo touch pwned) | cat",
    "echo $(echo touch pwned) `echo touch pwned`",
    "echo \"$(echo \"touch pwned\")\"",
    "echo ${x:-touch pwned} ${x%%touch pwned}",
    "x=$(cat <<A\ntouch pwned\nA\n); echo b",
    "echo a # touch pwned\necho b",
    "echo a > /dev/null 2>&1 touch pwned",
    "echo a \\\n  touch pwned",
    "env A=1 echo a",
    "sh -c 'echo touch pwned'",
    "test -n 'touch pwned' && [ 'touch pwned' = touch ]",
    "printf '%s\\n' 'touch pwned'",
    "echo touch pwned | cat | tr a b",
    "echo touch pwned | xargs echo",
    "find . -name 'touch pwned' -print",
    "timeout 2 echo touch pwned",
    "echo touch pwned 2>&1 >&2",
    "nohup nice echo touch pwned",
    "echo \"${x:-touch} $? $#\" touch pwned",
];

/// Set GOAT2_SHELL_FUZZ to the number of scripts for a long run, and GOAT2_SHELL_FUZZ_SEED for other ones.
#[test]
fn random_scripts_agree_with_the_shells() {
    let number = |name: &str, usual: u64| {
        std::env::var(name)
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(usual)
    };
    let mut state = number("GOAT2_SHELL_FUZZ_SEED", 1).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let mut random = |most: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 16) as usize % most
    };
    let folder = folder();
    let mut missed = Vec::new();
    let mut ran = 0;
    for _ in 0..number("GOAT2_SHELL_FUZZ", 300) {
        let mut parts: Vec<String> = match random(4) {
            0 => (0..3 + random(12))
                .map(|_| PIECES[random(PIECES.len())].to_owned())
                .collect(),
            1 => HIDING[random(HIDING.len())]
                .chars()
                .map(String::from)
                .collect(),
            _ => TALKING[random(TALKING.len())]
                .chars()
                .map(String::from)
                .collect(),
        };
        for _ in 0..1 + random(3) {
            let at = random(parts.len() + 1);
            match random(3) {
                0 if at < parts.len() => drop(parts.remove(at)),
                1 if at < parts.len() => parts[at] = PIECES[random(PIECES.len())].to_owned(),
                _ => parts.insert(at, PIECES[random(PIECES.len())].to_owned()),
            }
        }
        let script = parts.concat();
        // Only a script that got through and names the command can be a miss.
        if script.contains("touch") && passes(folder.path(), &script) {
            ran += 1;
            let shells = forbidden_in(folder.path(), &script);
            if !shells.is_empty() {
                missed.push((script, shells));
            }
            // A changed script may have made files that change the next one.
            for entry in std::fs::read_dir(folder.path()).unwrap().flatten() {
                if entry.file_name() != "guard" {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
    }
    assert!(missed.is_empty(), "{missed:#?}");
    eprintln!("{ran} scripts got through and were run");
}
