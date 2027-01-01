import { parseSemver } from "@goat2/client/semver";
import { lstat, readFile, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { releaseSwapLock } from "./swapBootGuard.ts";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import type { InPlaceUpdateResult } from "./prepareInPlaceUpdate.ts";
import type { FileUpdateStorage } from "./FileUpdateStorage.ts";

/** Suffix appended to the target path for the preserved pre-update rollback copy until boot health is verified. */
export const ROLLBACK_SUFFIX = ".rollback";
/** Marker written by the update helper when an update crashes/times out on boot and is rolled back. */
export const BLOCKED_UPDATE_VERSION_FILENAME = "blocked-update-version.json";
/** Maximum time cancelHandOff() waits for a cancelled helper PID to exit before leaving swap.lock intact. */
const CANCEL_HELPER_EXIT_WAIT_MS = 5_000;

export const INSTALL_RECORD_FILE = "desktop-update-install.json";

async function lstatIfPresent(path: string) {
  return lstat(path).catch((error: NodeJS.ErrnoException) => {
    if (error.code === "ENOENT") return null;
    throw error;
  });
}

function requireSemverField(value: unknown): string {
  if (typeof value !== "string" || value.trim() !== value || !parseSemver(value)) {
    throw new UpdateDiagnostic("updateDiagnostic51");
  }
  return value;
}

async function readBlockedUpdateVersion(updatesDir: string, version: string): Promise<string | null> {
  const pendingPath = join(updatesDir, INSTALL_RECORD_FILE);
  const pendingInfo = await lstatIfPresent(pendingPath);
  if (pendingInfo) {
    if (!pendingInfo.isFile()) throw new UpdateDiagnostic("updateDiagnostic51");
    const record = JSON.parse(await readFile(pendingPath, "utf8")) as Record<string, unknown> | null;
    if (!record || typeof record !== "object" || Array.isArray(record)) throw new UpdateDiagnostic("updateDiagnostic51");
    if ((record["rollbackPendingBlock"] === true || record["phase"] === "rolled-back") && requireSemverField(record["targetVersion"]) === version) {
      return version;
    }
  }
  const path = join(updatesDir, BLOCKED_UPDATE_VERSION_FILENAME);
  const info = await lstatIfPresent(path);
  if (!info) return null;
  if (!info.isFile()) throw new UpdateDiagnostic("updateDiagnostic51");
  const raw = JSON.parse(await readFile(path, "utf8")) as { version?: unknown };
  return requireSemverField(raw?.version);
}

async function removeRollbackBackup(targetPath: string | null): Promise<void> {
  if (!targetPath) return;
  const rollbackPath = `${targetPath}${ROLLBACK_SUFFIX}`;
  const info = await lstat(rollbackPath).catch(() => null);
  if (info === null || info.isSymbolicLink()) return;
  await rm(rollbackPath, { recursive: true, force: true });
}

/** Polls until `pid` has exited (returns `true`) or `timeoutMs` elapses while still alive (returns `false`). */
async function waitForHelperPidExit(
  pid: number,
  isAlive: (pid: number) => boolean,
  timeoutMs: number = CANCEL_HELPER_EXIT_WAIT_MS,
): Promise<boolean> {
  if (!Number.isInteger(pid) || pid <= 0) return true;
  const deadline = Date.now() + Math.max(50, timeoutMs);
  while (Date.now() <= deadline) {
    if (!isAlive(pid)) return true;
    await new Promise((resolveDelay) => setTimeout(resolveDelay, 50));
  }
  return !isAlive(pid);
}

export async function shouldDeferBlockedUpdate(
  updatesDir: string, version: string, automatic: boolean, log?: (message: string) => void,
): Promise<boolean> {
  try {
    if (await readBlockedUpdateVersion(updatesDir, version) !== version) return false;
  } catch (error) {
    log?.(`updates: cannot verify the blocked version marker: ${String(error)}`);
    if (automatic) return true;
    throw new UpdateDiagnostic("updateDiagnostic77", { v1: "cannot verify the blocked version marker" });
  }
  log?.(`updates: blocking reinstall of rolled-back version ${version}`);
  if (automatic) return true;
  throw new UpdateDiagnostic("updateDiagnostic77", { v1: `version ${version} previously failed to start and was rolled back` });
}

export async function confirmUpdateBoot(storage: FileUpdateStorage, target: string | null) {
  const result = await storage.confirmWorkspaceMounted();
  if (result.confirmed) await removeRollbackBackup(target);
  return result;
}

function processAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "EPERM";
  }
}

