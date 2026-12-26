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

/// Default wall-clock budget for a detached `goat2-activate` shell process.
pub(super) const ACTIVATION_TIMEOUT_SECS: u64 = 600;

/// Runs inside the detached `sh -c` with `$1` the launcher, `$2` the data folder, `$3` the run
/// folder, and `$4` the wall-clock timeout in seconds.
///
/// Enforces a hard wall-clock watchdog timeout and cleans up its child processes / isolated
/// process group via `EXIT`/`TERM`/`INT`/`USR1` traps so a stuck activation cannot leak for days.
/// Linux without a reachable systemd user manager (containers, Cursor Cloud VMs) runs the host
/// through the installer's keepalive (install-goat2-server.sh start_keepalive): stopping the old
/// host lets the keepalive start the launcher, which now names the new version.
const ACTIVATE_SCRIPT: &str = r#"host=$1 data=$2 run=$3 limit=${4:-600}
case "$limit" in ''|*[!0-9]*) limit=600 ;; esac
[ "$limit" -ge 1 ] || limit=1
work_pid=''
wd_pid=''
work_done=0
cleaned=0
timed_out=0
sig_code=0
code=0
own_pgid=0
pgid=$(ps -o pgid= -p "$$" 2>/dev/null | tr -d '[:space:]')
case "$pgid" in ''|*[!0-9]*) pgid='' ;; esac
if [ -n "$pgid" ] && [ "$pgid" = "$$" ] && [ "$pgid" -gt 1 ]; then
 own_pgid=$pgid
fi
printf '%s %s\n' "$$" "$own_pgid" > "$run/pid.tmp" && mv "$run/pid.tmp" "$run/pid"
sleep_real() {
 if [ -x /bin/sleep ]; then /bin/sleep "$1"; else sleep "$1"; fi
}
kill_descendants() {
 root_p=$1 sig=$2
 [ -n "$root_p" ] || return 0
 for p in $(ps -eo pid=,ppid= 2>/dev/null | awk -v r="$root_p" '{ kids[$2] = kids[$2] " " $1 } END { n=1; q[1]=r; for (i=1; i<=n; i++) { m=split(kids[q[i]], a, " "); for (j=1; j<=m; j++) if (a[j] != "" && !seen[a[j]]++) { q[++n]=a[j]; print a[j] } } }'); do
  kill "-$sig" "$p" 2>/dev/null || :
 done
}
kill_own_pgid_others() {
 sig=$1
 [ "$own_pgid" -gt 1 ] || return 0
 for p in $(ps -eo pid=,pgid= 2>/dev/null | awk -v g="$own_pgid" -v me="$$" '$2 == g && $1 != me { print $1 }'); do
  kill "-$sig" "$p" 2>/dev/null || :
 done
}
stop_watchdog() {
 [ -n "$wd_pid" ] || return 0
 kill_descendants "$wd_pid" TERM
 kill -TERM "$wd_pid" 2>/dev/null || :
 kill_descendants "$wd_pid" KILL
 kill -KILL "$wd_pid" 2>/dev/null || :
 wait "$wd_pid" 2>/dev/null || :
 wd_pid=''
}
terminate_work() {
 if [ -n "$work_pid" ]; then
  kill_descendants "$work_pid" TERM
  kill -TERM "$work_pid" 2>/dev/null || :
 fi
 kill_own_pgid_others TERM
 need_kill=0
 if [ -n "$work_pid" ] && kill -0 "$work_pid" 2>/dev/null; then
  need_kill=1
 elif [ "$own_pgid" -gt 1 ]; then
  others=$(ps -eo pid=,ppid=,pgid=,comm= 2>/dev/null | awk -v g="$own_pgid" -v me="$$" '$3 == g && $1 != me && $2 != me && $4 != "ps" && $4 != "awk" { print $1 }')
  [ -n "$others" ] && need_kill=1
 fi
 if [ "$need_kill" -eq 1 ]; then
  sleep_real 1
  if [ -n "$work_pid" ]; then
   kill_descendants "$work_pid" KILL
   kill -KILL "$work_pid" 2>/dev/null || :
  fi
  kill_own_pgid_others KILL
 fi
 if [ -n "$work_pid" ]; then
  wait "$work_pid" 2>/dev/null || :
  work_pid=''
 fi
}
write_code() {
 if [ ! -f "$run/code" ]; then
  printf '%s\n' "$1" > "$run/code.tmp" && mv "$run/code.tmp" "$run/code"
 fi
}
cleanup() {
 [ "$cleaned" -eq 1 ] && return
 cleaned=1
 # The watchdog repeats USR1 until it is stopped below; the default action would end this shell first.
 trap '' USR1
 trap - EXIT TERM INT
 stop_watchdog
 if [ "$work_done" -eq 0 ]; then
  terminate_work
 fi
 write_code "$code"
}
on_timeout() { timed_out=1; }
on_term() {
 sig_code=143
 [ -n "$work_pid" ] && kill -TERM "$work_pid" 2>/dev/null || :
}
on_int() {
 sig_code=130
 [ -n "$work_pid" ] && kill -TERM "$work_pid" 2>/dev/null || :
}
trap on_timeout USR1
trap on_term TERM
trap on_int INT
trap cleanup EXIT
(
 spid=''
 trap '[ -n "$spid" ] && kill -TERM "$spid" 2>/dev/null || :; [ -n "$spid" ] && kill -KILL "$spid" 2>/dev/null || :; exit 0' TERM INT
 if [ -x /bin/sleep ]; then /bin/sleep "$limit" & else sleep "$limit" & fi
 spid=$!
 wait "$spid" 2>/dev/null || exit 0
 : > "$run/timed_out"
 while kill -0 "$$" 2>/dev/null; do
  kill -USR1 "$$" 2>/dev/null || break
  if [ -x /bin/sleep ]; then /bin/sleep 1 & else sleep 1 & fi
  spid=$!
  wait "$spid" 2>/dev/null || exit 0
 done
) </dev/null >/dev/null 2>&1 &
wd_pid=$!
(
 wcode=0
 manager=yes
 if [ "$(uname -s)" = Linux ]; then
  status=$("$host" service status --data-dir "$data" 2>/dev/null) || :
  case $status in *'"user-manager-unavailable"'*) manager=no;; esac
 fi
 if [ "$manager" = yes ]; then
  out=$("$host" service activate --data-dir "$data" 2>&1) || wcode=$?
  printf '%s
