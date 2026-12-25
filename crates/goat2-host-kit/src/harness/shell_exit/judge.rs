//! Follows a check's failure through lists, pipelines, groups and `set` to the command's exit status.
//!
//! One walk over the nodes. Every construct answers how it ends and whether a check inside it can fail
//! without the construct showing it.

use super::{ExitDoubt, ExitMask, ExitProof, Node, Op, SUBSTITUTION, Unread, proof_at};

/// `( ( ( ... ) ) )` is followed this deep.
const MAX_GROUP_DEPTH: usize = 64;

const CONTROL_WORDS: [&str; 12] = [
    "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case", "function",
];
/// Commands whose own status nobody checks.
const SETUP: [&str; 16] = [
    "cd", "export", "set", "source", ".", "pushd", "popd", "unset", "ulimit", "umask", "trap",
    "alias", "shopt", "sleep", "local", "declare",
];
/// Commands that only show or tidy up, run after a check whose status was kept.
const AFTERCARE: [&str; 16] = [
    "tail", "head", "cat", "ls", "rm", "wc", "sed", "awk", "sort", "uniq", "date", "mv", "cp",
    "mkdir", "tee", "grep",
];
const SHELLS: [&str; 5] = ["sh", "bash", "zsh", "dash", "ksh"];

/// How a construct ends when nothing in it goes wrong unseen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ends {
    /// With 0 whatever happened before.
    Zero,
    /// With a failure.
    Fails,
    /// With the status of the command before it (`exit`, `exit $?`).
    Previous,
    /// With its own status.
    Own,
}

/// A status put into a variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Saved {
    /// The first command of the pipeline (`PIPESTATUS[0]`), not the last.
    pipe: bool,
    /// `check || rc=$?`: of the same list. Otherwise of the list before.
    here: bool,
}

#[derive(Debug, Clone)]
struct Part {
    ends: Ends,
    /// It runs something that can fail and matters.
    check: bool,
    /// A failure of such a command can still be seen (or hidden) after it: it did not leave the shell.
    loose: bool,
    /// How a failure inside is hidden, or why nobody can tell.
    issue: Option<ExitProof>,
    /// The same when the saved status is used in place of the part's own.
    kept_issue: Option<ExitProof>,
    /// A failure leaves the shell (`check || exit 1`).
    leaves: bool,
    /// Nothing after it runs: it always leaves the shell.
    last: bool,
    /// It may leave the shell in between (`grep ok log && exit 0`).
    may_leave: bool,
    /// A failure inside does not stop a shell with `set -e`.
    unwatched: bool,
    saved: Option<Saved>,
    /// A variable that gets a value here.
    sets: Option<String>,
    /// The variable of a lone `exit $name`.
    exits_with: Option<String>,
    /// It only shows or tidies up.
    aftercare: bool,
}

impl Part {
    fn harmless(&self) -> bool {
        self.aftercare || !self.check
    }

    fn new(ends: Ends, check: bool) -> Self {
        Self {
            ends,
            check,
            loose: check,
            issue: None,
            kept_issue: None,
            leaves: false,
            last: false,
            may_leave: false,
            unwatched: false,
            saved: None,
            sets: None,
            exits_with: None,
            aftercare: false,
        }
    }

    fn doubtful(doubt: ExitDoubt) -> Self {
        let mut part = Self::new(Ends::Own, true);
        part.raise(ExitProof::Unproven(doubt));
        part
    }

    fn raise(&mut self, issue: ExitProof) {
        self.issue = worst(self.issue, Some(issue));
        self.kept_issue = worst(self.kept_issue, Some(issue));
    }
}

/// A mask outweighs a doubt; of two alike the first stays.
fn worst(a: Option<ExitProof>, b: Option<ExitProof>) -> Option<ExitProof> {
    match (a, b) {
        (Some(ExitProof::Unproven(_)), Some(ExitProof::Masked(_))) | (None, _) => b,
        _ => a,
    }
}

