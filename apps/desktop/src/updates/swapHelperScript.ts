import { existsSync } from "node:fs";
import { ROLLBACK_SUFFIX, ROLLBACK_SH, VERIFY_RELAUNCH_SH } from "./updaterRollbackAndCancel.ts";
import { join, posix, resolve, sep } from "node:path";
import { PRESERVED_EXTRA_CA_CERTS_ENV, resolvePreservedLinuxExtraCaCerts } from "../app/linuxSandboxProbe.ts";
import { BACKGROUND_RELAUNCH_FLAG } from "./updatePresence.ts";

/** The longest a swap helper waits for the app to quit before it gives up and leaves the app unchanged. */
export const SWAP_HELPER_MAX_WAIT_S = 900;

/**
 * The data folder and host port a relaunched app gets back (#5946). helperEnvironment drops every GOAT2_ variable,
 * and under systemd-run the helper does not see the caller's environment at all, so both travel as helper arguments
 * and the helper exports them only for the app it starts. Only an absolute folder and a decimal port 0-65535 pass
 * (0 asks for a free port; the port is normalized as desktopChannel's Number() reads it, so "03974" stays 3974);
 * anything else becomes "" and the relaunched app uses its channel default.
 */
export function relaunchIdentityArgs(dataDir: string | undefined, hostPort: string | undefined): [string, string] {
  const dir = typeof dataDir === "string" && posix.isAbsolute(dataDir) && !dataDir.includes("\0") ? dataDir : "";
  const digits = typeof hostPort === "string" ? hostPort.trim() : "";
  const port = /^[0-9]{1,5}$/.test(digits) && Number(digits) <= 65535 ? String(Number(digits)) : "";
  return [dir, port];
}

/**
 * The corporate CA path the Linux launcher saved for this run, as one more helper argument (for the reasons above), or none.
 * The relaunched launcher gets it as NODE_EXTRA_CA_CERTS and saves it again.
 */
export function relaunchCaArgs(env: Readonly<Record<string, string | undefined>>): readonly string[] {
  const saved = resolvePreservedLinuxExtraCaCerts({ [PRESERVED_EXTRA_CA_CERTS_ENV]: env[PRESERVED_EXTRA_CA_CERTS_ENV] });
  return saved === undefined ? [] : [saved];
}

/**
 * sh function: exports $RELAUNCH_DATA_DIR / $RELAUNCH_HOST_PORT / $RELAUNCH_CA_CERTS as GOAT2_DATA_DIR / GOAT2_HOST_PORT /
 * NODE_EXTRA_CA_CERTS when set. The saved name goes along for a fallback that starts the app without its launcher.
 * Called right before the app is started, so no other helper step sees them.
 */
export const RELAUNCH_IDENTITY_SH = [
  "export_relaunch_identity() {",
  '  case "$RELAUNCH_DATA_DIR" in /*) GOAT2_DATA_DIR=$RELAUNCH_DATA_DIR; export GOAT2_DATA_DIR ;; esac',
  '  case "$RELAUNCH_HOST_PORT" in ""|*[!0-9]*) ;; *) GOAT2_HOST_PORT=$RELAUNCH_HOST_PORT; export GOAT2_HOST_PORT ;; esac',
  '  case "$RELAUNCH_CA_CERTS" in /*) NODE_EXTRA_CA_CERTS=$RELAUNCH_CA_CERTS; export NODE_EXTRA_CA_CERTS',
  `    ${PRESERVED_EXTRA_CA_CERTS_ENV}=$RELAUNCH_CA_CERTS; export ${PRESERVED_EXTRA_CA_CERTS_ENV} ;; esac`,
  "}",
].join("\n");

/**
 * POSIX sh helper. Constant argv-only script: every path reaches it as a positional parameter ($1..$26),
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
 *   $22 optional old target dev:ino (for positively identifying old-bundle stray SingletonLock PIDs)
 *   $23 old install relaunch path (defaults to $9)
 *   $24 optional absolute data folder the relaunched app gets as GOAT2_DATA_DIR (relaunchIdentityArgs)
 *   $25 optional host port the relaunched app gets as GOAT2_HOST_PORT (relaunchIdentityArgs)
 *   $26 optional CA file the relaunched app gets as NODE_EXTRA_CA_CERTS (relaunchCaArgs)
 */
