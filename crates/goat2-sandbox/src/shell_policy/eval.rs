//! Applies the rules of a [ShellPolicy] to the commands the parser found.

use std::path::Path;

use super::parse::{
    Command, Direction, Unreadable, Word, parse, parse_powershell_leading_invocation,
};
use super::paths::{file_names, fold, in_process_folder, is_output_stream, plain_path, spellings};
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
    ld.so rlwrap socat uv npx bunx pnpx mise asdf nix-shell ssh-agent xcrun lockf leaks taskpolicy runcon cgexec \
    systemd-inhibit start-stop-daemon faketime fakeroot proot hyperfine tini dumb-init gosu su-exec login sg newgrp dtrace dtruss xctrace chpst softlimit setlock \
    envdir proxychains4 torsocks sem genv gnice gnohup genv gstdbuf expect at batch open osascript launchctl zargs ";
/// Wrappers that hand text to a shell of another machine or user, or read commands from their input. What they run
/// is never certain.
const INTERPRETING: &str = " ssh su runuser login sg newgrp script watch parallel sem entr expect at batch osascript open launchctl \
    gdb lldb tmux screen nix-shell doas kubectl ";
/// Wrappers that take a command as the value of a short option, and the letters of those options.
const COMMAND_OPTIONS: &[(&str, &str)] = &[
    ("env", "S"),
    ("genv", "S"),
    ("su", "c"),
    ("runuser", "c"),
    ("script", "c"),
    ("flock", "c"),
    ("fd", "xX"),
    ("fdfind", "xX"),
    ("nix-shell", "p"),
    ("npx", "c"),
    ("pnpx", "c"),
    ("bunx", "c"),
];
/// Long options of wrappers that take one.
const LONG_COMMAND_OPTIONS: &[&str] = &[
    "--split-string",
    "--command",
    "--session-command",
    "--exec",
    "--exec-batch",
    "--run",
    "--call",
];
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
    caller logout suspend sysopen syswrite jobs getln r setvar unfunction compadd comparguments compcall compdescribe \
    compfiles compgroups compquote compset comptags comptry compvalues zregexparse ttyctl bye ";
/// Commands after which a relative path is no longer below the folder the script began in.
const MOVES: &str = " cd pushd popd chdir ";
/// Variables that change what later commands are, or that a shell evaluates.
const EVALUATED_VARIABLES: &str = " PATH path FPATH fpath MODULE_PATH module_path CDPATH cdpath PS0 PS1 PS2 PS3 PS4 PROMPT PROMPT2 PROMPT3 \
    PROMPT4 RPROMPT RPS1 prompt psvar NULLCMD READNULLCMD READER POSTEDIT aliases functions commands EXECIGNORE \
    GLOBIGNORE FIGNORE HISTCMD RANDOM SECONDS SHLVL BASH_CMDS BASH_ALIASES BASH_LOADABLES_PATH STTY HOME ZDOTDIR IFS TMPPREFIX \
    ARGC BAUD COLUMNS DIRSTACKSIZE EGID ERRNO EUID FUNCNEST GID HISTSIZE KEYTIMEOUT LINENO LINES LISTMAX LOGCHECK \
    MAILCHECK OPTIND PPID REPORTMEMORY REPORTTIME SAVEHIST TMOUT TRY_BLOCK_ERROR TRY_BLOCK_INTERRUPT TTYIDLE UID USERNAME \
    PERIOD status histchars HISTCHARS precmd_functions preexec_functions chpwd_functions zshexit_functions ";

fn lists(table: &str, word: &str) -> bool {
    !word.is_empty() && table.split_ascii_whitespace().any(|listed| listed == word)
}

fn base_name(word: &str) -> &str {
    word.rsplit(['/', '\\']).next().unwrap_or(word)
}

/// Invisible formatting marks and non-breaking spaces that can disguise command or argument names.
pub(super) fn is_invisible_or_nbsp(c: char) -> bool {
    matches!(
        c,
        '\u{00a0}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{206a}'..='\u{206f}'
            | '\u{feff}'
    )
}