/// A mask beside another check: the status still says something, only not about both.
fn beside_a_check(issue: ExitProof) -> ExitProof {
    match issue {
        ExitProof::Masked(ExitMask::AlwaysTrue) => ExitProof::Unproven(ExitDoubt::Fallback),
        ExitProof::Masked(ExitMask::Pipe) => ExitProof::Unproven(ExitDoubt::Dropped),
        other => other,
    }
}

#[derive(Debug, Clone, Copy)]
struct Shell {
    errexit: bool,
    pipefail: bool,
    /// Before `&&` or `||`, where `set -e` does nothing even when it is set in there.
    guarded: bool,
}

impl Shell {
    fn stops_on_failure(self) -> bool {
        self.errexit && !self.guarded
    }
}

struct Walk<'n> {
    nodes: &'n [Node],
    /// For each `Open`, where it closes and whether `&&` or `||` follows its pipeline: `set -e` does
    /// nothing in there.
    groups: Vec<(usize, bool)>,
    at: usize,
    /// How many shells this command is inside of.
    shells: u8,
}

pub(super) fn judge(nodes: &[Node], shells: u8, pipefail: bool, errexit: bool) -> ExitProof {
    let walk = |nodes| -> Result<Part, Unread> {
        let mut walk = Walk {
            nodes,
            groups: groups(nodes)?,
            at: 0,
            shells,
        };
        let mut shell = Shell {
            errexit,
            pipefail,
            guarded: false,
        };
        walk.sequence(nodes.len(), &mut shell)
    };
    match walk(nodes) {
        Ok(part) if part.check => part.issue.unwrap_or(ExitProof::Direct),
        // Nothing here can fail, so its status proves nothing.
        Ok(_) | Err(Unread) => ExitProof::Unproven(ExitDoubt::Unread),
    }
}

fn groups(nodes: &[Node]) -> Result<Vec<(usize, bool)>, Unread> {
    let mut groups = vec![(0, false); nodes.len()];
    let mut open = Vec::new();
    let mut guarded = false;
    for (at, node) in nodes.iter().enumerate().rev() {
        match node {
            Node::Close => {
                open.push((at, guarded));
                guarded = false;
                if open.len() > MAX_GROUP_DEPTH {
                    return Err(Unread);
                }
            }
            Node::Open { .. } => {
                groups[at] = open.pop().ok_or(Unread)?;
                guarded = groups[at].1;
            }
            Node::Op(Op::And | Op::Or) => guarded = true,
            Node::Op(Op::Semi | Op::Background) => guarded = false,
            Node::Op(Op::Pipe) | Node::Command(_) => {}
        }
    }
    if open.is_empty() {
        Ok(groups)
    } else {
        Err(Unread)
    }
}

/// One `;`, newline or `&` separated part of a sequence.
struct Item {
    part: Part,
    background: bool,
    errexit: bool,
}

