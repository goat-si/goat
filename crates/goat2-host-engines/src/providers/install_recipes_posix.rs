//! The POSIX sh scripts that install and remove a recipe's CLI (see [super]). Fixed text: nothing a person or a
//! peer sends is part of one.
//!
//! npm moves the copy it replaces to `.<name>-<8 characters>` beside it, a name it derives from the path. An npm
//! that was killed leaves that folder, and from then on every install into the prefix ends with ENOTEMPTY (npm 10
//! and 11: exit 217 on Linux, 190 on macOS). A stopped install is therefore asked to end first (SIGTERM, which npm
//! answers by putting the old copy back), and the script clears a leftover once npm failed over it.
//!
//! Which of the two copies works is told by starting the program. After a kill half way the new copy can have its
//! package.json, and its link too once a later npm failed and rolled back, and still miss the platform's binary.
//! The copy that goes is moved aside first and deleted once the other one starts.

use super::{Method, Recipe};

/// How old a leftover must be before the script takes it for one: an npm running in a terminal keeps the copy it
/// replaces there until it is done. The folder's change time is when npm moved it.
const LEFTOVER_MINUTES: u32 = 10;

/// Single-quote `value` for POSIX sh.
pub(super) fn sh_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// The npm arguments a global install of `package` needs besides the prefix, as the fleet updater passes them
/// (goat2-host-service runtime_install_update.rs): the platform's binary is an optional dependency, which a
/// person's npmrc may omit, and npm 12 runs a package's install script only when it is allowed by name.
pub(super) fn npm_flags(package: &str) -> [String; 2] {
    [
        "--include=optional".to_owned(),
        format!("--allow-scripts={package}"),
    ]
}

/// The script that installs `recipe`. Arguments: `$1` a private work folder, `$2` an npm prefix to repair into (or
/// empty), `$3` `stopped` when GOAT ended its last install of this CLI before npm did.
/// Exit codes: 0 done, 90 a missing prerequisite (its name on the last line).
pub fn script(recipe: &Recipe) -> String {
    let first = super::super::fence_install::first_lines(Some("\"${1:?}\""));
    let is_fenced = !first.is_empty();
    let mut out =
        first + "set -eu\nmissing() { printf 'GOAT2_MISSING\\t%s\\n' \"$1\"; exit 90; }\n";
    match &recipe.method {
        Method::Npm {
            package,
            extra_args,
        } => out.push_str(&npm_script(package, extra_args, recipe.binary, !is_fenced)),
        Method::VendorScript { url } => {
            out.push_str("command -v curl >/dev/null 2>&1 || missing curl\n");
            out.push_str("command -v bash >/dev/null 2>&1 || missing bash\n");
            // Downloaded whole to a private file first, run only when curl succeeded: a failed
            // or cut-off download never runs (a pipe would report bash's status, review R1 P1).
            // `$1` is a private folder the host made for this install and removes when it ends,
            // also after a cancel or a timeout (review R2 P2).
            out.push_str("tmp=\"${1:?}/installer.sh\"\n");
            out.push_str(&format!(
                "curl -fsSL --proto '=https' --tlsv1.2 -o \"$tmp\" {}\n",
                sh_quote(url)
            ));
            out.push_str("bash \"$tmp\"\n");
        }
    }
    if let Some(dir) = recipe.vendor_bin_dir {
        let bin = sh_quote(recipe.binary);
        out.push_str(&format!(
            "if [ -x \"$HOME/{dir}/\"{bin} ] && [ ! -e \"$HOME/.local/bin/\"{bin} ]; then mkdir -p \"$HOME/.local/bin\" && ln -s \"$HOME/{dir}/\"{bin} \"$HOME/.local/bin/\"{bin}; fi\n"
        ));
    }
    out
}