type Handoff = Exclude<InPlaceUpdateResult, { kind: "deferred" }>;

export function createUpdateHandoff(
  updatesDir: string,
  options: {
    readonly log?: (message: string) => void;
    readonly inPlaceUpdateDeps?: { readonly isProcessAlive?: (pid: number) => boolean };
  },
  resume: () => Promise<void>,
  onCancelled: () => Promise<void>,
) {
  let pending: Handoff | null = null;
  let cancelling: Promise<void> | null = null;

  async function cancelPending(): Promise<void> {
    await resume();
    const current = pending;
    if (current?.kind !== "helper-spawned" || !current.cancelPath) return;
    try {
      await writeFile(current.cancelPath, "", { flag: "w" });
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "ENOENT") {
        options.log?.(`updates: could not cancel the waiting update helper: ${String(error)}`);
        return;
      }
    }
    pending = null;
    const { helperPid, swapGeneration } = current;
    const alive = options.inPlaceUpdateDeps?.isProcessAlive ?? processAlive;
    if (helperPid !== undefined && !await waitForHelperPidExit(helperPid, alive)) {
      options.log?.(`updates: waiting update helper (pid ${helperPid}) did not exit in time; keeping swap.lock until it exits`);
    } else if (swapGeneration !== undefined) {
      await releaseSwapLock(updatesDir, swapGeneration).catch(() => undefined);
    }
    await onCancelled();
    options.log?.("updates: the app keeps running; the waiting update helper was told to leave the installed app unchanged");
  }

  return {
    get active() { return pending !== null; },
    record(result: Handoff) { pending = result; },
    cancel() {
      cancelling ??= cancelPending().finally(() => { cancelling = null; });
      return cancelling;
    },
  };
}

