//! goat2 provider arguments for the accounts of a provider: list, add, login, logout, use, pause, rename, order,
//! remove and policy, and the help of every provider command.

use goat2_contracts::RunningSessionSwitchPolicy;
use goat2_contracts::account_settings::MAX_ACCOUNT_NAME_CHARS;

use super::*;

/// Where goat2 provider login opens the sign-in page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInHandoff {
    Browser,
    Aside,
}

/// The policy values goat2 provider policy changes. An absent one stays as it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PolicyChange {
    pub auto_switch: Option<bool>,
    pub exclude_api_keys: Option<bool>,
    pub codex_credits: Option<bool>,
    pub passive_only: Option<bool>,
    pub session_switch: Option<RunningSessionSwitchPolicy>,
}

/// goat2 provider commands about accounts. host is what --host or --machine named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderCommand {
    Help {
        topic: Option<String>,
    },
    List {
        host: Option<String>,
        all_hosts: bool,
    },
    Add {
        driver: String,
        /// None: the account is called what its sign-in says it is.
        alias: Option<String>,
        login: bool,
        host: Option<String>,
    },
    Login {
        account: Option<String>,
        resume: Option<String>,
        handoff: Option<SignInHandoff>,
        host: Option<String>,
    },
    Logout {
        account: String,
        host: Option<String>,
    },
    Use {
        driver: String,
        account: String,
        move_threads: bool,
        host: Option<String>,
    },
    Pause {
        account: String,
        paused: bool,
        host: Option<String>,
    },
    Rename {
        account: String,
        name: String,
        host: Option<String>,
    },
    Order {
        driver: String,
        accounts: Vec<String>,
        host: Option<String>,
    },
    Remove {
        account: String,
        yes: bool,
        host: Option<String>,
    },
    Policy {
        change: PolicyChange,
        host: Option<String>,
    },
}

const HOST_HELP: &str = "  --host <local|node id|name>   The machine to act on (default: this one). --machine is the same option.";
const ACCOUNT_HELP: &str =
    "  <account> is an account id, or driver:alias in any letter case (codex:work).";

/// One command: its name, how it is called, and what it does.
struct Topic {
    name: &'static str,
    usage: &'static str,
    text: &'static str,
    host: bool,
}