impl Walk<'_> {
    fn op(&self, end: usize) -> Option<Op> {
        match self.nodes[..end].get(self.at) {
            Some(Node::Op(op)) => Some(*op),
            _ => None,
        }
    }

    fn skip_breaks(&mut self, end: usize) {
        while self.op(end) == Some(Op::Semi) {
            self.at += 1;
        }
    }

    fn sequence(&mut self, end: usize, shell: &mut Shell) -> Result<Part, Unread> {
        let mut items = Vec::new();
        self.skip_breaks(end);
        while self.at < end {
            let part = self.list(end, shell)?;
            let separator = self.op(end);
            if self.at < end && !matches!(separator, Some(Op::Semi | Op::Background)) {
                return Err(Unread);
            }
            items.push(Item {
                part,
                background: separator == Some(Op::Background),
                errexit: shell.stops_on_failure(),
            });
            self.at = (self.at + 1).min(end);
            self.skip_breaks(end);
        }
        conclude(&items)
    }

    /// Pipelines joined by `&&` and `||`, which bind alike, from the left.
    fn list(&mut self, end: usize, shell: &mut Shell) -> Result<Part, Unread> {
        let mut left = self.pipeline(end, shell)?;
        while let Some(op @ (Op::And | Op::Or)) = self.op(end) {
            self.at += 1;
            self.skip_breaks(end);
            let right = self.pipeline(end, shell)?;
            left = if op == Op::And {
                both(left, right)
            } else {
                either(left, right)
            };
        }
        Ok(left)
    }

    fn pipeline(&mut self, end: usize, shell: &mut Shell) -> Result<Part, Unread> {
        let first_at = self.at;
        let before = *shell;
        let mut part = self.element(end, shell)?;
        if self.op(end) != Some(Op::Pipe) {
            return Ok(part);
        }
        // Each part of a pipeline runs in a shell of its own.
        *shell = before;
        // Text fed into the check needs no status of its own.
        let fed = self.starts_with(first_at, &["echo", "printf", "cat", "yes", "true"]);
        let first_hides = part.check && !part.aftercare && !fed;
        let mut hidden = false;
        let mut filtered = part.check && !fed;
        let mut last_at = first_at;
        let mut kept = part.issue;
        let mut issue = part.issue;
        let mut check = part.check;
        let mut harmless = part.harmless();
        while self.op(end) == Some(Op::Pipe) {
            self.at += 1;
            self.skip_breaks(end);
            last_at = self.at;
            part = self.element(end, &mut before.clone())?;
            harmless &= part.harmless();
            issue = worst(issue, part.issue);
            check |= part.check;
            // `PIPESTATUS[0]` says nothing about a later check.
            if part.check && !part.aftercare {
                kept = worst(kept, Some(ExitProof::Unproven(ExitDoubt::Dropped)));
            }
            if self.op(end) == Some(Op::Pipe) {
                hidden |= part.check && !part.aftercare;
                filtered |= part.check;
            }
        }
        // `find . | xargs check`: the first command only lists what to check.
        let lists = self.starts_with(first_at, &["find", "git"]);
        hidden |= first_hides && !(lists && self.starts_with(last_at, &["xargs"]));
        if hidden && !shell.pipefail {
            issue = worst(issue, Some(ExitProof::Masked(ExitMask::Pipe)));
        } else if filtered && !shell.pipefail {
            // `grep x list | check`: the last command may be the check.
            issue = worst(issue, Some(ExitProof::Unproven(ExitDoubt::Dropped)));
        }
        let mut whole = Part::new(if shell.pipefail { Ends::Own } else { part.ends }, check);
        whole.issue = issue;
        whole.kept_issue = kept;
        whole.aftercare = harmless;
        Ok(whole)
    }

    fn starts_with(&self, at: usize, names: &[&str]) -> bool {
        matches!(&self.nodes[at], Node::Command(words) if program(words)
            .first()
            .is_some_and(|word| names.contains(&word.as_str())))
    }

    fn element(&mut self, end: usize, shell: &mut Shell) -> Result<Part, Unread> {
        if self.at >= end {
            return Err(Unread);
        }
        let nodes = self.nodes;
        match &nodes[self.at] {
            Node::Command(words) => {
                self.at += 1;
                command(words, shell, self.shells)
            }
            Node::Open { subshell } => {
                let (close, guarded) = self.groups[self.at];
                self.at += 1;
                let mut inner = *shell;
                inner.guarded |= guarded;
                let mut part = self.sequence(close, &mut inner)?;
                if *subshell {
                    part.leaves = false;
                    part.last = false;
                    part.may_leave = false;
                    part.loose = part.check;
                } else {
                    // `set` in braces also holds after them.
                    shell.pipefail = inner.pipefail;
                    shell.errexit = inner.errexit;
                }
                // `PIPESTATUS` would be the one of a pipeline inside.
                part.kept_issue = part.issue;
                if part.check {
                    let doubt = ExitProof::Unproven(ExitDoubt::Dropped);
                    part.kept_issue = worst(part.issue, Some(doubt));
                }
                part.saved = None;
                part.sets = part.sets.filter(|_| !subshell);
                part.exits_with = None;
                self.at = close + 1;
                Ok(part)
            }
            _ => Err(Unread),
        }
    }
}