export const ROLLBACK_SH = [
  // Allow the boot guard to proceed while the installer still owns the generation.
  "transition_lock() {",
  '  [ -n "$SWAP_LOCK" ] && [ -n "$SWAP_GEN" ] || return 0',
  '  mu="${SWAP_LOCK}.mu"; m=0; got=0',
  '  while [ "$m" -lt 100 ]; do',
  '    if mkdir "$mu" 2>/dev/null; then got=1; break; fi',
  "    sleep 0.02; m=$((m + 1))",
  "  done",
  '  [ "$got" = 1 ] || return 1',
  '  result=1',
  '  if [ -f "$SWAP_LOCK" ] && grep -F -q -- "$SWAP_GEN" "$SWAP_LOCK" 2>/dev/null; then',
  '    if [ "$1" = release ]; then rm -f -- "$SWAP_LOCK" && result=0',
  '    elif grep -q \'^{"relaunchedAtMs":\' "$SWAP_LOCK"; then result=0',
  '    else',
  '      tmp=$(mktemp "$SWAP_LOCK.XXXXXX") && sed "s/^{/{\\\"relaunchedAtMs\\\":$(date +%s)000,/" "$SWAP_LOCK" >"$tmp" && mv -f -- "$tmp" "$SWAP_LOCK" && result=0',
  '    fi',
  '  fi',
  '  rmdir "$mu" 2>/dev/null || true',
  '  return "$result"',
  "}",
  "trap 'transition_lock release' EXIT",
  // Atomic dirfd-anchored rollback exchange (restores previous app at $1 back to $2 without manifest check).
  "exchange_rollback() {",
  '  SRC=$1; DST=$2',
  '  [ ! -L "$SRC" ] && [ -e "$SRC" ] && [ ! -L "$DST" ] && [ -e "$DST" ] || return 1',
  '  if [ -f "$SRC" ] && [ -f "$DST" ]; then mv -T -f -- "$SRC" "$DST" 2>>"$LOG" || mv -f -- "$SRC" "$DST" 2>>"$LOG"; return $?; fi',
  '  if [ -n "$SWAP_BIN" ] && [ -x "$SWAP_BIN" ] && "$SWAP_BIN" --internal-swap-exchange "$SRC" "$DST" 2>>"$LOG"; then return 0; fi',
  '  case "$(uname -s 2>/dev/null)" in',
  "    Darwin)",
  '      [ -x /usr/bin/perl ] || return 1',
  "      /usr/bin/perl -MFcntl -MFile::Basename -e '",
  '        my ($a, $b) = @ARGV; my ($da, $ba) = (dirname($a), basename($a)); my ($db, $bb) = (dirname($b), basename($b));',
  '        exit 1 if $da ne $db;',
  '        sysopen(my $dh, $da, O_RDONLY() | 0x100000 | 0x0100) or exit 2;',
  '        my @sa = lstat($a) or exit 3; my @sb = lstat($b) or exit 3; exit 3 if -l $a || -l $b;',
  '        my $rc = syscall(488, fileno($dh), $ba, fileno($dh), $bb, 2); close($dh); exit($rc == 0 ? 0 : 2);',
  "      ' -- \"$SRC\" \"$DST\" ;;",
  "    *)",
  '      if command -v python3 >/dev/null 2>&1; then',
  "        python3 -c '",
  "import ctypes, os, platform, stat, sys",
  "a, b = sys.argv[1:3]; da, ba = os.path.split(a); db, bb = os.path.split(b)",
  "if da != db: sys.exit(1)",
  "dfd = os.open(da, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)",
  "try:",
  "  if stat.S_ISLNK(os.lstat(ba, dir_fd=dfd).st_mode) or stat.S_ISLNK(os.lstat(bb, dir_fd=dfd).st_mode): sys.exit(3)",
  "  libc = ctypes.CDLL(None, use_errno=True)",
  "  nr = {\"x86_64\": 316, \"aarch64\": 276, \"arm64\": 276}.get(platform.machine())",
  "  rc = libc.syscall(nr, dfd, os.fsencode(ba), dfd, os.fsencode(bb), 2) if nr is not None else libc.renameat2(dfd, os.fsencode(ba), dfd, os.fsencode(bb), 2)",
  "  sys.exit(0 if rc == 0 else 2)",
  "finally: os.close(dfd)",
  "' \"$SRC\" \"$DST\"",
  '      elif mv --help 2>/dev/null | grep -q -e --exchange; then mv -T --exchange -- "$SRC" "$DST"',
  "      else return 1; fi ;;",
  "  esac",
  "}",
  "restore_previous() {",
  '  log "new version failed boot-health check; initiating atomic rollback"',
  '  blocked=0; if record_blocked_version; then blocked=1; else log "could not persist blocked version; retaining install record"; mark_rolled_back || log "could not mark install record as rolled back"; fi',
  '  if [ -n "$ROLLBACK_PATH" ] && [ -e "$ROLLBACK_PATH" ] && [ ! -L "$ROLLBACK_PATH" ]; then',
  '    if [ "$KIND" = exec ] && [ -n "$RELAUNCH_PID" ] && kill -0 "$RELAUNCH_PID" 2>/dev/null; then',
  '      kill -TERM "$RELAUNCH_PID" 2>/dev/null || true',
  '      rw=0; while kill -0 "$RELAUNCH_PID" 2>/dev/null && [ "$rw" -lt 20 ]; do sleep 0.1; rw=$((rw + 1)); done',
  '      if kill -0 "$RELAUNCH_PID" 2>/dev/null; then kill -KILL "$RELAUNCH_PID" 2>/dev/null || true; sleep 0.1; fi',
  "    fi",
  '    if exchange_rollback "$ROLLBACK_PATH" "$TARGET"; then',
  '      log "rolled back to previous app atomically"',
  // Terminate any hung new-app process still holding SingletonLock from the swapped-out $ROLLBACK_PATH before deleting it.
  '      sweep_stray_singleton_holder "$ROLLBACK_PATH" rollback',
  '      if [ "$KEEP" != keep ]; then rm -rf -- "$ROLLBACK_PATH" 2>/dev/null || true; fi',
  '      if [ "$blocked" = 1 ]; then rm -f -- "$INSTALL_RECORD"; fi',
  "      refresh_macos_ls",
  '      RELAUNCH=$OLD_RELAUNCH',
  "      relaunch",
  "    else",
  '      log "atomic rollback exchange failed"; return 1',
  "    fi",
  "  else return 1; fi",
  "}",
  "tag_kept_backup() {",
  '  [ ! -L "$INSTALL_RECORD" ] || return 1',
  '  [ -f "$INSTALL_RECORD" ] || return 0',
  '  [ "$ACTIVATION" = none ] && [ "$KEEP" = keep ] || return 0',
  '  tag=${BACKUP##*.previous-}',
  '  [ "$tag" != "$BACKUP" ] && [ "${#tag}" -eq 12 ] || return 1',
  '  case "$tag" in ""|*[!a-f0-9]*) return 1 ;; esac',
  '  field="\\"backupTag\\":\\"$tag\\""',
  '  tmp=$(mktemp "$INSTALL_RECORD.XXXXXX") || return 1',
  '  grep -q "^{" "$INSTALL_RECORD" && sed "1s/^{/{$field,/" "$INSTALL_RECORD" >"$tmp" && mv -f -- "$tmp" "$INSTALL_RECORD" && return 0',
  '  rm -f -- "$tmp"; return 1',
  "}",
  "arm_boot_check() {",
  '  [ ! -L "$INSTALL_RECORD" ] || return 1; [ -e "$INSTALL_RECORD" ] || return 0; [ -f "$INSTALL_RECORD" ] || return 1',
  '  [ "$ACTIVATION" != none ] || return 0',
  `  field='"rollbackPendingBlock":true'`,
  '  tmp=$(mktemp "$INSTALL_RECORD.XXXXXX") || return 1',
  '  grep -q "^{" "$INSTALL_RECORD" && sed "1s/^{/{$field,/" "$INSTALL_RECORD" >"$tmp" && mv -f -- "$tmp" "$INSTALL_RECORD" && return 0',
  '  rm -f -- "$tmp"; return 1',
  "}",
  "mark_rolled_back() {",
  '  [ -n "$INSTALL_RECORD" ] && [ -f "$INSTALL_RECORD" ] && [ ! -L "$INSTALL_RECORD" ] || return 1; marked=""',
  '  if command -v python3 >/dev/null 2>&1; then',
  '    marked=$(python3 -c \'import json, sys; d = json.load(open(sys.argv[1], encoding="utf-8")); assert isinstance(d, dict); d["rollbackPendingBlock"] = True; d["phase"] = "rolled-back"; print(json.dumps(d, separators=(",", ":")))\' "$INSTALL_RECORD" 2>/dev/null || true)',
  '  elif [ -x /usr/bin/perl ]; then',
  '    marked=$(/usr/bin/perl -MJSON::PP -0777 -ne \'my $d = eval { decode_json($_) }; exit 1 unless ref($d) eq "HASH"; $d->{rollbackPendingBlock} = JSON::PP::true; $d->{phase} = "rolled-back"; print encode_json($d)\' "$INSTALL_RECORD" 2>/dev/null || true)',
  '  else marked=$(sed \'1s/^[[:space:]]*{/{"rollbackPendingBlock":true,"phase":"rolled-back",/\' "$INSTALL_RECORD" 2>/dev/null || true); fi',
  '  case "$marked" in "{"*) ;; *) return 1 ;; esac',
  '  if tmp=$(mktemp "$INSTALL_RECORD.XXXXXX" 2>/dev/null); then',
  '    if printf \'%s\\n\' "$marked" >"$tmp" 2>/dev/null && mv -f -- "$tmp" "$INSTALL_RECORD" 2>/dev/null; then return 0; fi',
  '    rm -f -- "$tmp" 2>/dev/null || true; fi',
  '  (printf \'%s\\n\' "$marked" >"$INSTALL_RECORD") 2>/dev/null || { chmod u+w -- "$INSTALL_RECORD" 2>/dev/null && (printf \'%s\\n\' "$marked" >"$INSTALL_RECORD") 2>/dev/null; }',
  "}",
  "record_blocked_version() {",
  '  [ -n "$USER_DATA" ] && [ -f "$INSTALL_RECORD" ] && [ ! -L "$INSTALL_RECORD" ] || return 1',
  '  bad_ver=""',
  '  if command -v python3 >/dev/null 2>&1; then',
  '    bad_ver=$(python3 -c \'import json, sys; d = json.load(open(sys.argv[1], encoding="utf-8")); v = d.get("targetVersion"); print(v if isinstance(v, str) else "")\' "$INSTALL_RECORD" 2>/dev/null || true)',
  '  elif [ -x /usr/bin/perl ]; then',
  '    bad_ver=$(/usr/bin/perl -0777 -ne \'print $1 if /"targetVersion"\\s*:\\s*"([^"]+)"/\' "$INSTALL_RECORD" 2>/dev/null || true)',
  "  else",
  '    bad_ver=$(sed -n \'s/.*"targetVersion"[[:space:]]*:[[:space:]]*"\\([^"]*\\)".*/\\1/p\' "$INSTALL_RECORD" 2>/dev/null | head -n 1)',
  "  fi",
  '  case "$bad_ver" in ""|*[!A-Za-z0-9._+-]*) return 1 ;; esac',
  '  blk="$USER_DATA/updates/' + BLOCKED_UPDATE_VERSION_FILENAME + '"',
  '  [ ! -d "$blk" ] && tmp=$(mktemp "$blk.XXXXXX") || return 1',
  '  printf \'{"version":"%s","rolledBackAt":"%s"}\\n\' "$bad_ver" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" >"$tmp" && mv -f -- "$tmp" "$blk" && return 0',
  '  rm -f -- "$tmp"; return 1',
  "}",
];