const TOPICS: [Topic; 15] = [
    Topic {
        name: "list",
        usage: "provider list [--all-hosts] [--host <host>]",
        text: "Shows each account: its slot number and name, the default of its provider, whether it is open, closed or
cooling down with the reason and the end time, five-hour and weekly usage, and Codex credits. The name is the alias
you gave it, else what its sign-in says it is.

  --all-hosts                   One list per machine. A machine that does not answer shows its reason.",
        host: true,
    },
    Topic {
        name: "add",
        usage: "provider add <driver> [--alias <name>] [--login] [--host <host>]",
        text: "Adds another account of a provider (codex, claudeAgent, antigravity, grok or cursor).

  --alias <name>                What to call the account. Without it, GOAT names it after its sign-in.
  --login                       Sign it in right away.",
        host: true,
    },
    Topic {
        name: "login",
        usage: "provider login [<account>] [--resume <flow_id>] [--handoff browser|aside] [--host <host>]",
        text: "Signs an account in and waits until GOAT has checked which account it is. An account another entry
already uses is refused, and the command says which entry that is. Ctrl-C cancels a sign-in started here.
A key or code is typed at the terminal, where it is not shown. No option takes one.

  --resume <flow_id>            Resume and complete a pending sign-in flow by its flow id.
  --handoff browser             Open the sign-in page in this machine's browser.
  --handoff aside               Open it in Aside.",
        host: true,
    },
    Topic {
        name: "logout",
        usage: "provider logout <account> [--host <host>]",
        text: "Signs out this account only. Prints the new default of its provider when the default moved.",
        host: true,
    },
    Topic {
        name: "use",
        usage: "provider use <driver> <id|alias> [--move-threads] [--host <host>]",
        text: "Makes the account the default of its provider: new work that names no account uses it. Threads that run or
stopped at a limit move too, unless goat2 provider policy --session-switch says ask or keep.

  --move-threads                Move those threads to the account now, whatever the policy says.",
        host: true,
    },
    Topic {
        name: "pause",
        usage: "provider pause <account> --on|--off [--host <host>]",
        text: "A paused account is never chosen for work that names no account. --off resumes it.",
        host: true,
    },
    Topic {
        name: "rename",
        usage: "provider rename <account> <new-name> [--host <host>]",
        text: "Changes the alias of an account. Its id stays.",
        host: true,
    },
    Topic {
        name: "order",
        usage: "provider order <driver> <id1,id2,...> [--host <host>]",
        text: "The order the provider's accounts are tried in when its default cannot take work. An empty list (\"\")
clears it. An alias works in place of an id.",
        host: true,
    },
    Topic {
        name: "remove",
        usage: "provider remove <account> [--yes] [--host <host>]",
        text: "Removes an account with its saved sign-in and settings. Asks first. A provider's first account cannot be
removed.

  --yes                         Do not ask.",
        host: true,
    },
    Topic {
        name: "policy",
        usage: "provider policy [--auto-switch on|off] [--exclude-api-keys on|off] [--codex-credits on|off] [--passive-only on|off] [--session-switch ask|restart|keep] [--host <host>]",
        text: "Prints how GOAT chooses accounts. Each option changes one value and leaves the others.

  --auto-switch on|off          Let new work pass over accounts whose limits are used up. On by default.
  --exclude-api-keys on|off     Never choose an API key account in place of a closed one, since it bills per use.
  --codex-credits on|off        Let Codex go on with paid credits after the plan limits are used up.
  --passive-only on|off         on: GOAT learns Claude usage only from what Claude itself reports while it works.
                                off: GOAT may also read it with the account's own sign-in when you ask for it.
                                GOAT makes no such read yet, so today both values act the same.
  --session-switch <choice>     Threads that run or stopped at a limit, when the default account of their provider
                                changes or their account reaches its limit. restart (the default): they move and
                                go on there. ask: GOAT asks you each time. keep: they stay on their account.",
        host: true,
    },
    Topic {
        name: "enable",
        usage: "provider enable <instance_id>",
        text: "Turns an account on.",
        host: false,
    },
    Topic {
        name: "disable",
        usage: "provider disable <instance_id>",
        text: "Turns an account off.",
        host: false,
    },
    Topic {
        name: "update",
        usage: "provider update <instance_id> [--code-mode auto|off] [--enabled true|false]",
        text: "Changes Code Mode of an account, or turns it on or off.",
        host: false,
    },
    Topic {
        name: "default",
        usage: "provider default <instance_id> [model]",
        text: "Sets the account and model of GOAT's own text work. goat2 provider use sets the account of new sessions.",
        host: false,
    },
    Topic {
        name: "check",
        usage: "provider check [instance_id] [--refresh-models]",
        text: "Checks the accounts again and shows their state.",
        host: false,
    },
];

/// The help of one provider command, or of all of them.
pub fn provider_help(topic: Option<&str>) -> String {
    match TOPICS.iter().find(|t| Some(t.name) == topic) {
        Some(topic) => {
            let mut lines = vec![format!("Usage: goat2 {}", topic.usage), String::new()];
            lines.push(topic.text.to_owned());
            if topic.host {
                lines.push(HOST_HELP.to_owned());
            }
            if topic.usage.contains("<account>") {
                lines.push(String::new());
                lines.push(ACCOUNT_HELP.to_owned());
            }
            lines.join("\n")
        }
        None => {
            let mut lines = vec!["Usage: goat2 provider <command>".to_owned(), String::new()];
            lines.extend(TOPICS.iter().map(|t| format!("  {}", t.usage)));
            lines.push(String::new());
            lines.push("goat2 provider <command> --help explains one of them.".to_owned());
            lines.join("\n")
        }
    }
}

fn usage(name: &str) -> String {
    let topic = TOPICS.iter().find(|t| t.name == name);
    format!("usage: goat2 {}", topic.map_or("provider", |t| t.usage))
}

fn invalid(message: impl Into<String>, json: bool) -> ParseError {
    ParseError::new("invalid_arguments", message, json)
}

/// The words and options of one command. Messages name an option and never a value, which may be a mistyped secret.
struct Words<'a> {
    name: &'static str,
    json: bool,
    words: Vec<&'a str>,
    values: Vec<(&'static str, &'a str)>,
    switches: Vec<&'static str>,
}