export const SWAP_HELPER_SCRIPT = [
  "set -u",
  'PID=$1; TARGET=$2; STAGED=$3; NEWTMP=$4; BACKUP=$5; STAGING=$6; LOG=$7; KIND=$8; RELAUNCH=$9; WAIT=${10}; KEEP=${11}; ACTIVATION=${12:-foreground}; CANCEL=${13:-}',
  'HOST_PID=${14:-}; SWAP_LOCK=${15:-}; SWAP_GEN=${16:-}; EXPECTED_MANIFEST=${17:-}; SWAP_BIN=${18:-}; USER_DATA=${19:-}; OLD_APPDIR=${20:-}; EXPECTED_DEVINO=${21:-}; OLD_TARGET_DEVINO=${22:-}',
  'NEW_RELAUNCH=$RELAUNCH; RELAUNCH=${23:-$RELAUNCH}; OLD_RELAUNCH=$RELAUNCH; RELAUNCH_DATA_DIR=${24:-}; RELAUNCH_HOST_PORT=${25:-}; RELAUNCH_CA_CERTS=${26:-}',
  'ROLLBACK="${TARGET}' + ROLLBACK_SUFFIX + '"',
  "log() { printf '%s goat2-update-helper: %s\\n' \"$(date -u +%Y-%m-%dT%H:%M:%SZ)\" \"$1\" >>\"$LOG\" 2>/dev/null || true; }",
  // Compare-and-remove swap.lock strictly under the kernel-atomic swap.lock.mu mkdir mutex (C-Gate P1 #2).
  "release_lock() {",
  '  [ -n "$SWAP_LOCK" ] && [ -n "$SWAP_GEN" ] || return 0',
  '  mu="${SWAP_LOCK}.mu"; m=0; got=0',
  '  while [ "$m" -lt 100 ]; do',
  '    if mkdir "$mu" 2>/dev/null; then got=1; break; fi',
  "    sleep 0.02; m=$((m + 1))",
  "  done",
  '  [ "$got" = 1 ] || return 0',
  '  if [ -f "$SWAP_LOCK" ] && grep -F -q -- "$SWAP_GEN" "$SWAP_LOCK" 2>/dev/null; then rm -f -- "$SWAP_LOCK" 2>/dev/null || true; fi',
  '  rmdir "$mu" 2>/dev/null || true',
  "}",
  'cleanup() { rm -rf -- "$STAGING" 2>/dev/null || true; }',
  'OWNED=0; if [ "$STAGED" = "$NEWTMP" ]; then OWNED=1; fi',
  'discard() { release_lock; if [ "$OWNED" = 1 ]; then rm -rf -- "$NEWTMP" 2>/dev/null || true; fi; cleanup; }',
  'cancelled() { [ -n "$CANCEL" ] && [ -e "$CANCEL" ]; }',
  // Authenticated ready handshake when generation is set.
  'if [ -n "$SWAP_GEN" ] && [ -d "$STAGING" ]; then printf "%s:%s\\n" "$SWAP_GEN" "$$" >"$STAGING/helper.ready.tmp" 2>/dev/null && mv -f -- "$STAGING/helper.ready.tmp" "$STAGING/helper.ready" 2>/dev/null || true; fi',
  RELAUNCH_IDENTITY_SH,
  "RELAUNCH_PID=''",
  "RELAUNCH_RC=0",
  "relaunch() {",
  '  RELAUNCH_PID=""; RELAUNCH_RC=0',
  '  [ "$ACTIVATION" != none ] || return 0',
  "  export_relaunch_identity",
  '  case "$KIND" in',
  "    open)",
  "      rc=1",
  "      for delay in 0 0.25 0.5 1; do",
  '        [ "$delay" = 0 ] || sleep "$delay"',
  '        if [ "$ACTIVATION" = background ]; then open -n -g "$RELAUNCH" --args ' + BACKGROUND_RELAUNCH_FLAG + ' >>"$LOG" 2>&1 && { rc=0; break; }',
  '        else open -n "$RELAUNCH" >>"$LOG" 2>&1 && { rc=0; break; }; fi',
  "      done",
  '      RELAUNCH_RC=$rc',
  '      if [ "$rc" -ne 0 ]; then log "relaunch failed after retries"; fi ;;',
  '    exec) if [ "$ACTIVATION" = background ]; then nohup "$RELAUNCH" ' + BACKGROUND_RELAUNCH_FLAG + ' >/dev/null 2>&1 </dev/null & RELAUNCH_PID=$!; else nohup "$RELAUNCH" >/dev/null 2>&1 </dev/null & RELAUNCH_PID=$!; fi ;;',
  '    *) RELAUNCH_RC=1; log "unknown relaunch kind" ;;',
  "  esac",
  "}",
  ...ROLLBACK_SH,
  "refresh_macos_ls() {",
  '  if [ "$(uname -s 2>/dev/null)" = Darwin ]; then',
  '    touch "$TARGET" 2>/dev/null || true',
  '    [ -f "$TARGET/Contents/Info.plist" ] && touch "$TARGET/Contents/Info.plist" 2>/dev/null || true',
  '    LSREG=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Versions/A/Support/lsregister',
  '    [ -x "$LSREG" ] && "$LSREG" -f "$TARGET" >/dev/null 2>&1 || true',
  "  fi",
  "}",
  // Combined dirfd-anchored verification + optional atomic exchange (C-Gate P1 #1 & #5):
  // - Never skips manifest verification when expected values are set (fail closed if no verifier exists).
  // - Verifies parent dir, owner UID, no group/other write bits on tree, recursive SHA-256 manifest,
  //   re-checks (dev, ino), and (when mode=exchange) performs dirfd-anchored atomic exchange in the same process.
  "verify_and_maybe_exchange() {",
  '  MODE=$1; NEWP=$2; TGTP=$3',
  '  if [ "$MODE" = exchange ] && [ -n "${GOAT2_UPDATE_HELPER_NO_EXCHANGE:-}" ]; then return 2; fi',
  '  case "$(uname -s 2>/dev/null)" in',
  "    Darwin)",
  '      if [ -n "$SWAP_BIN" ] && [ -x "$SWAP_BIN" ]; then',
  '        if [ "$MODE" = exchange ]; then "$SWAP_BIN" --internal-verify-and-exchange "$NEWP" "$TGTP" "$EXPECTED_DEVINO" "$EXPECTED_MANIFEST"',
  '        else "$SWAP_BIN" --internal-verify-manifest "$NEWP" "$TGTP" "$EXPECTED_DEVINO" "$EXPECTED_MANIFEST"; fi',
  "      else",
  '        [ -x /usr/bin/perl ] || return 1',
  "        /usr/bin/perl -MDigest::SHA -MFcntl -MFile::Basename -e '",
  '          my ($mode, $root, $target, $exp_devino, $exp_manifest) = @ARGV;',
  '          my ($da, $ba) = (dirname($root), basename($root)); my ($db, $bb) = (dirname($target), basename($target));',
  '          exit 1 if $da ne $db;',
  '          my @ps = lstat($da) or exit 2;',
  '          exit 3 if -l $da || ! -d _;',
  '          my $pmode = $ps[2] & 07777; exit 4 if (($pmode & 0002) && !($pmode & 01000));',
  '          my $O_DIRECTORY = 0x100000; my $O_NOFOLLOW = 0x0100;',
  '          sysopen(my $dh, $da, O_RDONLY() | $O_DIRECTORY | $O_NOFOLLOW) or exit 2;',
  '          my @rs = lstat($root) or exit 5;',
  '          exit 6 if -l $root;',
  '          exit 7 if $rs[4] != $> || (($rs[2] & 0022) != 0);',
  '          if ($exp_devino ne "") { exit 8 if "$rs[0]:$rs[1]" ne $exp_devino; }',
  '          my %snap; my %dents; my %dig;',
  '          my $stamp = sub { my @s = @_; return join(":", $s[0], $s[1], $s[2], $s[4], $s[7], $s[9], $s[10]); };',
  '          if ($exp_manifest ne "") {',
  '            my @entries;',
  '            my $walk; $walk = sub { my ($dir, $rel) = @_;',
  '              sysopen(my $dfd, $dir, O_RDONLY() | $O_DIRECTORY | $O_NOFOLLOW) or exit 9;',
  '              my @dst = stat($dfd) or exit 9;',
  '              exit 7 if !(-d _) || $dst[4] != $> || (($dst[2] & 0022) != 0);',
  '              $snap{$rel} = $stamp->(@dst);',
  '              opendir(my $od, $dir) or exit 9;',
  '              my @names = sort grep { $_ ne "." && $_ ne ".." } readdir($od);',
  '              closedir($od); close($dfd);',
  '              $dents{$rel} = join("\\0", @names);',
  '              for my $n (@names) {',
  '                my $p = "$dir/$n"; my $r = $rel eq "" ? $n : "$rel/$n";',
  '                my @st = lstat($p) or exit 10;',
  '                if (-l _) { my $lnk = readlink($p); exit 11 if !defined($lnk) || substr($lnk,0,1) eq "/"; $snap{$r} = $stamp->(@st) . "|L|$lnk"; push @entries, "L\\t$r\\t$lnk\\n"; }',
  '                elsif (-d _) { exit 7 if $st[4] != $> || (($st[2] & 0022) != 0); push @entries, "D\\t$r\\n"; $walk->($p, $r); }',
  '                elsif (-f _) {',
  '                  sysopen(my $fh, $p, O_RDONLY() | $O_NOFOLLOW) or exit 10;',
  '                  my @fst = stat($fh) or exit 10;',
  '                  exit 7 if !(-f _) || $fst[4] != $> || (($fst[2] & 0022) != 0);',
  '                  my $h = Digest::SHA->new(256); $h->addfile($fh);',
  '                  my @fst2 = stat($fh) or exit 14; close($fh);',
  '                  exit 14 if $stamp->(@fst) ne $stamp->(@fst2);',
  '                  $snap{$r} = $stamp->(@fst);',
  '                  my $hd = $h->hexdigest; $dig{$r} = $hd;',
  '                  push @entries, "F\\t$r\\t$fst[7]\\t$hd\\n";',
  '                } else { exit 12; }',
  '              }',
  '            };',
  '            if (-f $root) {',
  '              sysopen(my $fh, $root, O_RDONLY() | $O_NOFOLLOW) or exit 10;',
  '              my @fst = stat($fh) or exit 10;',
  '              exit 7 if !(-f _) || $fst[4] != $> || (($fst[2] & 0022) != 0);',
  '              my $h = Digest::SHA->new(256); $h->addfile($fh); close($fh);',
  '              $snap{"."} = $stamp->(@fst);',
  '              my $hd = $h->hexdigest; $dig{"."} = $hd;',
  '              push @entries, "F\\t.\\t$fst[7]\\t$hd\\n";',
  '            } else { $walk->($root, ""); }',
  '            my $all = Digest::SHA->new(256); $all->add($_) for @entries;',
  '            exit 13 if $all->hexdigest ne $exp_manifest;',
  // Second pass re-hashes file content: a same-length in-place rewrite can keep every stat field.
  '            my $rehash = sub { my ($p, $k) = @_;',
  '              sysopen(my $fh2, $p, O_RDONLY() | $O_NOFOLLOW) or exit 14;',
  '              my @f2 = stat($fh2) or exit 14;',
  '              exit 14 if !(-f _) || $stamp->(@f2) ne $snap{$k};',
  '              my $h2 = Digest::SHA->new(256); $h2->addfile($fh2); close($fh2);',
  '              exit 14 if $h2->hexdigest ne $dig{$k};',
  '            };',
  '            if (-f $root) { my @rs2 = lstat($root) or exit 14; exit 14 if $stamp->(@rs2) ne $snap{"."}; $rehash->($root, "."); }',
  '            else {',
  '              my $rev; $rev = sub { my ($dir, $rel) = @_;',
  '                my @ds2 = lstat($dir) or exit 14;',
  '                exit 14 if -l _ || !(-d _) || $stamp->(@ds2) ne $snap{$rel};',
  '                opendir(my $od, $dir) or exit 14;',
  '                my @names = sort grep { $_ ne "." && $_ ne ".." } readdir($od); closedir($od);',
  '                exit 14 if join("\\0", @names) ne $dents{$rel};',
  '                for my $n (@names) {',
  '                  my $p = "$dir/$n"; my $r = $rel eq "" ? $n : "$rel/$n";',
  '                  my @s2 = lstat($p) or exit 14;',
  '                  if (-l _) { my $lnk = readlink($p); exit 14 if !defined($lnk) || ($stamp->(@s2) . "|L|$lnk") ne $snap{$r}; }',
  '                  elsif (-d _) { $rev->($p, $r); }',
  '                  elsif (-f _) { exit 14 if $stamp->(@s2) ne $snap{$r}; $rehash->($p, $r); }',
  '                  else { exit 14; }',
  '                }',
  '              };',
  '              $rev->($root, "");',
  '            }',
  '          }',
  '          if ($mode eq "exchange") {',
  '            my $rc = syscall(488, fileno($dh), $ba, fileno($dh), $bb, 2);',
  '            close($dh); exit($rc == 0 ? 0 : 2);',
  '          }',
  '          close($dh); exit 0;',
  "        ' -- \"$MODE\" \"$NEWP\" \"$TGTP\" \"$EXPECTED_DEVINO\" \"$EXPECTED_MANIFEST\"",
  "      fi ;;",
  "    *)",
  // Linux: prefer bundled static Rust helper FIRST (dirfd + O_NOFOLLOW + raw SYS_renameat2, glibc 2.28 safe).
  '      if [ -n "$SWAP_BIN" ] && [ -x "$SWAP_BIN" ]; then',
  '        if [ "$MODE" = exchange ]; then "$SWAP_BIN" --internal-verify-and-exchange "$NEWP" "$TGTP" "$EXPECTED_DEVINO" "$EXPECTED_MANIFEST"',
  '        else "$SWAP_BIN" --internal-verify-manifest "$NEWP" "$TGTP" "$EXPECTED_DEVINO" "$EXPECTED_MANIFEST"; fi',
  '      elif command -v python3 >/dev/null 2>&1; then',
  "        python3 -c '",
  "import ctypes, hashlib, os, platform, stat, sys",
  "mode, root, target, exp_di, exp_m = sys.argv[1:6]",
  "da, ba = os.path.split(root); db, bb = os.path.split(target)",
  "if da != db: sys.exit(1)",
  "dirfd = os.open(da, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)",
  "try:",
  "  ps = os.fstat(dirfd); pmode = ps.st_mode & 0o7777",
  "  if (pmode & 0o002) and not (pmode & 0o1000): sys.exit(4)",
  "  rs = os.lstat(ba, dir_fd=dirfd); euid = os.geteuid()",
  "  if stat.S_ISLNK(rs.st_mode) or rs.st_uid != euid or (rs.st_mode & 0o022): sys.exit(7)",
  '  if exp_di and f"{rs.st_dev}:{rs.st_ino}" != exp_di: sys.exit(8)',
  "  if exp_m:",
  "    entries = []",
  "    def st_key(s): return (s.st_dev, s.st_ino, s.st_size, s.st_mode, s.st_uid, s.st_mtime_ns, s.st_ctime_ns)",
  "    def sha_fd(fd):",
  "      h = hashlib.sha256()",
  "      st1 = os.fstat(fd)",
  "      if not stat.S_ISREG(st1.st_mode) or st1.st_uid != euid or (st1.st_mode & 0o022): os.close(fd); sys.exit(7)",
  "      with os.fdopen(fd, \"rb\") as f:",
  "        for c in iter(lambda: f.read(65536), b\"\"): h.update(c)",
  "        st2 = os.fstat(f.fileno())",
  "      if st_key(st1) != st_key(st2): sys.exit(14)",
  "      return h.hexdigest(), st1",
  "    def walk(dfd, rel):",
  "      snap = []",
  "      for n in sorted(os.listdir(dfd)):",
  "        r = n if not rel else rel + \"/\" + n",
  "        st = os.lstat(n, dir_fd=dfd)",
  "        if stat.S_ISLNK(st.st_mode):",
  "          lnk = os.readlink(n, dir_fd=dfd)",
  "          if lnk.startswith(\"/\"): sys.exit(11)",
  "          entries.append(f\"L\\t{r}\\t{lnk}\\n\")",
  "          snap.append((n, \"L\", st_key(st), lnk))",
  "        elif stat.S_ISDIR(st.st_mode):",
  "          cfd = os.open(n, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=dfd)",
  "          try:",
  "            cst = os.fstat(cfd)",
  "            if not stat.S_ISDIR(cst.st_mode) or cst.st_uid != euid or (cst.st_mode & 0o022): sys.exit(7)",
  "            entries.append(f\"D\\t{r}\\n\")",
  "            kids = walk(cfd, r)",
  "            if st_key(os.fstat(cfd)) != st_key(cst): sys.exit(14)",
  "            snap.append((n, \"D\", st_key(cst), kids))",
  "          finally: os.close(cfd)",
  "        elif stat.S_ISREG(st.st_mode):",
  "          ffd = os.open(n, os.O_RDONLY | os.O_NOFOLLOW, dir_fd=dfd)",
  "          dig, fst = sha_fd(ffd)",
  "          entries.append(f\"F\\t{r}\\t{fst.st_size}\\t{dig}\\n\")",
  "          snap.append((n, \"F\", st_key(fst), dig))",
  "        else: sys.exit(12)",
  "      return snap",
  "    def reverify(dfd, snap):",
  "      names = sorted(os.listdir(dfd))",
  "      if len(names) != len(snap): sys.exit(14)",
  "      for n, (en, kind, ek, extra) in zip(names, snap):",
  "        if n != en: sys.exit(14)",
  "        st = os.lstat(n, dir_fd=dfd)",
  "        if st_key(st) != ek: sys.exit(14)",
  "        if kind == \"L\":",
  "          if os.readlink(n, dir_fd=dfd) != extra: sys.exit(14)",
  "        elif kind == \"D\":",
  "          cfd = os.open(n, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=dfd)",
  "          try:",
  "            if st_key(os.fstat(cfd)) != ek: sys.exit(14)",
  "            reverify(cfd, extra)",
  "          finally: os.close(cfd)",
  // Second pass re-hashes file content: a same-length in-place rewrite can keep every stat field.
  "        elif kind == \"F\":",
  "          ffd = os.open(n, os.O_RDONLY | os.O_NOFOLLOW, dir_fd=dfd)",
  "          dig2, fst2 = sha_fd(ffd)",
  "          if dig2 != extra or st_key(fst2) != ek: sys.exit(14)",
  "    root_snap = None; root_key = None; root_dig = None",
  "    if stat.S_ISREG(rs.st_mode):",
  "      ffd = os.open(ba, os.O_RDONLY | os.O_NOFOLLOW, dir_fd=dirfd)",
  "      dig, fst = sha_fd(ffd)",
  "      root_key = st_key(fst)",
  "      root_dig = dig",
  "      entries.append(f\"F\\t.\\t{fst.st_size}\\t{dig}\\n\")",
  "    else:",
  "      rfd = os.open(ba, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=dirfd)",
  "      try:",
  "        rst = os.fstat(rfd)",
  "        if not stat.S_ISDIR(rst.st_mode) or rst.st_uid != euid or (rst.st_mode & 0o022): sys.exit(7)",
  "        root_snap = walk(rfd, \"\")",
  "        root_key = st_key(rst)",
  "        if st_key(os.fstat(rfd)) != root_key: sys.exit(14)",
  "      finally: os.close(rfd)",
  "    all_h = hashlib.sha256()",
  "    for e in entries: all_h.update(e.encode(\"utf-8\"))",
  "    if all_h.hexdigest() != exp_m: sys.exit(13)",
  "    rs2 = os.lstat(ba, dir_fd=dirfd)",
  "    if st_key(rs2) != root_key: sys.exit(14)",
  "    if root_dig is not None:",
  "      ffd2 = os.open(ba, os.O_RDONLY | os.O_NOFOLLOW, dir_fd=dirfd)",
  "      dig2, fst2 = sha_fd(ffd2)",
  "      if dig2 != root_dig or st_key(fst2) != root_key: sys.exit(14)",
  "    if root_snap is not None:",
  "      rfd2 = os.open(ba, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=dirfd)",
  "      try:",
  "        if st_key(os.fstat(rfd2)) != root_key: sys.exit(14)",
  "        reverify(rfd2, root_snap)",
  "      finally: os.close(rfd2)",
  "  if mode == \"exchange\":",
  "    libc = ctypes.CDLL(None, use_errno=True)",
  "    nr = {\"x86_64\": 316, \"aarch64\": 276, \"arm64\": 276}.get(platform.machine())",
  "    if nr is not None:",
  "      rc = libc.syscall(nr, dirfd, os.fsencode(ba), dirfd, os.fsencode(bb), 2)",
  "    else:",
  "      rc = libc.renameat2(dirfd, os.fsencode(ba), dirfd, os.fsencode(bb), 2)",
  "    sys.exit(0 if rc == 0 else 2)",
  "finally:",
  "  os.close(dirfd)",
  "' \"$MODE\" \"$NEWP\" \"$TGTP\" \"$EXPECTED_DEVINO\" \"$EXPECTED_MANIFEST\"",
  // Fail closed when expected integrity proof was requested but no verifier exists (C-Gate P1 #1).
  '      elif [ -z "$EXPECTED_MANIFEST" ] && [ -z "$EXPECTED_DEVINO" ]; then',
  '        if [ "$MODE" = exchange ] && mv --help 2>/dev/null | grep -q -e --exchange; then mv -T --exchange -- "$NEWP" "$TGTP"; else return 2; fi',
  "      else return 1; fi ;;",
  "  esac",
  "}",
  // Verified old-inode stray-PID sweep (C-Gate P1 #3): ONLY terminates a SingletonLock holder owned by our UID
  // whose executable is positively proven to be the replaced/unlinked bundle at $1 (default $NEWTMP).
  "sweep_stray_singleton_holder() {",
  '  SWAPPED_OLD=${1:-$NEWTMP}; SWEEP_MODE=${2:-forward}',
  '  [ -n "$USER_DATA" ] && [ -L "$USER_DATA/SingletonLock" ] || return 0',
  '  link=$(readlink "$USER_DATA/SingletonLock" 2>/dev/null || true)',
  '  spid=${link##*-}',
  '  case "$spid" in ""|*[!0-9]*) return 0 ;; esac',
  '  [ "$spid" -gt 1 ] && [ "$spid" -ne "$$" ] || return 0',
  '  kill -0 "$spid" 2>/dev/null || return 0',
  '  myuid=$(id -u 2>/dev/null || echo -1)',
  '  puid=$(ps -o uid= -p "$spid" 2>/dev/null | tr -d " ")',
  '  [ "$puid" = "$myuid" ] || return 0',
  "  proven_old=0",
  '  case "$(uname -s 2>/dev/null)" in',
  "    Darwin)",
  // After renameatx_np, the swapped-out bundle resides at $SWAPPED_OLD (before rm -rf "$SWAPPED_OLD").
  // Positively verify via lsof txt vnode that $spid is executing a binary inside $SWAPPED_OLD.
  '      if command -v lsof >/dev/null 2>&1; then',
  '        if lsof -a -p "$spid" -d txt -Fn 2>/dev/null | grep -F -q -- "n$SWAPPED_OLD/"; then proven_old=1; fi',
  "      fi ;;",
  "    *)",
  // On Linux, /proc/$spid/exe resolves to "<path> (deleted)" or matches $SWAPPED_OLD / $OLD_TARGET_DEVINO.
  '      if [ -L "/proc/$spid/exe" ]; then',
  '        exe_link=$(readlink "/proc/$spid/exe" 2>/dev/null || true)',
  '        case "$exe_link" in',
  '          "$SWAPPED_OLD"|"$SWAPPED_OLD/"*|"$TARGET (deleted)"|"$TARGET/"*" (deleted)") proven_old=1 ;;',
  "        esac",
  '        if [ "$proven_old" = 0 ] && [ "$SWEEP_MODE" = forward ] && [ -n "$OLD_TARGET_DEVINO" ] && command -v stat >/dev/null 2>&1; then',
  '          cur_di=$(stat -Lc "%d:%i" "/proc/$spid/exe" 2>/dev/null || true)',
  '          [ "$cur_di" = "$OLD_TARGET_DEVINO" ] && proven_old=1',
  "        fi",
  "      fi ;;",
  "  esac",
  '  [ "$proven_old" = 1 ] || return 0',
  '  log "terminating verified old-inode SingletonLock holder pid $spid"',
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
  '  if [ "$i" -gt "$limit" ]; then log "pid $PID or host did not exit within $WAIT s; installed app left unchanged"; discard; if ! kill -0 "$PID" 2>/dev/null; then relaunch; fi; exit 1; fi',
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
  "HAS_ROLLBACK=0; ROLLBACK_PATH=''",
  "verify_and_maybe_exchange exchange \"$NEWTMP\" \"$TARGET\" 2>>\"$LOG\"",
  "ex_rc=$?",
  'if [ "$ex_rc" -eq 0 ]; then',
  '  log "update swapped in atomically"',
  "  sweep_stray_singleton_holder",
  '  if [ "$KEEP" = keep ]; then',
  '    if mv -- "$NEWTMP" "$BACKUP"; then ROLLBACK_PATH=$BACKUP; HAS_ROLLBACK=1; log "previous app kept at $BACKUP: it held files that are not part of the new release";',
  '    else ROLLBACK_PATH=$NEWTMP; HAS_ROLLBACK=1; log "previous app kept at $NEWTMP"; fi',
  "  else",
  '    if [ -L "$ROLLBACK" ]; then rm -f -- "$ROLLBACK" 2>/dev/null || true; elif [ -e "$ROLLBACK" ]; then rm -rf -- "$ROLLBACK" 2>/dev/null || true; fi',
  '    if mv -- "$NEWTMP" "$ROLLBACK"; then ROLLBACK_PATH=$ROLLBACK; HAS_ROLLBACK=1; log "previous app preserved at $ROLLBACK until relaunch is verified";',
  '    else rm -rf -- "$NEWTMP" 2>/dev/null || log "could not remove the previous app"; fi',
  "  fi",
  'elif [ "$ex_rc" -eq 2 ] && [ -f "$TARGET" ] && [ ! -L "$TARGET" ] && [ -f "$NEWTMP" ] && verify_and_maybe_exchange verify "$NEWTMP" "$TARGET" 2>>"$LOG"; then',
  '  if [ -L "$ROLLBACK" ]; then rm -f -- "$ROLLBACK" 2>/dev/null || true; elif [ -e "$ROLLBACK" ]; then rm -rf -- "$ROLLBACK" 2>/dev/null || true; fi',
  '  if ln -- "$TARGET" "$ROLLBACK" 2>/dev/null || cp -p -- "$TARGET" "$ROLLBACK" 2>/dev/null; then ROLLBACK_PATH=$ROLLBACK; HAS_ROLLBACK=1; fi',
  '  if mv -T -f -- "$NEWTMP" "$TARGET" 2>>"$LOG" || mv -f -- "$NEWTMP" "$TARGET" 2>>"$LOG"; then',
  '    log "update renamed into place"',
  "    sweep_stray_singleton_holder",
  "  else",
  '    [ "$HAS_ROLLBACK" = 1 ] && rm -f -- "$ROLLBACK_PATH" 2>/dev/null || true',
  '    log "could not rename update into place; installed app left unchanged"; discard; relaunch; exit 1',
  "  fi",
  'elif [ "$ex_rc" -ne 2 ]; then',
  '  log "pre-swap TOCTOU or signed-tree integrity check failed (code $ex_rc); installed app left unchanged"; discard; relaunch; exit 1',
  "else",
  '  log "no atomic exchange for this app folder; installed app left unchanged"; discard; relaunch; exit 1',
  "fi",
  // M11: refresh macOS LaunchServices & Dock cache so updated icon/version take effect immediately.
  "refresh_macos_ls",
  "release_lock",
  'log "update installed; relaunching"',
  'RELAUNCH=$NEW_RELAUNCH',
  "relaunch",
  ...VERIFY_RELAUNCH_SH,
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