export const RECOVER_ON_QUIT_SH = [
  'INSTALL_RECORD=""; if [ -n "$USER_DATA" ]; then INSTALL_RECORD="$USER_DATA/updates/desktop-update-install.json"; fi',
  'if [ "$ACTIVATION" = rollback ]; then',
  '  [ -f "$INSTALL_RECORD" ] && [ ! -L "$INSTALL_RECORD" ] || exit 1',
  '  ROLLBACK_PATH=$ROLLBACK; if [ "$KEEP" = keep ]; then ROLLBACK_PATH=$BACKUP; fi',
  '  restore_previous; exit $?',
  "fi",
];

export const VERIFY_RELAUNCH_SH = [
  'if [ "$ACTIVATION" = none ]; then cleanup; exit 0; fi',
  'if [ -n "$INSTALL_RECORD" ] && [ -f "$INSTALL_RECORD" ]; then',
  '  BOOT_WAIT=${GOAT2_UPDATE_BOOT_HEALTH_TIMEOUT_S:-30}',
  '  case "$BOOT_WAIT" in ""|*[!0-9]*) BOOT_WAIT=30 ;; esac',
  '  b=0; blimit=$((BOOT_WAIT * 5)); boot_ok=0',
  '  while [ "$b" -le "$blimit" ]; do',
  '    if [ ! -e "$INSTALL_RECORD" ]; then boot_ok=1; break; fi',
  '    if [ "$KIND" = open ] && [ "$RELAUNCH_RC" -ne 0 ]; then break; fi',
  '    if [ "$KIND" = exec ] && [ -n "$RELAUNCH_PID" ] && ! kill -0 "$RELAUNCH_PID" 2>/dev/null; then',
  '      sleep 0.2; if [ ! -e "$INSTALL_RECORD" ]; then boot_ok=1; fi; break',
  "    fi",
  "    sleep 0.2; b=$((b + 1))",
  "  done",
  '  if [ "$boot_ok" = 1 ]; then',
  '    log "relaunch verified healthy; removing rollback backup"',
  '    if [ "$KEEP" != keep ] && [ -n "$ROLLBACK_PATH" ]; then rm -rf -- "$ROLLBACK_PATH" 2>/dev/null || true; fi',
  "    cleanup; exit 0",
  "  fi",
  "  restore_previous; cleanup; exit 1",
  'elif [ "$KIND" = open ] && [ "$RELAUNCH_RC" -ne 0 ] && [ -n "$ROLLBACK_PATH" ]; then',
  '  log "relaunch command failed; rolling back to previous app"',
  '  if exchange_rollback "$ROLLBACK_PATH" "$TARGET"; then',
  '    if [ "$KEEP" != keep ]; then rm -rf -- "$ROLLBACK_PATH" 2>/dev/null || true; fi',
  '    refresh_macos_ls; RELAUNCH=$OLD_RELAUNCH; relaunch',
  "  fi",
  "  cleanup; exit 1",
  "else",
  '  if [ "$KEEP" != keep ] && [ -n "$ROLLBACK_PATH" ]; then rm -rf -- "$ROLLBACK_PATH" 2>/dev/null || true; fi',
  "  cleanup; exit 0",
  "fi",
];

