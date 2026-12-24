//! Applies the rules of a [ShellPolicy] to the commands the parser found.

use std::path::Path;

use super::parse::{Command, Direction, Unreadable, Word, parse};
use super::{ShellDecision, ShellFinding, ShellInvocation, ShellPolicy, ShellVerdict};
use crate::unix_paths::is_same_or_ancestor_bytes;

const MAX_FINDINGS: usize = 32;
/// Most words of one command.
const MAX_COMMAND_WORDS: usize = 4096;
/// Scripts inside scripts.
const MAX_SCRIPTS: usize = 64;

// The tables below are lists of words. Nothing in them is ever started.

/// Programs that start the program named somewhere in their arguments. Their options differ too much to read, so
/// every argument is judged as if it were the program.
const WRAPPERS: &str = " env command exec builtin nohup nice ionice chrt taskset time timeout gtimeout stdbuf unbuffer setsid \
    sudo doas su runuser pkexec xargs gxargs parallel find gfind fd fdfind chroot unshare nsenter setpriv capsh flock \
    script watch strace ltrace gdb lldb valgrind perf busybox toybox caffeinate systemd-run daemonize screen tmux ssh \
    docker podman kubectl entr direnv arch sandbox-exec bwrap firejail prlimit numactl choom setarch linux32 linux64 \
    ld.so entr rlwrap socat uv npx bunx pnpx mise asdf nix-shell ";
/// Wrappers that add arguments nobody can know in advance.
const ADDS_ARGUMENTS: &str = " xargs gxargs parallel find gfind fd fdfind entr ";
/// Shells whose scripts [parse] reads.
const SHELLS: &str = " sh bash dash ash zsh rbash ";
/// Shells it does not. ksh evaluates subscripts even in the arguments of printf and test.
const OTHER_SHELLS: &str = " ksh ksh93 mksh lksh oksh pdksh yash fish csh tcsh nu elvish xonsh ion rc es pwsh powershell cmd \
    osh ysh ";
/// Builtins that run, define or evaluate something their arguments only hint at.
const EVALUATING: &str = " eval . source trap alias unalias let declare typeset local readonly integer float private nameref enable \
    disable hash rehash unhash bind bindkey complete compgen compopt compctl mapfile readarray read unset getopts \
    shopt setopt unsetopt emulate zmodload autoload functions zle zstyle zcompile zparseopts zformat zpty zsocket ztcp \
    zsystem zselect vared sched print fc history pushln which-command limit unlimit noglob nocorrect - coproc \
    caller logout suspend sysopen syswrite ";
/// Variables that change what later commands are, or that a shell evaluates.
const EVALUATED_VARIABLES: &str = " PATH path FPATH fpath MODULE_PATH module_path CDPATH cdpath PS0 PS1 PS2 PS3 PS4 PROMPT PROMPT2 PROMPT3 \
    PROMPT4 RPROMPT RPS1 prompt psvar NULLCMD READNULLCMD READER POSTEDIT aliases functions commands EXECIGNORE \
    GLOBIGNORE FIGNORE HISTCMD RANDOM SECONDS SHLVL BASH_CMDS BASH_ALIASES BASH_LOADABLES_PATH STTY ";

fn lists(table: &str, word: &str) -> bool {
    !word.is_empty() && table.split_ascii_whitespace().any(|listed| listed == word)
}

fn base_name(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// An absolute path without empty, "." and ".." parts. Links are not followed: a rule names a path, and what a link
/// leads to is up to the sandbox.
fn fold(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    format!("/{}", parts.join("/"))
}

/// How sure a rule is.
#[derive(PartialEq)]
enum Match {
    No,
    Possible,
    Yes,
}

pub(super) struct Judge<'a> {
    policy: &'a ShellPolicy,
    cwd: Option<&'a Path>,
    moved: bool,
    scripts: usize,
    decision: ShellDecision,
    findings: Vec<ShellFinding>,
}

impl<'a> Judge<'a> {
    pub(super) fn new(
        policy: &'a ShellPolicy,
        cwd: Option<&'a Path>,
        decided: ShellDecision,
    ) -> Self {
        Self {
            policy,
            cwd,
            moved: false,
            scripts: 0,
            decision: decided,
            findings: Vec::new(),
        }
    }

    pub(super) fn verdict(self) -> ShellVerdict {
        ShellVerdict {
            decision: self.decision,
            findings: self.findings,
        }
    }

    /// The only place a decision changes, and it only goes up.
    fn raise(&mut self, decision: ShellDecision, reason: impl Into<String>) {
        self.decision = self.decision.max(decision);
        let reason = reason.into();
        let known = self
            .findings
            .iter()
            .any(|f| f.decision == decision && f.reason == reason);
        if !known && self.findings.len() < MAX_FINDINGS {
            self.findings.push(ShellFinding { decision, reason });
        } else if !known && self.findings.iter().all(|f| f.decision < decision) {
            // The reason for the final decision always has a place.
            self.findings.pop();
            self.findings.push(ShellFinding { decision, reason });
        }
    }