fn strip_invisible(text: &str) -> std::borrow::Cow<'_, str> {
    if text.is_ascii() {
        std::borrow::Cow::Borrowed(text)
    } else {
        std::borrow::Cow::Owned(text.chars().filter(|c| !is_invisible_or_nbsp(*c)).collect())
    }
}

/// A name as file systems of Macs compare it: without letter case, "\u{17f}" as "s", "\u{df}" as "ss", and without
/// marks that cannot be seen (including `U+200B` zero-width space and `U+00A0` non-breaking space).
/// Two spellings of an accent stay different.
pub(super) fn plain(name: &str) -> String {
    let once = |text: &str| {
        text.chars()
            .filter(|c| !is_invisible_or_nbsp(*c))
            .flat_map(char::to_uppercase)
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    // The capital form of "\u{df}" needs a second round.
    if name.is_ascii() {
        name.to_ascii_lowercase()
    } else {
        once(&once(name))
    }
}

/// The name of a program for the tables below.
fn program_name(word: &str) -> String {
    plain(base_name(word))
}

/// One file that is many programs and goes by the name it is started with.
const MULTI_CALL: &str = " busybox toybox coreutils ";

/// Whether two different names may still be one, because an accent has two spellings.
fn hard_to_compare(a: &str, b: &str) -> bool {
    a != b && !a.is_ascii() && !b.is_ascii()
}

/// Whether setting this variable changes what later commands are or do.
fn steers(name: &str) -> bool {
    lists(EVALUATED_VARIABLES, name) || crate::policy::is_dangerous_env_key(name)
}

fn is_wrapper(base: &str) -> bool {
    lists(WRAPPERS, base) || base.starts_with("ld-linux") || base.starts_with("ld-musl")
}

fn dangerous_git_config_argument(args: &[Word]) -> Option<&'static str> {
    const DANGEROUS_KEYS: &[&str] = &[
        "core.fsmonitor",
        "core.sshcommand",
        "core.hookspath",
        "credential.helper",
        "include.path",
        "includeif.",
        "filter.",
        "diff.external",
        "core.gitproxy",
        "alias.",
    ];
    let mut index = 0;
    while index < args.len() {
        let word = &args[index];
        let text = strip_invisible(&args[index].text);
        let text = text.as_ref();
        if !word.fixed && (text == "-c" || text.starts_with("-c") || text == "--config-env") {
            return Some("git configuration is not statically known");
        }
        let value = if text == "-c" || text == "--config-env" {
            index += 1;
            let Some(word) = args.get(index) else {
                return Some("git -c has no configuration value");
            };
            Some(strip_invisible(&word.text))
        } else {
            if !word.fixed && (text.starts_with("-c") || text.starts_with("--config-env=")) {
                return Some("git configuration is not statically known");
            }
            text.strip_prefix("-c")
                .filter(|value| !value.is_empty())
                .or_else(|| {
                    text.strip_prefix("--config-env=")
                        .map(|value| value.split_once('=').map_or(value, |(key, _)| key))
                })
                .map(|v| std::borrow::Cow::Owned(v.to_owned()))
        };
        if let Some(value) = value {
            let key = value
                .split_once('=')
                .map_or(value.as_ref(), |(key, _)| key)
                .to_ascii_lowercase();
            if DANGEROUS_KEYS
                .iter()
                .any(|dangerous| key == *dangerous || key.starts_with(dangerous))
            {
                return Some(
                    "git config injection can execute hooks, monitors, helpers, or external programs",
                );
            }
        }
        index += 1;
    }
    None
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
    /// The paths of the redirection rules, as written and with links followed.
    guarded: Vec<(Vec<String>, bool)>,
    cwd: Option<&'a Path>,
    moved: bool,
    /// Whether anything so far reads from a file. Linux can open that file again for writing by its number.
    reads: bool,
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
            guarded: policy
                .redirects
                .iter()
                .map(|rule| spellings(&rule.path.to_string_lossy()))
                .collect(),
            cwd,
            moved: false,
            reads: false,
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
        self.moved |= commands.iter().any(|command| may_move(&command.words));
        self.reads |= commands
            .iter()
            .flat_map(|command| &command.redirects)
            .any(|redirect| redirect.direction == Direction::Read);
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
            words.push(Word::literal(text));
        }
        let resolved = invocation
            .resolved
            .filter(|file| !lists(MULTI_CALL, &program_name(&file.to_string_lossy())));
        let names = [resolved.map(Path::as_os_str), Some(invocation.argv0)];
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
        self.moved |=
            may_move(&command.words) || others.iter().any(|name| is_wrapper(&program_name(name)));
        self.command(&command, &others);
    }

    /// "other_names": what else the program goes by.
    fn command(&mut self, command: &Command, other_names: &[String]) {
        for name in &command.assignments {
            if steers(name) {
                self.unresolved(format!("{name} changes what later commands do"));
            }
        }
        self.redirects(command);
        let words = &command.words;
        let Some(program) = words.first() else {
            return;
        };
        if program.fixed
            && program_name(&program.text) == "git"
            && words
                .windows(2)
                .any(|pair| pair[0].text == "-c" && !pair[1].fixed)
        {
            self.raise(
                ShellDecision::Deny,
                "git configuration is not statically known",
            );
        }
        if words.len() > MAX_COMMAND_WORDS {
            return self.unresolved("a command has too many words");
        }
        if !program.fixed || program.text.is_empty() {
            return self.unresolved("the name of a program is only known when it runs");
        }
        let real = self.linked_names(&program.text);
        let names: Vec<&str> = std::iter::once(program.text.as_str())
            .chain(real.iter().map(String::as_str))
            .chain(other_names.iter().map(String::as_str))
            .collect();
        let mut wraps = false;
        let mut adds = false;
        for name in &names {
            let base = program_name(name);
            wraps |= is_wrapper(&base);
            adds |= lists(ADDS_ARGUMENTS, &base);
            self.program(name, &words[1..], false, true);
        }
        if !wraps {
            return;
        }
        // One flat pass over the arguments, however many wrappers stand in a row.
        adds |= words
            .iter()
            .any(|word| lists(ADDS_ARGUMENTS, &program_name(&word.text)));
        // Whether a program that adds arguments came before, and whether it was another one than find.
        let mut added = false;
        let mut by_input = false;
        // Only these start a builtin.
        let builtins = names
            .iter()
            .any(|name| matches!(program_name(name).as_str(), "command" | "builtin" | "exec"));
        let mut letters = String::new();
        for (at, word) in words.iter().enumerate() {
            let text = word.text.as_str();
            if at > 0 {
                if !word.fixed {
                    self.unresolved(format!(
                        "{} may start a program only known when it runs",
                        program.text
                    ));
                    continue;
                }
                self.program(text, &words[at + 1..], adds, builtins);
                for real in self.linked_names(text) {
                    self.program(&real, &words[at + 1..], adds, false);
                }
                // Some split one argument into a command, or join all of them into a script.
                let script = !matches!(text, ";" | "(" | ")" | "!")
                    && text.contains(|c: char| c.is_whitespace() || ";&|$`()<>\"'\\#".contains(c));
                if script || holds_command(text, &letters) {
                    self.unresolved(format!(
                        "{} gets an argument that may be a command itself",
                        program.text
                    ));
                }
                // What xargs and its kind put in from outside can be the program of a wrapper behind them.
                if added
                    && (is_wrapper(&program_name(text))
                        || takes_program(&words[at - 1], text, by_input))
                {
                    self.unresolved(format!("the input can name the program {text} starts"));
                }
                if let Some((name, _)) = text.split_once('=')
                    && steers(name)
                {
                    self.unresolved(format!("{name} changes what later commands do"));
                }
            }
            let base = program_name(text);
            if lists(ADDS_ARGUMENTS, &base) {
                added = true;
                by_input |= !matches!(base.as_str(), "find" | "gfind");
            }
            for (wrapper, options) in COMMAND_OPTIONS {
                if *wrapper == base && !letters.contains(options) {
                    letters.push_str(options);
                }
            }
        }
    }

    /// The files a program's path leads to, one link after the other, that have another name. A multi-call file
    /// says nothing by its own name, but the links to it do.
    fn linked_names(&mut self, program: &str) -> Vec<String> {
        if !program.contains('/') {
            return Vec::new();
        }
        let path = match self.cwd.and_then(Path::to_str) {
            _ if program.starts_with('/') => program.to_owned(),
            Some(cwd) if !self.moved => format!("{cwd}/{program}"),
            _ => return Vec::new(),
        };
        let Some(mut files) = file_names(&path) else {
            self.unresolved(format!("what {program} leads to is not certain"));
            return Vec::new();
        };
        let own = program_name(program);
        files.retain(|file| {
            let base = program_name(file);
            base != own && !lists(MULTI_CALL, &base)
        });
        files
    }

    /// Judge "name" as a program with "args". "more": it gets further arguments nobody knows yet. "builtins": it can be
    /// one of the shell's own.
    fn program(&mut self, name: &str, args: &[Word], more: bool, builtins: bool) {
        let policy = self.policy;
        let base = program_name(name);
        if base == "git"
            && let Some(reason) = dangerous_git_config_argument(args)
        {
            self.raise(ShellDecision::Deny, reason);
        }
        // On Linux /proc/self/exe is the shell itself.
        if in_process_folder(name)
            || base == "exe"
            || (lists(MOVES, &base) && args.iter().any(|arg| in_process_folder(&arg.text)))
        {
            self.unresolved(format!("{name} leads to other files in every process"));
        }
        for rule in &policy.rules {
            let listed = program_name(&rule.program);
            if hard_to_compare(&listed, &base) {
                self.unresolved(format!("{name} may be {}", rule.program));
            }
            if listed != base {
                continue;
            }
            // Which file a plain name, a relative path or a link leads to is only known when it runs.
            let this_file = !rule.program.contains('/')
                || (name.starts_with('/')
                    && plain_path(&fold(&rule.program)) == plain_path(&fold(name)));
            let reason = if rule.reason.is_empty() {
                format!("a rule for {}", rule.program)
            } else {
                rule.reason.clone()
            };
            match has_args(&rule.args, args, more) {
                Match::No => {}
                _ if !this_file => self.unresolved(format!("{reason} ({name} may be that file)")),
                Match::Possible => self.unresolved(format!(
                    "{reason} (some arguments are only known when it runs)"
                )),
                Match::Yes => self.raise(rule.decision.into(), reason),
            }
        }
        // A login shell's name starts with a dash, another version's ends with its number.
        let shell = base.strip_prefix('-').unwrap_or(&base);
        let shell_stem = shell.strip_suffix(".exe").unwrap_or(shell);
        let family = shell_stem
            .trim_end_matches(|c: char| c.is_ascii_digit() || matches!(c, '.' | '-' | '_'));
        if matches!(shell_stem, "pwsh" | "powershell") || matches!(family, "pwsh" | "powershell") {
            self.powershell(shell_stem, args, more);
        } else if lists(OTHER_SHELLS, shell_stem) || lists(OTHER_SHELLS, family) {
            self.unresolved(format!("scripts of {shell} are not read"));
        } else if lists(SHELLS, shell_stem) || lists(SHELLS, family) {
            self.shell(args, more);
        } else if lists(INTERPRETING, &base) {
            self.unresolved(format!("{base} may run commands from elsewhere"));
        } else if builtins && evaluates(&base, args) {
            self.unresolved(format!("{base} may run or define something else"));
        }
    }

    pub(super) fn powershell_script(&mut self, script: &str) {
        self.scripts += 1;
        if self.scripts > MAX_SCRIPTS {
            return self.unresolved("too many scripts inside scripts");
        }
        let leading = match parse_powershell_leading_invocation(script) {
            Ok(leading) => leading,
            Err(Unreadable(reason)) => {
                return self.unresolved(format!(
                    "the PowerShell script cannot be read safely: {reason}"
                ));
            }
        };
        if leading.has_trailing_syntax {
            self.unresolved("PowerShell script contains trailing syntax that is not fully parsed");
        }
        let Some(command) = leading.command else {
            return;
        };
        let mut others = Vec::new();
        if let Some(first) = command.words.first().filter(|w| w.fixed) {
            let normalized = program_name(&first.text);
            if matches!(
                normalized.as_str(),
                "iex"
                    | "invoke-expression"
                    | "icm"
                    | "invoke-command"
                    | "saps"
                    | "start-process"
                    | "start"
                    | "sal"
                    | "set-alias"
            ) {
                self.unresolved(format!("{normalized} executes dynamic PowerShell commands"));
            }
            for ext in [".exe", ".cmd", ".bat", ".com"] {
                if let Some(stem) = normalized.strip_suffix(ext)
                    && !stem.is_empty()
                {
                    others.push(stem.to_owned());
                    break;
                }
            }
        }
        self.moved |= may_move(&command.words);
        self.command(&command, &others);
    }

    /// Judge a `pwsh` / `powershell` invocation: keep PowerShell fail-closed via `unresolved`,
    /// and additionally evaluate the leading command inside `-Command` / `-c` so denied rules
    /// (e.g. `rm -rf`, `git push --force`) still escalate to `Deny`.
    fn powershell(&mut self, shell_name: &str, args: &[Word], more: bool) {
        self.unresolved(format!("scripts of {shell_name} are not read"));
        if let Some(script) = extract_powershell_command_script(args) {
            if more {
                self.unresolved("a shell gets arguments only known when it runs");
            }
            self.powershell_script(&script);
        }
    }

    /// A shell: its "-c" script is judged, everything else it could read is unknown.
    fn shell(&mut self, args: &[Word], more: bool) {
        let mut command = false;
        for arg in args {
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
                // Only those that mean the same to every shell. Not among them: s (reads its input), i (reads
                // settings), o (takes a name) and b (ends the options in zsh).
                if text.starts_with('+') || !flags.bytes().all(|b| b"efnuvxlc".contains(&b)) {
                    return self.unresolved(format!("the shell option {text}"));
                }
                command |= flags.contains('c');
                continue;
            }
            if !command {
                return self.unresolved("a shell runs a script file");
            }
            if more {
                self.unresolved("a shell gets arguments only known when it runs");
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
                _ if target.starts_with('/') => Some(target.to_owned()),
                Some(cwd) if !self.moved => cwd.to_str().map(|cwd| format!("{cwd}/{target}")),
                _ => None,
            };
            let (targets, certain) =
                if redirect.target.fixed && is_output_stream(target) && !self.reads {
                    (vec![target.to_owned()], true)
                } else {
                    absolute.as_deref().map_or((Vec::new(), false), spellings)
                };
            for (at, rule) in policy.redirects.iter().enumerate() {
                if !rule.reads && redirect.direction != Direction::Write {
                    continue;
                }
                let reason = if rule.reason.is_empty() {
                    format!("a redirection to {}", rule.path.display())
                } else {
                    rule.reason.clone()
                };
                let (guarded, rule_certain) = &self.guarded[at];
                let pairs = || {
                    targets
                        .iter()
                        .flat_map(|a| guarded.iter().map(move |b| (a, b)))
                };
                if pairs().any(|(target, path)| {
                    is_same_or_ancestor_bytes(path.as_bytes(), target.as_bytes())
                }) {
                    self.raise(rule.decision.into(), reason);
                } else if !certain
                    || !rule_certain
                    || pairs().any(|(target, path)| hard_to_compare(target, path))
                {
                    self.unresolved(format!("{reason} (its target may lead there)"));
                }
            }
        }
    }
}