export const ROLLBACK_PS = String.raw`function Start-App([string]$Path) {
  if ($Activation -eq 'none') { return $null }
  try {
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $Path
    if ($Activation -eq 'background') { $info.Arguments = '@@BACKGROUND_RELAUNCH_FLAG@@' }
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.WorkingDirectory = [IO.Path]::GetDirectoryName($Path)
    if ($RelaunchDataDir) { $info.EnvironmentVariables['GOAT2_DATA_DIR'] = $RelaunchDataDir }
    $started = [System.Diagnostics.Process]::Start($info)
    Write-Log "started $Path (pid $($started.Id))"
    return $started
  } catch {
    Write-Log ('could not start ' + $Path + ': ' + $_.Exception.Message)
    return $null
  }
}

function Remove-RollbackDir([string]$Dir) {
  if ([string]::IsNullOrEmpty($Dir) -or -not (Test-Path -LiteralPath $Dir)) { return }
  try {
    $item = Get-Item -LiteralPath $Dir -Force -ErrorAction Stop
    if (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) { return }
    Remove-Item -LiteralPath $Dir -Recurse -Force -ErrorAction SilentlyContinue
  } catch { }
}

function Backup-InstallForRollback([string]$Source, [string]$Dest) {
  if (Test-Path -LiteralPath $Dest) { return $false }
  $partial = $Dest + '-' + [Guid]::NewGuid().ToString('N')
  if (-not (Test-Path -LiteralPath $Source -PathType Container)) { return $false }
  try {
    Copy-Item -LiteralPath $Source -Destination $partial -Recurse -Force -ErrorAction Stop
    if (-not (Test-Path -LiteralPath ([IO.Path]::Combine($partial, $ExeName)) -PathType Leaf)) { throw 'backup executable missing' }
    [IO.Directory]::Move($partial, $Dest)
    return $true
  } catch {
    Write-Log ('could not create rollback backup at ' + $Dest + ': ' + $_.Exception.Message)
    Remove-RollbackDir $partial
    return $false
  }
}

function Arm-BootCheck([string]$RecordPath) {
  if ($Activation -eq 'none') { return $true }
  if (-not (Test-Path -LiteralPath $RecordPath)) { return $true }
  if (-not (Test-Path -LiteralPath $RecordPath -PathType Leaf)) { return $false }
  $tmp = ''
  try {
    if (((Get-Item -LiteralPath $RecordPath -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) { return $false }
    $rec = ConvertFrom-Json ([IO.File]::ReadAllText($RecordPath))
    $rec | Add-Member -NotePropertyName rollbackPendingBlock -NotePropertyValue $true -Force
    $tmp = $RecordPath + '.' + [Guid]::NewGuid().ToString('N')
    [IO.File]::WriteAllText($tmp, (ConvertTo-Json -InputObject $rec -Depth 10 -Compress))
    [IO.File]::Replace($tmp, $RecordPath, $null)
    return $true
  } catch {
    Write-Log ('could not arm boot check: ' + $_.Exception.Message)
    if ($tmp) { Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue }
    return $false
  }
}

function Write-BlockedUpdateVersion([string]$RecordPath, [string]$UpdatesFolder) {
  try {
    $rec = ConvertFrom-Json ([IO.File]::ReadAllText($RecordPath))
    $badVer = [string]$rec.targetVersion
    if ($badVer -notmatch '^[a-zA-Z0-9._+-]+$') { throw 'invalid blocked version' }
    $blockedPath = [IO.Path]::Combine($UpdatesFolder, 'blocked-update-version.json')
    $tmpPath = $blockedPath + '.' + [Guid]::NewGuid().ToString('N')
    $body = ConvertTo-Json -Compress -InputObject @{ version = $badVer; rolledBackAt = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ') }
    [IO.File]::WriteAllText($tmpPath, $body)
    if ([IO.File]::Exists($blockedPath)) { [IO.File]::Replace($tmpPath, $blockedPath, $null) } else { [IO.File]::Move($tmpPath, $blockedPath) }
    return $true
  } catch {
    Write-Log ('could not persist blocked version; retaining install record: ' + $_.Exception.Message)
    return $false
  }
}

function Restore-RollbackDir([string]$RollbackDir, [string]$TargetDir) {
  $rbExe = [IO.Path]::Combine($RollbackDir, $ExeName)
  if (-not (Test-Path -LiteralPath $rbExe -PathType Leaf)) { return $false }
  Stop-OwnedInstallSidecars $TargetDir
  [void](Wait-FileShareProbe ([IO.Path]::Combine($TargetDir, $ExeName)))
  [void](Wait-FileShareProbe ([IO.Path]::Combine($TargetDir, 'resources\bin\goat2-host.exe')))
  $failedDir = $TargetDir.TrimEnd('\') + '.rollback-failed'
  Remove-RollbackDir $failedDir
  try {
    if (Test-Path -LiteralPath $TargetDir) { [IO.Directory]::Move($TargetDir, $failedDir) }
    [IO.Directory]::Move($RollbackDir, $TargetDir)
    Remove-RollbackDir $failedDir
    return (Test-Path -LiteralPath ([IO.Path]::Combine($TargetDir, $ExeName)) -PathType Leaf)
  } catch {
    Write-Log ('could not restore rollback backup: ' + $_.Exception.Message)
    if (-not (Test-Path -LiteralPath $TargetDir) -and (Test-Path -LiteralPath $failedDir)) { try { [IO.Directory]::Move($failedDir, $TargetDir) } catch { } }
    return $false
  }
}

function Start-Previous {
  foreach ($cand in @($CurrentExe, [IO.Path]::Combine((Get-InstallDir), $ExeName))) {
    if (Test-Path -LiteralPath $cand -PathType Leaf) {
      $p = Start-App $cand; if ($null -ne $p) { try { $p.Dispose() } catch { } }; return
    }
  }
  Write-Log 'no installed app to start again'
}

`;