' "$out"
  if [ "$wcode" -ne 0 ] && printf '%s' "$out" | grep -q 'unknown service command activate'; then
   wcode=0
   status=$("$host" service status --data-dir "$data" 2>/dev/null) || :
   case $status in
    *'"installed":false'*) "$host" service install --data-dir "$data" || wcode=$?;;
    *) printf 'goat2-host upgrade: this goat2-host version cannot switch an installed service while keeping its PATH and rollback; run goat2-host service install --data-dir %s on this machine to switch it
' "$data" >&2; wcode=1;;
   esac
  fi
 else
  prefix=$HOME/.local/share/goat2-host
  quoted=$(printf '%s' "$data" | sed "s/'/'\\\\''/g")
  if command -v flock >/dev/null 2>&1 && [ -f "$prefix/keepalive.sh" ] && ! flock -n "$prefix/keepalive.lock" true 2>/dev/null; then
   if grep -Fqx "data='$quoted'" "$prefix/keepalive.sh"; then
    if "$host" status --data-dir "$data" >/dev/null 2>&1; then
     printf 'No systemd user manager; stopping the running host so the keepalive starts the new version.\n'
     "$host" stop --data-dir "$data" || wcode=$?
    else
     printf 'No systemd user manager; the keepalive starts the new version.\n'
    fi
   else
    printf 'goat2-host upgrade: no systemd user manager, and the keepalive in %s keeps another data folder; stop it (kill $(cat %s/keepalive.pid)) and run install-goat2-server.sh again\n' "$prefix" "$prefix" >&2
    wcode=1
   fi
  else
   printf 'goat2-host upgrade: no systemd user manager and no keepalive runs for %s; run install-goat2-server.sh on this machine (it starts a keepalive), or log in once or run sudo loginctl enable-linger %s, then update again\n' "$prefix" "$(id -un 2>/dev/null || printf user)" >&2
   wcode=1
  fi
 fi
 exit "$wcode"
) &
work_pid=$!
if [ "$timed_out" -eq 0 ] && [ "$sig_code" -eq 0 ]; then
 wait "$work_pid" || code=$?