/// Whether "text" stands where a program is named although it is filled in later, or lets such a place be chosen.
/// "by_input": a program such as xargs reads it, where some options choose a placeholder. In find they are tests.
fn takes_program(before: &Word, text: &str, by_input: bool) -> bool {
    let option = text
        .strip_prefix('-')
        .is_some_and(|letters| !letters.starts_with('-') && letters.contains(['I', 'i', 'J']));
    let long = text
        .split('=')
        .next()
        .is_some_and(|name| name.len() > 2 && "--replace".starts_with(name));
    let filled = text.contains('{')
        && matches!(
            before.text.as_str(),
            "-exec" | "-execdir" | "-ok" | "-okdir" | "-x" | "-X" | "--exec" | "--exec-batch"
        );
    (by_input && (option || long)) || filled
}

/// Whether a command may leave the folder it runs in, or start another one elsewhere.
fn may_move(words: &[Word]) -> bool {
    words.first().is_some_and(|first| {
        let base = program_name(&first.text);
        !first.fixed || is_wrapper(&base) || lists(MOVES, &base)
    })
}

/// Whether an option holds a command in the same word. "letters" are the short options that take one.
fn holds_command(text: &str, letters: &str) -> bool {
    if let Some((name, _)) = text.split_once('=')
        && name.len() > 2
        && LONG_COMMAND_OPTIONS
            .iter()
            .any(|long| long.starts_with(name))
    {
        return true;
    }
    text.strip_prefix('-')
        .filter(|options| !options.starts_with('-'))
        .and_then(|options| options.split_once(|letter| letters.contains(letter)))
        .is_some_and(|(_, value)| !value.is_empty())
}