/// `may_repair` is false while the Vault fence is on. The repair starts whatever is there, which can be a program of an agent.
fn npm_script(package: &str, extra_args: &[&str], binary: &str, may_repair: bool) -> String {
    let repair = if may_repair {
        r#"clear_leftovers "$into" "$@" || "#
    } else {
        "echo 'While the Vault fence is on, GOAT does not repair what a stopped npm install left behind. If this fails again, turn the Vault fence off, install, and turn it on again.'\n  "
    };
    let flags: String = npm_flags(package)
        .iter()
        .map(String::as_str)
        .chain(extra_args.iter().copied())
        .map(|arg| format!(" {}", sh_quote(arg)))
        .collect();
    let spec = sh_quote(&format!("{package}@latest"));
    let (scope, name) = package.rsplit_once('/').unwrap_or(("", package));
    let folder = if scope.is_empty() {
        String::new()
    } else {
        format!("/{scope}")
    };
    let (folder, name, binary) = (sh_quote(&folder), sh_quote(name), sh_quote(binary));
    let package = sh_quote(package);
    let eight = "[A-Za-z0-9]".repeat(8);
    format!(
        r#"command -v npm >/dev/null 2>&1 || missing npm
stopped=${{3:-}}
# GOAT stops the install: the shell waits until npm has put the old copy back, and changes nothing more. The signal
# also ends a program being tried out, which then says nothing about its copy.
ending=
trap 'ending=1' TERM
go_on() {{
  [ -z "$ending" ] || exit 143
}}
# works <prefix>: the copy that is there starts.
works() {{
  [ -f "$1/lib/node_modules"{folder}/{name}/package.json ] && "$1/bin/"{binary} --version </dev/null >/dev/null 2>&1
}}
# clear_leftovers <prefix> [npm arguments]: true when it cleared one. One that may belong to an npm still running stays.
aside=
clear_leftovers() {{
  root=$1
  shift
  main="$root/lib/node_modules"{folder}/{name}
  cleared=1
  for old in "${{main%/*}}/."{name}-{eight}; do
    [ -d "$old" ] && [ ! -L "$old" ] || continue
    [ "$stopped" = stopped ] || [ -n "$(find "$old" -prune -cmin +{LEFTOVER_MINUTES} 2>/dev/null)" ] || continue
    if works "$root" || [ ! -f "$old/package.json" ]; then
      go_on
      rm -rf "$old" || continue
      cleared=0
      continue
    fi
    go_on
    # A name of the same kind, so an install that ends here leaves a leftover like any other.
    aside="${{main%/*}}/."{name}-$(printf '%08d' "$$")
    [ ! -e "$aside" ] || return 1
    [ ! -e "$main" ] || mv "$main" "$aside" || return 1
    mv "$old" "$main" || {{ mv "$aside" "$main"; return 1; }}
    npm rebuild -g "$@" --ignore-scripts {package} >/dev/null 2>&1 || true
    go_on
    if works "$root"; then
      go_on
      rm -rf "$aside"
    fi
    return 0
  done
  return $cleared
}}
# install_into <prefix> [npm arguments]
install_into() {{
  into=$1
  shift
  code=0
  npm install -g "$@"{flags} {spec} || code=$?
  [ "$code" -ne 0 ] || return 0
  go_on
  {repair}return "$code"
  go_on
  echo 'Cleared what a stopped npm install left behind. Trying again.'
  npm install -g "$@"{flags} {spec} || return $?
  [ -z "$aside" ] || rm -rf "$aside"
}}
# $2: the prefix of the install being repaired (see [npm_prefix_of]), else empty.
if [ -n "${{2:-}}" ]; then
  install_into "$2" --prefix "$2"
  exit 0
fi
prefix=$(npm prefix -g 2>/dev/null || true)
# npm's own global prefix when this user can write all of it (nvm, fnm, Homebrew): an install someone once ran as
# root leaves folders of root's in it. Else ~/.local.
usable=yes
[ -n "$prefix" ] && [ -w "$prefix" ] || usable=
for dir in lib lib/node_modules lib/node_modules{folder} lib/node_modules{folder}/{name} bin; do
  [ ! -e "$prefix/$dir" ] || [ -w "$prefix/$dir" ] || usable=
done
if [ -n "$usable" ]; then
  install_into "$prefix"
else
  mkdir -p "$HOME/.local/bin"
  install_into "$HOME/.local" --prefix "$HOME/.local"
fi
"#
    )
}

/// The script that removes `recipe`'s npm package from the global prefix `$1` (an install this host made, see
/// providers/lifecycle.rs). None for a CLI npm never installed.
pub fn remove_script(recipe: &Recipe) -> Option<String> {
    let package = match &recipe.method {
        Method::Npm { package, .. } => package,
        Method::VendorScript { .. } => super::support::earlier_npm_package(recipe.driver)?,
    };
    Some(format!(
        "{}set -eu\ncommand -v npm >/dev/null 2>&1 || {{ printf 'GOAT2_MISSING\\tnpm\\n'; exit 90; }}\nnpm uninstall -g --prefix \"${{1:?}}\" {}\n",
        super::super::fence_install::lines_with_own_folder(),
        sh_quote(package)
    ))
}