    fn unresolved(&mut self, reason: impl Into<String>) {
        self.raise(self.policy.unresolved.into(), reason);
    }

    pub(super) fn script(&mut self, script: &str) {
        self.scripts += 1;
        if self.scripts > MAX_SCRIPTS {
            return self.unresolved("too many scripts inside scripts");
        }
        let commands = match parse(script) {
            Ok(commands) => commands,
            Err(Unreadable(reason)) => {
                return self.unresolved(format!("the script cannot be read safely: {reason}"));
            }
        };
        self.moved |= commands.iter().any(|command| {
            command
                .words
                .first()
                .is_some_and(|word| matches!(word.text.as_str(), "cd" | "pushd" | "popd" | "chdir"))
        });
        for command in &commands {
            self.command(command, &[]);
        }
    }

    pub(super) fn invocation(&mut self, invocation: &ShellInvocation<'_>) {
        let mut words = Vec::with_capacity(invocation.args.len() + 1);
        for part in std::iter::once(invocation.program)
            .chain(invocation.args.iter().map(|arg| arg.as_os_str()))
        {
            let Some(text) = part.to_str() else {
                return self.unresolved("an argument is not valid UTF-8");
            };
            words.push(Word {
                text: text.to_owned(),
                fixed: true,
            });
        }
        let names = [
            invocation.resolved.map(Path::as_os_str),
            Some(invocation.argv0),
        ];
        let mut others = Vec::new();
        for name in names.into_iter().flatten() {
            match name.to_str() {
                Some(name) if name != words[0].text => others.push(name.to_owned()),
                Some(_) => {}
                None => return self.unresolved("the program's name is not valid UTF-8"),
            }
        }
        let command = Command {
            words,
            // The launcher gives the program no input it could take for a script.
            ..Command::default()
        };
        self.command(&command, &others);
    }

    /// "other_names": what else the program goes by.
    fn command(&mut self, command: &Command, other_names: &[String]) {
        for name in &command.assignments {
            if lists(EVALUATED_VARIABLES, name) || crate::policy::is_dangerous_env_key(name) {
                self.unresolved(format!("{name} changes what later commands do"));
            }
        }
        self.redirects(command);
        let words = &command.words;
        let Some(program) = words.first() else {
            return;
        };
        if words.len() > MAX_COMMAND_WORDS {
            return self.unresolved("a command has too many words");
        }
        if !program.fixed || program.text.is_empty() {
            return self.unresolved("the name of a program is only known when it runs");
        }
        let names: Vec<&str> = std::iter::once(program.text.as_str())
            .chain(other_names.iter().map(String::as_str))
            .collect();
        let mut wraps = false;
        let mut adds = false;
        for name in &names {
            let base = base_name(name);
            wraps |= lists(WRAPPERS, base)
                || base.starts_with("ld-linux")
                || base.starts_with("ld-musl");
            adds |= lists(ADDS_ARGUMENTS, base);
            self.program(name, &words[1..], false);
        }
        if !wraps {
            return;
        }
        // One flat pass over the arguments, however many wrappers stand in a row.
        adds |= words
            .iter()
            .any(|word| lists(ADDS_ARGUMENTS, base_name(&word.text)));
        for (at, word) in words.iter().enumerate().skip(1) {
            if !word.fixed {
                return self.unresolved(format!(
                    "{} may start a program only known when it runs",
                    program.text
                ));
            }
            self.program(&word.text, &words[at + 1..], adds);
        }
        // "env -S" and its kind split one argument into a command.
        for word in &words[1..] {
            if word.text.contains([' ', '\t', '\n']) {
                self.unresolved(format!(
                    "{} gets an argument that may be a command itself",
                    program.text
                ));
            }
        }
    }

    /// Judge "name" as a program with "args". "more": it gets further arguments nobody knows yet.
    fn program(&mut self, name: &str, args: &[Word], more: bool) {
        let policy = self.policy;
        let base = base_name(name);
        for rule in &policy.rules {
            let named = if rule.program.contains('/') {
                rule.program == name || (name.contains('/') && rule.program == fold(name))
            } else {
                // File systems of Macs take RM for rm.
                rule.program.eq_ignore_ascii_case(base)
            };
            if !named {
                continue;
            }
            let reason = if rule.reason.is_empty() {
                format!("a rule for {}", rule.program)
            } else {
                rule.reason.clone()
            };
            match has_args(&rule.args, args, more) {
                Match::No => {}
                Match::Possible => self.unresolved(format!(
                    "{reason} (some arguments are only known when it runs)"
                )),
                Match::Yes => self.raise(rule.decision.into(), reason),
            }
        }
        let lower = base.to_ascii_lowercase();
        // A login shell's name starts with a dash.
        let shell = lower.strip_prefix('-').unwrap_or(&lower);
        if lists(OTHER_SHELLS, shell) {
            self.unresolved(format!("scripts of {shell} are not read"));
        } else if lists(SHELLS, shell) {
            self.shell(args, more);
        } else if evaluates(base, args) {
            self.unresolved(format!("{base} may run or define something else"));
        }
    }

