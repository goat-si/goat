//! The upgrade of a host that already runs (Stage 5b of [super::prepare_host_with_config]).
//!
//! An upgrade installs the new version's files without touching the service (the installer's
//! --no-service; on macOS its --no-start registration refuses to change a loaded job), then one
//! activation step switches the service to the new version: `goat2-host service activate` of the new
//! launcher (service/activate.rs: an installed service is updated with its saved PATH and port and
//! rolled back if the new version does not start; only an unregistered one is installed).
//! `service restart` would only restart the binary the service already runs. An older launcher
//! without `activate` may only install where no service is registered.
//!
//! Restarting the host also ends the Pen 2 node it supervises, and an SSH session routed through that
//! node (goat2-pen-<host>) closes before the command can answer. So on POSIX the activation runs
//! detached from the session (nohup, and setsid where it exists) and writes its exit code and output to
//! a run folder; a dropped session is followed by the health wait, which must find the new version
//! running, and then by a read of that folder so a real failure is still reported with its exit code.

use super::shell_quote_remote_path;

/// The folder (under the remote HOME) that holds one activation's output and exit code.
const RUN_ROOT: &str = "$HOME/.local/share/goat2-host/activation";

/// Runs inside the detached `sh -c` with `$1` the launcher, `$2` the data folder, `$3` the run folder.
/// Linux without a reachable systemd user manager (containers, Cursor Cloud VMs) runs the host through
/// the installer's keepalive (install-goat2-server.sh start_keepalive): stopping the old host lets the
/// keepalive start the launcher, which now names the new version.
const ACTIVATE_SCRIPT: &str = r#"host=$1 data=$2 run=$3
code=0
manager=yes
if [ "$(uname -s)" = Linux ]; then
 status=$("$host" service status --data-dir "$data" 2>/dev/null) || :
 case $status in *'"user-manager-unavailable"'*) manager=no;; esac
fi
if [ "$manager" = yes ]; then
 out=$("$host" service activate --data-dir "$data" 2>&1) || code=$?
 printf '%s
' "$out"
 if [ "$code" -ne 0 ] && printf '%s' "$out" | grep -q 'unknown service command activate'; then
  code=0
  status=$("$host" service status --data-dir "$data" 2>/dev/null) || :
  case $status in
   *'"installed":false'*) "$host" service install --data-dir "$data" || code=$?;;
   *) printf 'goat2-host upgrade: this goat2-host version cannot switch an installed service while keeping its PATH and rollback; run goat2-host service install --data-dir %s on this machine to switch it
' "$data" >&2; code=1;;
  esac
 fi
else
 prefix=$HOME/.local/share/goat2-host
 quoted=$(printf '%s' "$data" | sed "s/'/'\\\\''/g")
 if command -v flock >/dev/null 2>&1 && [ -f "$prefix/keepalive.sh" ] && ! flock -n "$prefix/keepalive.lock" true 2>/dev/null; then
  if grep -Fqx "data='$quoted'" "$prefix/keepalive.sh"; then
   if "$host" status --data-dir "$data" >/dev/null 2>&1; then
    printf 'No systemd user manager; stopping the running host so the keepalive starts the new version.\n'
    "$host" stop --data-dir "$data" || code=$?
   else
    printf 'No systemd user manager; the keepalive starts the new version.\n'
   fi
  else
   printf 'goat2-host upgrade: no systemd user manager, and the keepalive in %s keeps another data folder; stop it (kill $(cat %s/keepalive.pid)) and run install-goat2-server.sh again\n' "$prefix" "$prefix" >&2
   code=1
  fi
 else
  printf 'goat2-host upgrade: no systemd user manager and no keepalive runs for %s; run install-goat2-server.sh on this machine (it starts a keepalive), or log in once or run sudo loginctl enable-linger %s, then update again\n' "$prefix" "$(id -un 2>/dev/null || printf user)" >&2
  code=1
 fi
fi
printf '%s\n' "$code" > "$run/code.tmp" && mv "$run/code.tmp" "$run/code""#;