export const RECOVER_ON_QUIT_PS = String.raw`  if ($RollbackOnly) {
    $updatesFolder = [IO.Path]::GetDirectoryName($ResultPath)
    $record = [IO.Path]::Combine($updatesFolder, 'desktop-update-install.json')
    $backup = $installDir.TrimEnd('\') + '.rollback'
    if (-not [string]::Equals($installDir.TrimEnd('\'), [IO.Path]::GetDirectoryName($CurrentExe), [StringComparison]::OrdinalIgnoreCase)) {
      Write-Log 'rollback-only target mismatch; refusing'
      Write-Result -HelperExitCode 15 -Reason 'helper-error' -Detail 'rollback target does not match running install'
      exit 15
    }
    if (-not (Test-Path -LiteralPath $record -PathType Leaf) -or (((Get-Item -LiteralPath $record -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) -or -not (Test-Path -LiteralPath $backup -PathType Container) -or (((Get-Item -LiteralPath $backup -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0)) {
      Write-Log 'rollback-only record or backup missing or unsafe; refusing'
      Write-Result -HelperExitCode 15 -Reason 'helper-error' -Detail 'rollback record or backup is unavailable'
      exit 15
    }
    $blocked = Write-BlockedUpdateVersion $record $updatesFolder
    if (-not (Restore-RollbackDir $backup $installDir)) {
      Write-Log 'rollback-only restore failed'
      Write-Result -HelperExitCode 15 -Reason 'helper-error' -Detail 'new version failed boot-health check and rollback could not complete'
      exit 15
    }
    if ($blocked) { [IO.File]::Delete($record) }
    Write-Result -HelperExitCode 15 -Reason 'helper-error' -Detail 'new version failed boot-health check; rolled back to previous version'
    Start-Previous
    exit 0
  }`;