    /// A shell: its "-c" script is judged, everything else it could read is unknown.
    fn shell(&mut self, args: &[Word], more: bool) {
        let mut command = false;
        for (at, arg) in args.iter().enumerate() {
            if !arg.fixed {
                return self.unresolved("a shell gets an argument only known when it runs");
            }
            let text = arg.text.as_str();
            if matches!(text, "--login" | "--norc" | "--noprofile" | "--posix") {
                continue;
            }
            if let Some(flags) = text
                .strip_prefix(['-', '+'])
                .filter(|flags| !flags.is_empty())
            {
                // Not among them: s (reads its input), i (reads settings), o and O (take a name), D and others.
                if !flags.bytes().all(|b| b"abefhklmnptuvxBCEHPTc".contains(&b)) {
                    return self.unresolved(format!("the shell option {text}"));
                }
                command |= flags.contains('c');
                continue;
            }
            if !command {
                return self.unresolved("a shell runs a script file");
            }
            if more && at + 1 == args.len() {
                return self.unresolved("a shell gets arguments only known when it runs");
            }
            return self.script(text);
        }
        self.unresolved("a shell reads its commands from its input");
    }

    fn redirects(&mut self, command: &Command) {
        let policy = self.policy;
        if policy.redirects.is_empty() {
            return;
        }
        for redirect in &command.redirects {
            let target = redirect.target.text.as_str();
            let absolute = match self.cwd {
                _ if !redirect.target.fixed => None,
                _ if target.starts_with('/') => Some(fold(target)),
                Some(cwd) if !self.moved => {
                    cwd.to_str().map(|cwd| fold(&format!("{cwd}/{target}")))
                }
                _ => None,
            };
            let rules = policy
                .redirects
                .iter()
                .filter(|rule| rule.reads || redirect.direction == Direction::Write);
            for rule in rules {
                let reason = if rule.reason.is_empty() {
                    format!("a redirection to {}", rule.path.display())
                } else {
                    rule.reason.clone()
                };
                match &absolute {
                    None => {
                        self.unresolved(format!("{reason} (its target is only known when it runs)"))
                    }
                    Some(target) => {
                        let path = fold(&rule.path.to_string_lossy());
                        if is_same_or_ancestor_bytes(path.as_bytes(), target.as_bytes()) {
                            self.raise(rule.decision.into(), reason);
                        }
                    }
                }
            }
        }
    }
}

/// Whether this builtin does more than its name says. Only a few are known to be harmless with any argument, and
/// some only with plain ones.
fn evaluates(name: &str, args: &[Word]) -> bool {
    let plain = |arg: &Word| arg.fixed && !arg.text.contains('[');
    match name {
        // Assigns to its operand, subscripts included.
        "printf" => args
            .first()
            .is_some_and(|arg| !arg.fixed || arg.text.starts_with("-v")),
        "test" | "[" => args
            .iter()
            .any(|arg| arg.fixed && matches!(arg.text.as_str(), "-v" | "-R")),
        "export" => !args.iter().all(|arg| {
            let name = arg.text.split('=').next().unwrap_or_default();
            plain(&Word {
                text: name.to_owned(),
                fixed: arg.fixed || arg.text.contains('='),
            }) && !name.starts_with('-')
                && !lists(EVALUATED_VARIABLES, name)
                && !crate::policy::is_dangerous_env_key(name)
        }),
        "set" => !args.iter().all(|arg| {
            arg.fixed
                && (matches!(
                    arg.text.as_str(),
                    "errexit" | "nounset" | "pipefail" | "noglob" | "xtrace"
                ) || arg.text.strip_prefix(['-', '+']).is_some_and(|flags| {
                    !flags.is_empty() && flags.bytes().all(|b| b"efuxCo".contains(&b))
                }))
        }),
        _ => lists(EVALUATING, name),
    }
}

/// Whether all of "wanted" are among "args".
fn has_args(wanted: &[String], args: &[Word], more: bool) -> Match {
    let hidden = more || args.iter().any(|arg| !arg.fixed);
    let mut result = Match::Yes;
    for want in wanted {
        let found = if let Some(long) = want.strip_prefix("--") {
            args.iter().filter(|arg| arg.fixed).any(|arg| {
                let given = arg.text.split('=').next().unwrap_or_default();
                given.strip_prefix("--").is_some_and(|given| {
                    given == long || (!given.is_empty() && long.starts_with(given))
                })
            })
        } else if let Some(letters) = want.strip_prefix('-') {
            args.iter().any(|arg| arg.fixed && arg.text == *want)
                || letters.chars().all(|letter| {
                    args.iter().any(|arg| {
                        arg.fixed
                            && !arg.text.starts_with("--")
                            && arg
                                .text
                                .strip_prefix('-')
                                .is_some_and(|given| given.contains(letter))
                    })
                })
        } else {
            args.iter().any(|arg| arg.fixed && arg.text == *want)
        };
        if !found {
            if !hidden {
                return Match::No;
            }
            result = Match::Possible;
        }
    }
    result
}