fi
if [ "$timed_out" -eq 1 ] || [ -f "$run/timed_out" ]; then
 printf 'goat2-host upgrade: activation timed out after %ss\n' "$limit" >&2
 code=124
 cleanup
 exit 124
fi
if [ "$sig_code" -ne 0 ]; then
 code=$sig_code
 cleanup
 exit "$code"
fi
work_done=1
trap '' USR1
work_pid=''
cleanup
exit "$code""#;

/// Whether a run id is safe to put in a remote path unquoted (it is generated, hex only).
pub(super) fn valid_run_id(run_id: &str) -> bool {
    !run_id.is_empty() && run_id.len() <= 64 && run_id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The POSIX activation of an upgrade: starts [ACTIVATE_SCRIPT] detached with
/// [ACTIVATION_TIMEOUT_SECS], waits for its exit code, prints its output on stderr and exits with
/// its code. When the session survives this is an ordinary command; when it closes, the detached
/// script carries on under its own bounded timeout and cleanup traps. Either way the run folder
/// (the receipt) stays until [build_activation_result_command] reads it, so a closed session never
/// loses the proof.
pub(super) fn build_activation_command(data_dir: &str, run_id: &str) -> Result<String, String> {
    build_activation_command_with_timeout(data_dir, run_id, ACTIVATION_TIMEOUT_SECS)
}

/// [build_activation_command] with an explicit wall-clock timeout (clamped to at least 1 s).
pub(super) fn build_activation_command_with_timeout(
    data_dir: &str,
    run_id: &str,
    timeout_secs: u64,
) -> Result<String, String> {
    if !valid_run_id(run_id) {
        return Err("invalid activation run id".into());
    }
    let limit = timeout_secs.max(1);
    let outer_limit = limit.saturating_add(15);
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
  setsid nohup sh -c \"$ACTIVATE\" goat2-activate \"$HOST_BIN\" \"$DATA\" \"$RUN\" \"{limit}\" </dev/null >\"$RUN/out\" 2>&1 &\n\
elif command -v perl >/dev/null 2>&1 && perl -MPOSIX -e 1 >/dev/null 2>&1; then\n\
  nohup perl -MPOSIX -e 'if (POSIX::setsid() == -1) {{ my $p = fork(); exit 0 if defined($p) && $p > 0; POSIX::setsid(); }} exec @ARGV' -- sh -c \"$ACTIVATE\" goat2-activate \"$HOST_BIN\" \"$DATA\" \"$RUN\" \"{limit}\" </dev/null >\"$RUN/out\" 2>&1 &\n\
else\n\
  nohup sh -c \"$ACTIVATE\" goat2-activate \"$HOST_BIN\" \"$DATA\" \"$RUN\" \"{limit}\" </dev/null >\"$RUN/out\" 2>&1 &\n\
fi\n\
detached_pid=$!\n\
n=0\n\
while [ ! -f \"$RUN/code\" ]; do\n\
  n=$((n + 1))\n\
  if [ \"$n\" -gt {outer_limit} ]; then\n\
    dpid=$detached_pid dpgid=0\n\
    if [ -f \"$RUN/pid\" ]; then read -r dpid dpgid < \"$RUN/pid\" 2>/dev/null || :; fi\n\
    case \"$dpid\" in ''|*[!0-9]*) dpid='' ;; esac\n\
    case \"$dpgid\" in ''|*[!0-9]*) dpgid=0 ;; esac\n\
    if [ -n \"$dpid\" ] && [ \"$dpgid\" -gt 1 ] && [ \"$dpgid\" = \"$dpid\" ]; then\n\
      kill -TERM \"-$dpgid\" 2>/dev/null || :\n\
      if [ -x /bin/sleep ]; then /bin/sleep 1; else sleep 1; fi\n\
      kill -KILL \"-$dpgid\" 2>/dev/null || :\n\
    elif [ -n \"$dpid\" ]; then\n\
      kill -TERM \"$dpid\" 2>/dev/null || :\n\
    fi\n\
    printf 'the activation still runs after {outer_limit} s; see %s/out\\n' \"$RUN\" >&2\n\
    exit 124\n\
  fi\n\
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