fn is_number(word: &Word) -> bool {
    let digits = word.text.strip_prefix(['-', '+']).unwrap_or(&word.text);
    word.number || (word.fixed && !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether this builtin does more than its name says. zsh computes the numbers that builtins take, and a
/// subscript in such a number can hold a command. So these take plain numbers only.
fn evaluates(name: &str, args: &[Word]) -> bool {
    match name {
        "exit" | "return" | "shift" | "break" | "continue" | "wait" => !args.iter().all(is_number),
        "printf" => !plain_printf(args),
        "test" => !plain_test(args),
        "[" => match args.split_last() {
            Some((last, args)) if last.fixed && last.text == "]" => !plain_test(args),
            _ => true,
        },
        "ulimit" | "umask" | "kill" => args.iter().any(|arg| !arg.fixed || arg.text.contains('[')),
        "export" => !args.iter().all(|arg| {
            // dash splits the value into more assignments when it is not quoted.
            let name = arg.text.split('=').next().unwrap_or_default();
            let named = !name.is_empty()
                && !name.starts_with(|c: char| c.is_ascii_digit())
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
            named && !arg.splits && (arg.fixed || name.len() < arg.known) && !steers(name)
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

/// printf with a known format whose numbers, if it takes any, are plain.
fn plain_printf(args: &[Word]) -> bool {
    let Some((format, values)) = args.split_first() else {
        return true;
    };
    if !format.fixed || format.text.starts_with('-') {
        return false;
    }
    let mut rest = format.text.as_str();
    // Other escapes can spell a percent sign.
    let mut texts_only = rest
        .replace("\\\\", "")
        .split('\\')
        .skip(1)
        .all(|escape| escape.starts_with(['n', 't', 'r', 'a', '"', '\'']));
    while let Some(at) = rest.find('%') {
        let width = |c: char| c.is_ascii_digit() || matches!(c, '-' | '.');
        let after = rest[at + 1..].trim_start_matches(width);
        texts_only &= after.starts_with(['s', 'b', 'c', '%']);
        rest = after.get(1..).unwrap_or_default();
    }
    texts_only || values.iter().all(is_number)
}

/// The forms of test that only look at a file or compare texts, and plain numbers.
fn plain_test(args: &[Word]) -> bool {
    let args = match args {
        [not, rest @ ..] if not.fixed && not.text == "!" => rest,
        all => all,
    };
    if args.iter().any(|arg| arg.splits && !arg.number) {
        return false;
    }
    match args {
        [] | [_] => true,
        [operator, _] => {
            operator.fixed
                && matches!(
                    operator.text.as_str(),
                    "-n" | "-z"
                        | "-b"
                        | "-c"
                        | "-d"
                        | "-e"
                        | "-f"
                        | "-g"
                        | "-h"
                        | "-k"
                        | "-L"
                        | "-p"
                        | "-r"
                        | "-s"
                        | "-S"
                        | "-u"
                        | "-w"
                        | "-x"
                        | "-O"
                        | "-G"
                )
        }
        [left, operator, right] if operator.fixed => match operator.text.as_str() {
            "=" | "==" | "!=" => [left, right].iter().all(|side| !side.text.contains('[')),
            "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge" => is_number(left) && is_number(right),
            _ => false,
        },
        _ => false,
    }
}

/// Extract the inline script string from `pwsh`/`powershell` `-Command` / `-c` arguments.
fn extract_powershell_command_script(args: &[Word]) -> Option<String> {
    let mut index = 0;
    while index < args.len() {
        let word = &args[index];
        if !word.fixed {
            return None;
        }
        let lowered = plain(&word.text);
        if lowered == "-c"
            || (lowered.starts_with("-c") && "-command".starts_with(&lowered))
            || lowered == "/c"
        {
            let rest = &args[index + 1..];
            if rest.is_empty() || rest.iter().any(|w| !w.fixed) {
                return None;
            }
            let joined = rest
                .iter()
                .map(|w| w.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            return (!joined.trim().is_empty()).then_some(joined);
        }
        if matches!(
            lowered.as_str(),
            "-noprofile"
                | "-nop"
                | "-nologo"
                | "-nol"
                | "-noninteractive"
                | "-noni"
                | "-noexit"
                | "-sta"
                | "-mta"
        ) {
            index += 1;
            continue;
        }
        if matches!(
            lowered.as_str(),
            "-executionpolicy"
                | "-ep"
                | "-windowstyle"
                | "-w"
                | "-inputformat"
                | "-outputformat"
                | "-workingdirectory"
                | "-wd"
        ) {
            index += 2;
            continue;
        }
        return None;
    }
    None
}

/// Whether all of "wanted" are among "args".
fn has_args(wanted: &[String], args: &[Word], more: bool) -> Match {
    let hidden = more || args.iter().any(|arg| !arg.fixed);
    let mut result = Match::Yes;
    for want in wanted {
        let found = if let Some(long) = want.strip_prefix("--") {
            args.iter().filter(|arg| arg.fixed).any(|arg| {
                let text = strip_invisible(&arg.text);
                let given = text.split('=').next().unwrap_or_default();
                given.strip_prefix("--").is_some_and(|given| {
                    given == long || (!given.is_empty() && long.starts_with(given))
                })
            })
        } else if let Some(letters) = want.strip_prefix('-') {
            args.iter()
                .any(|arg| arg.fixed && strip_invisible(&arg.text) == *want)
                || letters.chars().all(|letter| {
                    args.iter().any(|arg| {
                        if !arg.fixed {
                            return false;
                        }
                        let text = strip_invisible(&arg.text);
                        !text.starts_with("--")
                            && text
                                .strip_prefix('-')
                                .is_some_and(|given| given.contains(letter))
                    })
                })
        } else {
            args.iter()
                .any(|arg| arg.fixed && strip_invisible(&arg.text) == *want)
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
