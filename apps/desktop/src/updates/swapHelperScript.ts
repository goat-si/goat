import { existsSync } from "node:fs";
import { join, resolve, sep } from "node:path";
import { BACKGROUND_RELAUNCH_FLAG } from "./updatePresence.ts";

/** The longest a swap helper waits for the app to quit before it gives up and leaves the app unchanged. */
export const SWAP_HELPER_MAX_WAIT_S = 900;

/**
 * POSIX sh helper. Constant argv-only script: every path reaches it as a positional parameter ($1..$21),
 * so names such as "GOAT 2 (Nightly).app" or paths with shell metacharacters are never parsed as code.
 *   $1  pid
 *   $2  target
 *   $3  staged (normally already moved beside target, equal to $4)
 *   $4  newTmp (beside target)
 *   $5  backup (beside target)
 *   $6  staging dir to remove
 *   $7  log file
 *   $8  relaunch kind (open|exec)
 *   $9  relaunch path
 *   $10 wait seconds (0 or less: SWAP_HELPER_MAX_WAIT_S)
 *   $11 backup policy (delete|keep)
 *   $12 relaunch activation (foreground|background)
 *   $13 cancel marker
 *   $14 optional host pid to wait on
 *   $15 optional swap.lock path (compare-and-removed by generation $16)
 *   $16 optional swap generation UUID (also written into $STAGING/helper.ready)
 *   $17 optional expected recursive tree manifest SHA-256 of $NEWTMP (complete signed-tree TOCTOU check)
 *   $18 optional bundled static Rust swap-exchange binary copied into $STAGING (Linux L2 fallback)
 *   $19 optional userDataDir (for verified old-inode stray SingletonLock PID sweep)
 *   $20 optional Linux AppImage $APPDIR mount point to wait for FUSE unmount (L3)
 *   $21 optional expected dev:ino of $NEWTMP (pre-swap TOCTOU identity check)
 */