impl<'a> Words<'a> {
    fn read(
        name: &'static str,
        args: &'a [String],
        json: bool,
        with_value: &[&'static str],
        switches: &[&'static str],
    ) -> Result<Self, ParseError> {
        let mut read = Self {
            name,
            json,
            words: Vec::new(),
            values: Vec::new(),
            switches: Vec::new(),
        };
        let mut rest = args.iter();
        while let Some(arg) = rest.next() {
            if !arg.starts_with('-') {
                read.words.push(arg);
                continue;
            }
            let (flag, inline) = match arg.split_once('=') {
                Some((flag, value)) => (flag, Some(value)),
                None => (arg.as_str(), None),
            };
            if let Some(known) = switches.iter().find(|s| **s == flag)
                && inline.is_none()
            {
                read.switches.push(known);
                continue;
            }
            let known = ["--host", "--machine"]
                .iter()
                .chain(with_value)
                .find(|o| **o == flag)
                .ok_or_else(|| {
                    invalid(format!("unknown option for provider {name}: {flag}"), json)
                })?;
            let value = inline
                .or_else(|| {
                    rest.next()
                        .map(String::as_str)
                        .filter(|v| !v.starts_with("--"))
                })
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .ok_or_else(|| invalid(format!("{flag} needs a value"), json))?;
            if read.value(known).is_some() {
                return Err(invalid(format!("{flag} was given twice"), json));
            }
            read.values.push((known, value));
        }
        if read.value("--host").is_some() && read.value("--machine").is_some() {
            return Err(invalid(
                "--host and --machine are the same option: give one of them",
                json,
            ));
        }
        Ok(read)
    }

    fn value(&self, option: &str) -> Option<&'a str> {
        let given = self.values.iter().find(|(name, _)| *name == option);
        given.map(|(_, value)| *value)
    }

    fn has(&self, switch: &str) -> bool {
        self.switches.contains(&switch)
    }

    fn host(&self) -> Option<String> {
        self.value("--host")
            .or_else(|| self.value("--machine"))
            .map(str::to_owned)
    }

    fn wrong(&self) -> ParseError {
        invalid(usage(self.name), self.json)
    }

    /// Exactly N words, none of them empty.
    fn exactly<const N: usize>(&self) -> Result<[String; N], ParseError> {
        let words: [&str; N] = self.words[..].try_into().map_err(|_| self.wrong())?;
        if words.iter().any(|w| w.trim().is_empty()) {
            return Err(self.wrong());
        }
        Ok(words.map(|w| w.trim().to_owned()))
    }

    fn on_off(&self, option: &str) -> Result<Option<bool>, ParseError> {
        match self.value(option) {
            None => Ok(None),
            Some(value) if value.eq_ignore_ascii_case("on") => Ok(Some(true)),
            Some(value) if value.eq_ignore_ascii_case("off") => Ok(Some(false)),
            Some(_) => Err(invalid(format!("{option} takes on or off"), self.json)),
        }
    }
}

fn account_name(raw: &str, json: bool) -> Result<String, ParseError> {
    let name = raw.trim();
    if name.is_empty()
        || name.chars().count() > MAX_ACCOUNT_NAME_CHARS
        || name.chars().any(char::is_control)
    {
        return Err(invalid(
            format!("an account name is one line of 1 to {MAX_ACCOUNT_NAME_CHARS} characters"),
            json,
        ));
    }
    Ok(name.to_owned())
}

/// Parses the account commands. None for a subcommand that is not one of them.
pub(super) fn parse_provider_accounts(
    sub: &str,
    args: &[String],
    json: bool,
) -> Result<Option<CliCommand>, ParseError> {
    let command = match sub {
        "list" => {
            let read = Words::read("list", args, json, &[], &["--all-hosts"])?;
            let [] = read.exactly()?;
            let (host, all_hosts) = (read.host(), read.has("--all-hosts"));
            if all_hosts && host.is_some() {
                return Err(invalid(
                    "--all-hosts lists every machine: leave --host out",
                    json,
                ));
            }
            ProviderCommand::List { host, all_hosts }
        }
        "add" => {
            let read = Words::read("add", args, json, &["--alias"], &["--login"])?;
            let [driver] = read.exactly()?;
            let alias = read.value("--alias").map(|name| account_name(name, json));
            ProviderCommand::Add {
                driver,
                alias: alias.transpose()?,
                login: read.has("--login"),
                host: read.host(),
            }
        }
        "login" => {
            let read = Words::read("login", args, json, &["--handoff", "--resume"], &[])?;
            let resume = match read.value("--resume") {
                None => None,
                Some(raw) => {
                    if raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
                        return Err(invalid(
                            "--resume flow id must not contain whitespace or control characters",
                            json,
                        ));
                    }
                    Some(raw.to_owned())
                }
            };
            let account = match (resume.is_some(), &read.words[..]) {
                (true, []) => None,
                (_, [one]) if !one.trim().is_empty() => Some(one.trim().to_owned()),
                _ => return Err(read.wrong()),
            };
            let handoff = match read.value("--handoff") {
                None => None,
                Some("browser") => Some(SignInHandoff::Browser),
                Some("aside") => Some(SignInHandoff::Aside),
                Some(_) => return Err(invalid("--handoff takes browser or aside", json)),
            };
            ProviderCommand::Login {
                account,
                resume,
                handoff,
                host: read.host(),
            }
        }
        "logout" => {
            let read = Words::read("logout", args, json, &[], &[])?;
            let [account] = read.exactly()?;
            ProviderCommand::Logout {
                account,
                host: read.host(),
            }
        }
        "use" => {
            let read = Words::read("use", args, json, &[], &["--move-threads"])?;
            let [driver, account] = read.exactly()?;
            ProviderCommand::Use {
                driver,
                account,
                move_threads: read.has("--move-threads"),
                host: read.host(),
            }
        }
        "pause" => {
            let read = Words::read("pause", args, json, &[], &["--on", "--off"])?;
            let [account] = read.exactly()?;
            let paused = read.has("--on");
            if paused == read.has("--off") {
                return Err(read.wrong());
            }
            ProviderCommand::Pause {
                account,
                paused,
                host: read.host(),
            }
        }
        "rename" => {
            let read = Words::read("rename", args, json, &[], &[])?;
            let [account, name] = read.exactly()?;
            ProviderCommand::Rename {
                account,
                name: account_name(&name, json)?,
                host: read.host(),
            }
        }
        "order" => {
            let read = Words::read("order", args, json, &[], &[])?;
            let [driver, ids] = read.words[..] else {
                return Err(read.wrong());
            };
            let accounts: Vec<String> = match ids.trim() {
                "" => Vec::new(),
                ids => ids.split(',').map(|id| id.trim().to_owned()).collect(),
            };
            if driver.trim().is_empty() || accounts.iter().any(String::is_empty) {
                return Err(read.wrong());
            }
            ProviderCommand::Order {
                driver: driver.trim().to_owned(),
                accounts,
                host: read.host(),
            }
        }
        "remove" => {
            let read = Words::read("remove", args, json, &[], &["--yes"])?;
            let [account] = read.exactly()?;
            ProviderCommand::Remove {
                account,
                yes: read.has("--yes"),
                host: read.host(),
            }
        }
        "policy" => {
            let options = [
                "--auto-switch",
                "--exclude-api-keys",
                "--codex-credits",
                "--passive-only",
                "--session-switch",
            ];
            let read = Words::read("policy", args, json, &options, &[])?;
            let [] = read.exactly()?;
            let session_switch = match read.value("--session-switch") {
                None => None,
                Some("ask") => Some(RunningSessionSwitchPolicy::Ask),
                Some("restart") => Some(RunningSessionSwitchPolicy::Restart),
                Some("keep") => Some(RunningSessionSwitchPolicy::Keep),
                Some(_) => {
                    return Err(invalid("--session-switch takes ask, restart or keep", json));
                }
            };
            ProviderCommand::Policy {
                change: PolicyChange {
                    auto_switch: read.on_off("--auto-switch")?,
                    exclude_api_keys: read.on_off("--exclude-api-keys")?,
                    codex_credits: read.on_off("--codex-credits")?,
                    passive_only: read.on_off("--passive-only")?,
                    session_switch,
                },
                host: read.host(),
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(CliCommand::Provider(command)))
}