/// `left && right`
fn both(left: Part, right: Part) -> Part {
    if left.ends == Ends::Fails || left.last {
        return left; // `right` never runs
    }
    let soft = |issue: Option<ExitProof>, other: bool| {
        if other {
            issue.map(beside_a_check)
        } else {
            issue
        }
    };
    let left_issue = soft(left.issue, right.check);
    // A pipe at the end still hides the last check.
    let right_issue = match right.issue {
        Some(ExitProof::Masked(ExitMask::AlwaysTrue)) => soft(right.issue, left.check),
        other => other,
    };
    let ends = match (left.ends, right.ends) {
        (Ends::Zero, ends) => ends,
        _ => Ends::Own,
    };
    let mut part = Part::new(ends, left.check || right.check);
    part.issue = worst(left_issue, right_issue);
    part.kept_issue = worst(worst(left_issue, left.kept_issue), right.kept_issue);
    part.loose = left.loose || right.loose;
    part.aftercare = left.harmless() && right.harmless();
    part.may_leave = left.may_leave || right.may_leave;
    part.sets = right.sets.or(left.sets);
    part.unwatched = left.check || left.unwatched || right.unwatched;
    part
}

/// `left || right`
fn either(left: Part, right: Part) -> Part {
    if left.ends == Ends::Zero || left.last || !left.loose && left.leaves {
        return left; // `right` never runs
    }
    let mut part = Part::new(left.ends, left.check || right.check);
    part.loose = left.loose;
    part.aftercare = left.harmless() && right.harmless();
    part.may_leave = left.may_leave || right.may_leave;
    part.sets = right.sets.clone().or(left.sets);
    part.issue = left.issue;
    part.kept_issue = left.issue;
    match right.ends {
        // How the handler prints or tidies up does not matter: it ends with a failure.
        Ends::Fails | Ends::Previous => {
            part.check = left.check;
            part.leaves = right.leaves;
            part.loose &= !right.leaves;
            part.unwatched = left.unwatched;
            part.kept_issue = left.kept_issue;
            return part;
        }
        Ends::Zero => {
            part.ends = Ends::Zero;
            part.unwatched = true;
            if right.sets.is_some() {
                // `check || failed=1` may still be looked at later.
                if left.loose {
                    part.issue = worst(part.issue, Some(ExitProof::Unproven(ExitDoubt::Dropped)));
                }
                part.saved = right.saved.map(|saved| Saved {
                    here: true,
                    ..saved
                });
                if part.saved.as_ref().is_some_and(|saved| saved.pipe) {
                    part.kept_issue = left.kept_issue;
                }
            } else if left.loose {
                part.issue = worst(part.issue, Some(ExitProof::Masked(ExitMask::AlwaysTrue)));
            }
        }
        Ends::Own => {
            part.ends = Ends::Own;
            part.unwatched = true;
            part.loose |= right.loose;
            // Either one may be the one that ran.
            if left.loose || right.check {
                part.raise(ExitProof::Unproven(ExitDoubt::Fallback));
            }
            part.issue = worst(part.issue, right.issue);
        }
    }
    if part.saved.is_none() {
        part.kept_issue = part.issue;
    }
    part
}

/// The item whose status the last one ends with (`rc=$?; ...; exit $rc`), and whether its
/// [Part::kept_issue] applies.
fn kept(items: &[Item]) -> Option<(usize, bool)> {
    let last = items.len().checked_sub(1)?;
    let name = items[last].part.exits_with.as_deref()?;
    if name == "?" || name == "PIPESTATUS[0]" {
        let before = last.checked_sub(1)?;
        // After an assignment both are the assignment's own.
        let assigned = items[before].part.sets.is_some();
        return (!assigned).then_some((before, name != "?"));
    }
    let at = items[..last]
        .iter()
        .rposition(|item| item.part.sets.as_deref() == Some(name))?;
    let saved = items[at].part.saved.as_ref()?;
    if saved.here {
        Some((at, true))
    } else {
        Some((at.checked_sub(1)?, saved.pipe))
    }
}