export const SWAP_HELPER_SCRIPT = [
  "set -u",
  'PID=$1; TARGET=$2; STAGED=$3; NEWTMP=$4; BACKUP=$5; STAGING=$6; LOG=$7; KIND=$8; RELAUNCH=$9; WAIT=${10}; KEEP=${11}; ACTIVATION=${12:-foreground}; CANCEL=${13:-}',
  'HOST_PID=${14:-}; SWAP_LOCK=${15:-}; SWAP_GEN=${16:-}; EXPECTED_MANIFEST=${17:-}; SWAP_BIN=${18:-}; USER_DATA=${19:-}; OLD_APPDIR=${20:-}; EXPECTED_DEVINO=${21:-}',
  "log() { printf '%s goat2-update-helper: %s\\n' \"$(date -u +%Y-%m-%dT%H:%M:%SZ)\" \"$1\" >>\"$LOG\" 2>/dev/null || true; }",
  // Compare-and-remove swap.lock strictly when our generation token still matches (P1 #2).
  "release_lock() {",
  '  [ -n "$SWAP_LOCK" ] && [ -n "$SWAP_GEN" ] && [ -f "$SWAP_LOCK" ] || return 0',
  '  if grep -F -q -- "$SWAP_GEN" "$SWAP_LOCK" 2>/dev/null; then rm -f -- "$SWAP_LOCK" 2>/dev/null || true; fi',
  "}",
  'cleanup() { rm -rf -- "$STAGING" 2>/dev/null || true; }',
  'OWNED=0; if [ "$STAGED" = "$NEWTMP" ]; then OWNED=1; fi',
  'discard() { release_lock; if [ "$OWNED" = 1 ]; then rm -rf -- "$NEWTMP" 2>/dev/null || true; fi; cleanup; }',
  'cancelled() { [ -n "$CANCEL" ] && [ -e "$CANCEL" ]; }',
  // Authenticated ready handshake when generation is set.
  'if [ -n "$SWAP_GEN" ] && [ -d "$STAGING" ]; then printf "%s:%s\\n" "$SWAP_GEN" "$$" >"$STAGING/helper.ready.tmp" 2>/dev/null && mv -f -- "$STAGING/helper.ready.tmp" "$STAGING/helper.ready" 2>/dev/null || true; fi',
  "relaunch() {",
  '  case "$KIND" in',
  "    open)",
  "      rc=1",
  "      for delay in 0 0.25 0.5 1; do",
  '        [ "$delay" = 0 ] || sleep "$delay"',
  '        if [ "$ACTIVATION" = background ]; then open -n -g "$RELAUNCH" --args ' + BACKGROUND_RELAUNCH_FLAG + ' >>"$LOG" 2>&1 && { rc=0; break; }',
  '        else open -n "$RELAUNCH" >>"$LOG" 2>&1 && { rc=0; break; }; fi',
  "      done",
  '      if [ "$rc" -ne 0 ]; then log "relaunch failed after retries"; fi ;;',
  '    exec) nohup "$RELAUNCH" >/dev/null 2>&1 </dev/null & ;;',
  '    *) log "unknown relaunch kind" ;;',
  "  esac",
  "}",
  // Pre-swap TOCTOU check: verify parent dir non-symlink & safe permissions, owner UID, dev:ino, and complete recursive tree manifest SHA-256.
  "verify_staged_integrity() {",
  '  [ -n "$EXPECTED_MANIFEST" ] || [ -n "$EXPECTED_DEVINO" ] || return 0',
  '  case "$(uname -s 2>/dev/null)" in',
  "    Darwin)",
  '      [ -x /usr/bin/perl ] || return 1',
  "      /usr/bin/perl -MDigest::SHA -MFile::Basename -e '",
  '        my ($root, $target, $exp_devino, $exp_manifest) = @ARGV;',
  '        my $parent = dirname($target);',
  '        my @ps = lstat($parent) or exit 2;',
  '        exit 3 if -l $parent || ! -d _;',
  '        my $pmode = $ps[2] & 07777;',
  '        exit 4 if (($pmode & 0002) && !($pmode & 01000));',
  '        my @rs = lstat($root) or exit 5;',
  '        exit 6 if -l $root;',
  '        exit 7 if $rs[4] != $>;',
  '        if ($exp_devino ne "") { exit 8 if "$rs[0]:$rs[1]" ne $exp_devino; }',
  '        exit 0 if $exp_manifest eq "";',
  '        my @entries;',
  '        my $walk; $walk = sub { my ($dir, $rel) = @_;',
  '          opendir(my $dh, $dir) or exit 9;',
  '          my @names = sort grep { $_ ne "." && $_ ne ".." } readdir($dh);',
  '          closedir($dh);',
  '          for my $n (@names) {',
  '            my $p = "$dir/$n"; my $r = $rel eq "" ? $n : "$rel/$n";',
  '            my @st = lstat($p) or exit 10;',
  '            if (-l _) { my $lnk = readlink($p); exit 11 if !defined($lnk) || substr($lnk,0,1) eq "/"; push @entries, "L\t$r\t$lnk\n"; }',
  '            elsif (-d _) { push @entries, "D\t$r\n"; $walk->($p, $r); }',
  '            elsif (-f _) { my $h = Digest::SHA->new(256); $h->addfile($p, "b"); push @entries, "F\t$r\t$st[7]\t" . $h->hexdigest . "\n"; }',
  '            else { exit 12; }',
  '          }',
  '        };',
  '        if (-f $root) { my $h = Digest::SHA->new(256); $h->addfile($root, "b"); push @entries, "F\t.\t$rs[7]\t" . $h->hexdigest . "\n"; }',
  '        else { $walk->($root, ""); }',
  '        my $all = Digest::SHA->new(256); $all->add($_) for @entries;',
  '        exit($all->hexdigest eq $exp_manifest ? 0 : 13);',
  "      ' -- \"$1\" \"$2\" \"$EXPECTED_DEVINO\" \"$EXPECTED_MANIFEST\" ;;",
  "    *)",
  '      if command -v python3 >/dev/null 2>&1; then',
  "        python3 -c '",
  "import hashlib, os, stat, sys",
  "root, target, exp_di, exp_m = sys.argv[1:5]",
  "parent = os.path.dirname(target)",
  "ps = os.lstat(parent)",
  "if stat.S_ISLNK(ps.st_mode) or not stat.S_ISDIR(ps.st_mode): sys.exit(3)",
  "if (ps.st_mode & 0o002) and not (ps.st_mode & 0o1000): sys.exit(4)",
  "rs = os.lstat(root)",
  "if stat.S_ISLNK(rs.st_mode) or rs.st_uid != os.geteuid(): sys.exit(7)",
  'if exp_di and f"{rs.st_dev}:{rs.st_ino}" != exp_di: sys.exit(8)',
  "if not exp_m: sys.exit(0)",
  "entries = []",
  "def sha(p):",
  "  h = hashlib.sha256()",
  "  with open(p, \"rb\") as f:",
  "    for c in iter(lambda: f.read(65536), b\"\"): h.update(c)",
  "  return h.hexdigest()",
  "def walk(d, rel):",
  "  for n in sorted(os.listdir(d)):",
  "    p = os.path.join(d, n); r = n if not rel else rel + \"/\" + n",
  "    st = os.lstat(p)",
  "    if stat.S_ISLNK(st.st_mode):",
  "      lnk = os.readlink(p)",
  "      if lnk.startswith(\"/\"): sys.exit(11)",
  "      entries.append(f\"L\\t{r}\\t{lnk}\\n\")",
  "    elif stat.S_ISDIR(st.st_mode):",
  "      entries.append(f\"D\\t{r}\\n\"); walk(p, r)",
  "    elif stat.S_ISREG(st.st_mode):",
  "      entries.append(f\"F\\t{r}\\t{st.st_size}\\t{sha(p)}\\n\")",
  "    else: sys.exit(12)",
  "if stat.S_ISREG(rs.st_mode): entries.append(f\"F\\t.\\t{rs.st_size}\\t{sha(root)}\\n\")",
  "else: walk(root, \"\")",
  "all_h = hashlib.sha256()",
  "for e in entries: all_h.update(e.encode(\"utf-8\"))",
  "sys.exit(0 if all_h.hexdigest() == exp_m else 13)",
  "' \"$1\" \"$2\" \"$EXPECTED_DEVINO\" \"$EXPECTED_MANIFEST\"",
  "      else return 0; fi ;;",
  "  esac",
  "}",
  // Dirfd-anchored atomic exchange: never trusts a swapped parent symlink.
  "exchange() {",
  '  [ -z "${GOAT2_UPDATE_HELPER_NO_EXCHANGE:-}" ] || return 1',
  '  case "$(uname -s 2>/dev/null)" in',
  "    Darwin)",
  "      [ -x /usr/bin/perl ] && /usr/bin/perl -MFcntl -MFile::Basename -e '",
  '        my ($a, $b) = @ARGV; my ($da, $ba) = (dirname($a), basename($a)); my ($db, $bb) = (dirname($b), basename($b));',
  '        exit 1 if $da ne $db;',
  '        my $flags = O_RDONLY() | 0x100000 | 0x0100;',
  '        sysopen(my $dh, $da, $flags) or exit 1;',
  '        my $rc = syscall(488, fileno($dh), $ba, fileno($dh), $bb, 2);',
  '        close($dh); exit($rc == 0 ? 0 : 1);',
  "      ' -- \"$1\" \"$2\" ;;",
  "    *)",
  '      if mv --help 2>/dev/null | grep -q -e --exchange; then mv -T --exchange -- "$1" "$2"',
  "      elif command -v python3 >/dev/null 2>&1; then python3 -c 'import ctypes, os, sys; da, ba = os.path.split(sys.argv[1]); db, bb = os.path.split(sys.argv[2]); sys.exit(1) if da != db else None; fd = os.open(da, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW); f = ctypes.CDLL(None, use_errno=True).renameat2; rc = f(fd, os.fsencode(ba), fd, os.fsencode(bb), 2); os.close(fd); sys.exit(0 if rc == 0 else 1)' \"$1\" \"$2\"",
  '      elif [ -n "$SWAP_BIN" ] && [ -x "$SWAP_BIN" ]; then "$SWAP_BIN" --internal-swap-exchange "$1" "$2"',
  "      else return 1; fi ;;",
  "  esac",
  "}",
  // Verified old-inode stray-PID sweep (P1 #2): only terminates a SingletonLock holder owned by our UID
  // whose executable is NOT the newly swapped target.
  "sweep_stray_singleton_holder() {",
  '  [ -n "$USER_DATA" ] && [ -L "$USER_DATA/SingletonLock" ] || return 0',
  '  link=$(readlink "$USER_DATA/SingletonLock" 2>/dev/null || true)',
  '  spid=${link##*-}',
  '  case "$spid" in ""|*[!0-9]*) return 0 ;; esac',
  '  [ "$spid" -gt 1 ] && [ "$spid" -ne "$$" ] || return 0',
  '  kill -0 "$spid" 2>/dev/null || return 0',
  '  myuid=$(id -u 2>/dev/null || echo -1)',
  '  puid=$(ps -o uid= -p "$spid" 2>/dev/null | tr -d " ")',
  '  [ "$puid" = "$myuid" ] || return 0',
  '  pcomm=$(ps -o comm= -p "$spid" 2>/dev/null || true)',
  '  case "$pcomm" in *goat*|*GOAT*|*Electron*|*electron*) ;; *) return 0 ;; esac',
  '  case "$pcomm" in "$TARGET"*) return 0 ;; esac',
  '  log "terminating stray old-bundle SingletonLock holder pid $spid"',
  '  kill -TERM "$spid" 2>/dev/null || true',
  "  w=0; while kill -0 \"$spid\" 2>/dev/null && [ \"$w\" -lt 20 ]; do sleep 0.1; w=$((w + 1)); done",
  '  if kill -0 "$spid" 2>/dev/null; then kill -KILL "$spid" 2>/dev/null || true; sleep 0.1; fi',
  "}",
  'if [ "$WAIT" -le 0 ] 2>/dev/null; then WAIT=${GOAT2_UPDATE_HELPER_MAX_WAIT_S:-' + SWAP_HELPER_MAX_WAIT_S + '}; fi',
  'log "waiting for pid $PID to exit"',
  "i=0; limit=$((WAIT * 10))",
  'while kill -0 "$PID" 2>/dev/null || { [ -n "$HOST_PID" ] && [ "$HOST_PID" -gt 1 ] 2>/dev/null && kill -0 "$HOST_PID" 2>/dev/null; }; do',
  '  if cancelled; then log "update cancelled: the app kept running; installed app left unchanged"; discard; exit 0; fi',
  "  i=$((i + 1))",
  '  if [ "$i" -gt "$limit" ]; then log "pid $PID did not exit within $WAIT s; installed app left unchanged"; discard; exit 1; fi',
  "  sleep 0.1",
  "done",
  'if cancelled; then log "update cancelled; installed app left unchanged"; discard; exit 0; fi',
  // Tight 0.1s settle (replacing blind sleep 1; swap.lock protects the swap window).
  "sleep 0.1",
  // L3: wait up to 5s for an old AppImage FUSE $APPDIR mount to unmount cleanly before replacing/relaunching.
  'if [ -n "$OLD_APPDIR" ] && [ -r /proc/mounts ]; then',
  "  f=0; while grep -F -q -- \"$OLD_APPDIR\" /proc/mounts 2>/dev/null && [ \"$f\" -lt 50 ]; do sleep 0.1; f=$((f + 1)); done",
  "fi",
  'if [ -L "$TARGET" ] || [ ! -e "$TARGET" ]; then log "installed app is missing or became a symlink; aborting"; discard; exit 1; fi',
  'if [ "$OWNED" = 0 ]; then',
  '  if [ -L "$STAGED" ] || [ ! -e "$STAGED" ]; then log "staged update is missing or a symlink; aborting"; release_lock; cleanup; relaunch; exit 1; fi',
  '  if [ -e "$NEWTMP" ] || [ -L "$NEWTMP" ]; then log "swap path already exists; aborting"; release_lock; cleanup; relaunch; exit 1; fi',
  '  if ! mv -- "$STAGED" "$NEWTMP"; then log "could not move the staged update beside the installed app"; rm -rf -- "$NEWTMP" 2>/dev/null; release_lock; cleanup; relaunch; exit 1; fi',
  "  OWNED=1",
  'elif [ -L "$NEWTMP" ] || [ ! -e "$NEWTMP" ]; then log "staged update is missing or a symlink; aborting"; release_lock; cleanup; relaunch; exit 1; fi',
  'if [ -e "$BACKUP" ] || [ -L "$BACKUP" ]; then log "swap path already exists; aborting"; discard; relaunch; exit 1; fi',
  'if ! verify_staged_integrity "$NEWTMP" "$TARGET" 2>>"$LOG"; then',
  '  log "pre-swap TOCTOU or signed-tree integrity check failed; installed app left unchanged"; discard; relaunch; exit 1',
  "fi",
  'if exchange "$NEWTMP" "$TARGET" 2>>"$LOG"; then',
  '  log "update swapped in atomically"',
  "  sweep_stray_singleton_holder",
  '  if [ "$KEEP" = keep ]; then',
  '    if mv -- "$NEWTMP" "$BACKUP"; then log "previous app kept at $BACKUP: it held files that are not part of the new release";',
  '    else log "previous app kept at $NEWTMP"; fi',
  '  else rm -rf -- "$NEWTMP" 2>/dev/null || log "could not remove the previous app"; fi',
  'elif [ -f "$TARGET" ] && [ ! -L "$TARGET" ] && [ -f "$NEWTMP" ] && mv -T -f -- "$NEWTMP" "$TARGET" 2>>"$LOG"; then',
  '  log "update renamed into place"',
  "  sweep_stray_singleton_holder",
  "else",
  '  log "no atomic exchange for this app folder; installed app left unchanged"; discard; relaunch; exit 1',
  "fi",
  // M11: refresh macOS LaunchServices & Dock cache so updated icon/version take effect immediately.
  'if [ "$(uname -s 2>/dev/null)" = Darwin ]; then',
  '  touch "$TARGET" 2>/dev/null || true',
  '  [ -f "$TARGET/Contents/Info.plist" ] && touch "$TARGET/Contents/Info.plist" 2>/dev/null || true',
  '  LSREG=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Versions/A/Support/lsregister',
  '  [ -x "$LSREG" ] && "$LSREG" -f -R "$TARGET" >/dev/null 2>&1 || true',
  "fi",
  "release_lock",
  "cleanup",
  'log "update installed; relaunching"',
  "relaunch",
  "exit 0",
  "",
].join("\n");