export const VERIFY_RELAUNCH_PS = String.raw`  $updatesFolder = [IO.Path]::GetDirectoryName($ResultPath)
  $installRecordPath = [IO.Path]::Combine($updatesFolder, 'desktop-update-install.json')
  if ($Activation -ne 'none' -and $hasRollback -and (Test-Path -LiteralPath $installRecordPath)) {
    if (-not (Arm-BootCheck $installRecordPath)) {
      Write-Log 'could not arm boot check; rolling back to previous version'
      $blocked = Write-BlockedUpdateVersion $installRecordPath $updatesFolder
      if (Restore-RollbackDir $rollbackDir $installDir) {
        if ($blocked) { [IO.File]::Delete($installRecordPath) }
        Write-Result -HelperExitCode 15 -Reason 'helper-error' -Detail 'could not arm boot check; rolled back to previous version'
        Start-Previous
      } else {
        Write-Result -HelperExitCode 15 -Reason 'helper-error' -Detail 'could not arm boot check and rollback could not complete'
      }
      exit 15
    }
  }
  $launchedProc = Start-App $installedExe
  if ($Activation -ne 'none' -and $hasRollback -and (Test-Path -LiteralPath $installRecordPath -PathType Leaf)) {
    $bootTimeoutSec = 30
    if ($env:GOAT2_UPDATE_BOOT_HEALTH_TIMEOUT_S) {
      $parsedTimeout = 0
      if ([int]::TryParse($env:GOAT2_UPDATE_BOOT_HEALTH_TIMEOUT_S, [ref]$parsedTimeout) -and $parsedTimeout -gt 0) { $bootTimeoutSec = $parsedTimeout }
    }
    $bootDeadline = [DateTime]::UtcNow.AddSeconds($bootTimeoutSec)
    $bootHealthy = $false
    while ([DateTime]::UtcNow -lt $bootDeadline) {
      if (-not (Test-Path -LiteralPath $installRecordPath -PathType Leaf)) { $bootHealthy = $true; break }
      if ($null -ne $launchedProc -and $launchedProc.HasExited -and $launchedProc.ExitCode -ne 0) {
        Start-Sleep -Milliseconds 1000
        if (-not (Test-Path -LiteralPath $installRecordPath -PathType Leaf)) { $bootHealthy = $true }
        break
      }
      Start-Sleep -Milliseconds 250
    }
    if ($null -ne $launchedProc) {
      if (-not $bootHealthy -and -not $launchedProc.HasExited) {
        try { & taskkill.exe /PID $launchedProc.Id /T /F 2>$null | Out-Null; [void]$launchedProc.WaitForExit(3000) } catch { }
      }
      try { $launchedProc.Dispose() } catch { }
    }
    if ($bootHealthy) {
      Write-Log 'relaunch verified healthy; removing rollback backup'
      Remove-RollbackDir $rollbackDir
      exit 0
    }
    Write-Log 'new version failed boot-health check; initiating rollback to previous version'
    $blocked = Write-BlockedUpdateVersion $installRecordPath $updatesFolder
    [void](Wait-FileShareProbe $installedExe)
    if (Restore-RollbackDir $rollbackDir $installDir) {
      Write-Log 'rolled back to previous version cleanly'
      if ($blocked) { [IO.File]::Delete($installRecordPath) }
      Write-Result -HelperExitCode 15 -Reason 'helper-error' -Detail 'new version failed boot-health check; rolled back to previous version'
      Start-Previous
      exit 15
    }
    Write-Log 'rollback restore failed'
    Write-Result -HelperExitCode 15 -Reason 'helper-error' -Detail 'new version failed boot-health check and rollback could not complete'
    exit 15
  }
  if ($null -ne $launchedProc) { try { $launchedProc.Dispose() } catch { } }
  if ($Activation -ne 'none' -and $hasRollback) { Remove-RollbackDir $rollbackDir }
  exit 0
`;