fn conclude(items: &[Item]) -> Result<Part, Unread> {
    // Nothing after a plain `exit` runs.
    let items = match items
        .iter()
        .position(|item| item.part.last && !item.background)
    {
        Some(exit) => &items[..=exit],
        None => items,
    };
    let last = items.len().checked_sub(1).ok_or(Unread)?;
    if last == 0 && !items[0].background {
        return Ok(items[0].part.clone());
    }
    let kept = kept(items);
    let decisive = kept.map_or(last, |(at, _)| at);
    let ends = match items[last].part.ends {
        Ends::Previous => last
            .checked_sub(1)
            .map_or(Ends::Own, |before| items[before].part.ends),
        ends => ends,
    };
    // A failure that leaves early never reaches the last part.
    let leaves_early = |item: &Item| {
        item.part.check && (item.part.leaves || (item.errexit && !item.part.unwatched))
    };
    let ends = if ends == Ends::Zero && items[..last].iter().any(leaves_early) {
        Ends::Own
    } else {
        ends
    };
    let mut whole = Part::new(ends, false);
    let mut check_after = false;
    let mut issues = Vec::with_capacity(items.len());
    for (at, item) in items.iter().enumerate().rev() {
        let part = &item.part;
        let mut issue = match kept {
            Some((decisive, true)) if decisive == at => part.kept_issue,
            _ => part.issue,
        };
        if kept.is_some() && at > decisive && at < last && part.may_leave && part.harmless() {
            issues.push(Some(ExitProof::Unproven(ExitDoubt::Dropped)));
            continue;
        }
        if kept.is_some() && at > decisive && part.harmless() {
            continue;
        }
        if at != decisive {
            if check_after {
                issue = issue.map(beside_a_check);
            }
            let stops = !part.loose || (item.errexit && !part.unwatched);
            if part.check && !(stops && at < decisive) {
                issue = worst(issue, Some(ExitProof::Unproven(ExitDoubt::Dropped)));
            }
        }
        if part.check && item.background {
            issue = worst(issue, Some(ExitProof::Unproven(ExitDoubt::Background)));
        }
        check_after |= part.check;
        issues.push(issue);
    }
    whole.check = check_after;
    whole.loose = items.iter().any(|item| item.part.loose);
    whole.aftercare = items.iter().all(|item| item.part.harmless());
    whole.sets = items.iter().rev().find_map(|item| item.part.sets.clone());
    for issue in issues.into_iter().rev() {
        whole.issue = worst(whole.issue, issue);
    }
    whole.kept_issue = whole.issue;
    whole.unwatched = items[last].part.unwatched;
    whole.last = items[last].part.last;
    whole.may_leave = items.iter().any(|item| item.part.may_leave);
    whole.leaves = whole.last && items[last].part.leaves;
    Ok(whole)
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && !name.as_bytes()[0].is_ascii_digit()
    })
}

/// The command without its `NAME=value` prefix.
fn program(words: &[String]) -> &[String] {
    let skip = words.iter().take_while(|w| is_assignment(w)).count();
    &words[skip..]
}

/// `$name` or `${name}`
fn variable(word: &str) -> Option<&str> {
    let name = word.strip_prefix('$')?;
    Some(
        name.strip_prefix('{')
            .and_then(|n| n.strip_suffix('}'))
            .unwrap_or(name),
    )
}