/** Host runtime variables the relaunched app must not inherit (AGENTS.md self-hosting isolation). */
const SCRUBBED_ENV_PREFIXES = ["GOAT2_", "GOAT_", "T3CODE_", "T3_ACP_MCP_"];
const SCRUBBED_ENV_KEYS = new Set(["ELECTRON_RUN_AS_NODE", "APPIMAGE", "APPDIR", "OWD", "ARGV0"]);
const APPDIR_SCRUBBED_PATH_VARS = new Set(["LD_LIBRARY_PATH", "PATH", "XDG_DATA_DIRS"]);

function stripAppDirSegments(value: string, appDir: string): string {
  const normalizedRoot = resolve(appDir);
  const rootPrefix = normalizedRoot.endsWith(sep) ? normalizedRoot : normalizedRoot + sep;
  return value
    .split(":")
    .filter((segment) => {
      if (segment.length === 0) return false;
      const resolvedSeg = resolve(segment);
      return resolvedSeg !== normalizedRoot && !resolvedSeg.startsWith(rootPrefix);
    })
    .join(":");
}

export function helperEnvironment(
  env: Readonly<Record<string, string | undefined>>,
  options: { readonly pathExists?: (path: string) => boolean } = {},
): NodeJS.ProcessEnv {
  const out: NodeJS.ProcessEnv = {};
  const appDir = typeof env["APPDIR"] === "string" && env["APPDIR"].trim().length > 0 ? env["APPDIR"].trim() : null;

  for (const [key, value] of Object.entries(env)) {
    if (value === undefined) continue;
    if (SCRUBBED_ENV_KEYS.has(key) || SCRUBBED_ENV_PREFIXES.some((prefix) => key.startsWith(prefix))) continue;
    if (appDir !== null && APPDIR_SCRUBBED_PATH_VARS.has(key)) {
      const cleaned = stripAppDirSegments(value, appDir);
      if (cleaned.length > 0) out[key] = cleaned;
      continue;
    }
    out[key] = value;
  }

  // L5: Restore DBUS_SESSION_BUS_ADDRESS when missing while $XDG_RUNTIME_DIR/bus exists.
  const xdgRuntimeDir = out["XDG_RUNTIME_DIR"];
  if (!out["DBUS_SESSION_BUS_ADDRESS"] && typeof xdgRuntimeDir === "string" && xdgRuntimeDir.length > 0) {
    const busSocket = join(xdgRuntimeDir, "bus");
    const checkExists = options.pathExists ?? existsSync;
    if (checkExists(busSocket)) {
      out["DBUS_SESSION_BUS_ADDRESS"] = `unix:path=${busSocket}`;
    }
  }

  return out;
}