/// Whether a run id is safe to put in a remote path unquoted (it is generated, hex only).
pub(super) fn valid_run_id(run_id: &str) -> bool {
    !run_id.is_empty() && run_id.len() <= 64 && run_id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The POSIX activation of an upgrade: starts [ACTIVATE_SCRIPT] detached, waits for its exit code,
/// prints its output on stderr and exits with its code. When the session survives this is an ordinary
/// command; when it closes, the detached script carries on. Either way the run folder (the receipt)
/// stays until [build_activation_result_command] reads it, so a closed session never loses the proof.
pub(super) fn build_activation_command(data_dir: &str, run_id: &str) -> Result<String, String> {
    if !valid_run_id(run_id) {
        return Err("invalid activation run id".into());
    }
    let data_dir_expr = shell_quote_remote_path(data_dir);
    let script = super::shell_quote(ACTIVATE_SCRIPT);
    Ok(format!(
        "HOST_BIN=\"$HOME/.local/bin/goat2-host\"\n\
if [ ! -x \"$HOST_BIN\" ]; then HOST_BIN=$(command -v goat2-host 2>/dev/null || true); fi\n\
[ -n \"$HOST_BIN\" ] || {{ printf 'goat2-host binary not found\\n' >&2; exit 127; }}\n\
DATA={data_dir_expr}\n\
RUN=\"{RUN_ROOT}/{run_id}\"\n\
mkdir -p \"{RUN_ROOT}\" && mkdir \"$RUN\" || {{ printf 'cannot create the activation folder %s\\n' \"$RUN\" >&2; exit 1; }}\n\
ACTIVATE={script}\n\
if command -v setsid >/dev/null 2>&1; then\n\
  setsid nohup sh -c \"$ACTIVATE\" goat2-activate \"$HOST_BIN\" \"$DATA\" \"$RUN\" </dev/null >\"$RUN/out\" 2>&1 &\n\
else\n\
  nohup sh -c \"$ACTIVATE\" goat2-activate \"$HOST_BIN\" \"$DATA\" \"$RUN\" </dev/null >\"$RUN/out\" 2>&1 &\n\
fi\n\
n=0\n\
while [ ! -f \"$RUN/code\" ]; do\n\
  n=$((n + 1))\n\
  [ \"$n\" -le 600 ] || {{ printf 'the activation still runs after 600 s; see %s/out\\n' \"$RUN\" >&2; exit 124; }}\n\
  sleep 1\n\
done\n\
cat \"$RUN/out\" >&2\n\
exit \"$(cat \"$RUN/code\")\""
    ))
}

/// Reads (and removes) the receipt of an activation: waits up to
/// `wait_secs` for its exit code, then prints `ACTIVATION_CODE=<code>`, `running` or `gone`, with its
/// output on stderr.
pub(super) fn build_activation_result_command(
    run_id: &str,
    wait_secs: u64,
) -> Result<String, String> {
    if !valid_run_id(run_id) {
        return Err("invalid activation run id".into());
    }
    Ok(format!(
        "RUN=\"{RUN_ROOT}/{run_id}\"\n\
n=0\n\
while [ -d \"$RUN\" ] && [ ! -f \"$RUN/code\" ] && [ \"$n\" -lt {wait_secs} ]; do n=$((n + 1)); sleep 1; done\n\
if [ -f \"$RUN/code\" ]; then\n\
  printf 'ACTIVATION_CODE=%s\\n' \"$(cat \"$RUN/code\")\"\n\
  cat \"$RUN/out\" >&2\n\
  rm -rf \"$RUN\"\n\
elif [ -d \"$RUN\" ]; then\n\
  printf 'ACTIVATION_CODE=running\\n'\n\
  cat \"$RUN/out\" >&2\n\
else\n\
  printf 'ACTIVATION_CODE=gone\\n'\n\
fi"
    ))
}

/// What a detached activation's run folder said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ActivationResult {
    /// It finished with this exit code.
    Exited(i32),
    /// It has not finished yet.
    Running,
    /// No run folder: the activation never started, or it finished and its own command removed it.
    Gone,
}

pub(super) fn parse_activation_result(stdout: &str) -> Option<ActivationResult> {
    let value = stdout
        .lines()
        .find_map(|line| line.trim().strip_prefix("ACTIVATION_CODE="))?
        .trim();
    match value {
        "running" => Some(ActivationResult::Running),
        "gone" => Some(ActivationResult::Gone),
        code => code.parse().ok().map(ActivationResult::Exited),
    }
}

/// Whether a transport failure while the activation ran may be the host's own restart closing the
/// session (the Pen 2 route ends with it) rather than a failure of the activation itself.
pub(super) fn may_be_restart_drop(err: &super::SshTransportError) -> bool {
    matches!(
        err,
        super::SshTransportError::Unreachable(_) | super::SshTransportError::TimedOut(_)
    )
}