fn command(words: &[String], shell: &mut Shell, shells: u8) -> Result<Part, Unread> {
    let run = program(words);
    let Some(first) = run.first().map(String::as_str) else {
        return Ok(assignment(words));
    };
    if CONTROL_WORDS.contains(&first) {
        return Err(Unread);
    }
    Ok(match first {
        "!" => Part::doubtful(ExitDoubt::Negated),
        "true" | ":" | "echo" | "printf" => Part::new(Ends::Zero, false),
        "false" => Part::new(Ends::Fails, false),
        "exit" | "return" => exit(run),
        "set" => {
            set(run, shell);
            Part::new(Ends::Zero, false)
        }
        _ if SETUP.contains(&first) => Part::new(Ends::Own, false),
        // The program itself comes from a substitution or a variable.
        _ if first.starts_with('$') => Part::doubtful(ExitDoubt::Unread),
        _ => {
            let mut part = Part::new(Ends::Own, true);
            part.aftercare = AFTERCARE.contains(&first);
            let inner = if first == "eval" {
                Some(proof_at(
                    &run[1..].join(" "),
                    shells + 1,
                    shell.pipefail,
                    shell.stops_on_failure(),
                ))
            } else {
                nested_script(run).map(|script| {
                    proof_at(script.text, shells + 1, script.pipefail, script.errexit)
                })
            };
            if let Some(issue) = inner.filter(|inner| *inner != ExitProof::Direct) {
                part.raise(issue);
            }
            part
        }
    })
}

fn assignment(words: &[String]) -> Part {
    // The status is the substitution's, and what is in it is not read.
    let mut part = if words.iter().any(|word| word.contains(SUBSTITUTION)) {
        Part::doubtful(ExitDoubt::Unread)
    } else {
        Part::new(Ends::Zero, false)
    };
    for word in words {
        let Some((name, value)) = word.split_once('=') else {
            continue;
        };
        part.sets = Some(name.to_owned());
        part.saved = variable(value)
            .filter(|value| matches!(*value, "?" | "PIPESTATUS[0]"))
            .map(|value| Saved {
                pipe: value != "?",
                here: false,
            });
    }
    part
}

fn exit(run: &[String]) -> Part {
    let code = run.get(1).map(String::as_str);
    let mut part = match code {
        None | Some("$?") => Part::new(Ends::Previous, false),
        Some(code) => match code.parse::<u8>() {
            Ok(0) => Part::new(Ends::Zero, false),
            Ok(_) => Part::new(Ends::Fails, false),
            Err(_) => Part::new(Ends::Own, false),
        },
    };
    part.leaves = part.ends != Ends::Zero;
    part.last = true;
    part.may_leave = true;
    let name = code.map_or("?", |code| variable(code).unwrap_or_default());
    part.exits_with = Some(name.to_owned());
    part
}

fn set(run: &[String], shell: &mut Shell) {
    for (at, word) in run.iter().enumerate().skip(1) {
        let on = match word.as_bytes().first() {
            Some(b'-') => true,
            Some(b'+') => false,
            _ => continue,
        };
        if word == "--" {
            return;
        }
        if word.starts_with("--") {
            continue;
        }
        if word.contains('e') {
            shell.errexit = on;
        }
        if word.ends_with('o') {
            match run.get(at + 1).map(String::as_str) {
                Some("pipefail") => shell.pipefail = on,
                Some("errexit") => shell.errexit = on,
                _ => {}
            }
        }
    }
}

struct Script<'a> {
    text: &'a str,
    pipefail: bool,
    errexit: bool,
}

/// The script of `bash -c "..."`, also behind `env`, `timeout` and the like.
fn nested_script(words: &[String]) -> Option<Script<'_>> {
    let shell = words.iter().position(|w| {
        let name = w.rsplit('/').next().unwrap_or(w);
        SHELLS.contains(&name)
    })?;
    let args = &words[shell + 1..];
    let is_flag = |w: &String| w.starts_with('-') && !w.starts_with("--");
    let flag = args.iter().position(|w| is_flag(w) && w.contains('c'))?;
    let mut state = Shell {
        errexit: false,
        guarded: false,
        pipefail: args.get(flag + 1).is_some_and(|w| w == "pipefail"),
    };
    // The same letters as `set`.
    set(&words[shell..shell + 2 + flag], &mut state);
    let text = args[flag + 1..].iter().find(|w| *w != "pipefail")?;
    Some(Script {
        text,
        pipefail: state.pipefail,
        errexit: state.errexit,
    })
}
