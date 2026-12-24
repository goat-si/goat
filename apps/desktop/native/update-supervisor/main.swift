// GOAT 2 update supervisor (macOS): waits for the app and its host to quit, follows the installed bundle when
// a person moved it meanwhile, then becomes the unchanged swap script (exec keeps the pid the lock names).
// Every check of the update itself stays in that script. When this helper is missing the app starts the
// script directly, as before.
import Darwin
import Foundation

// --handoff-v1 is followed by the exact /bin/sh argv: -c, script, $0, then
// $1..$26 as documented beside SWAP_HELPER_SCRIPT in swapHelperScript.ts.
let input = Array(CommandLine.arguments.dropFirst())
if input == ["--probe"] {
  print("{\"helper\":\"goat2-update-supervisor\",\"version\":1,\"platform\":\"mac_os\"}")
  exit(0)
}
guard input.first == "--handoff-v1", (input.count == 29 || input.count == 30), input[1] == "-c", !input[2].isEmpty, !input[3].isEmpty else { exit(64) }
var args = Array(input.dropFirst())
// sh argv indices 3.. are script $1..; $22 supplies the old bundle identity.
let pidIndex = 3, targetIndex = 4, stagedIndex = 5, newIndex = 6, backupIndex = 7
let stagingIndex = 8, logIndex = 9, kindIndex = 10, relaunchIndex = 11, waitIndex = 12
let cancelIndex = 15, hostIndex = 16, generationIndex = 18, stagedIdentityIndex = 23
let oldIdentityIndex = 24, oldRelaunchIndex = 25
func positivePID(_ s: String) -> pid_t? {
  guard let value = Int32(s), value > 1 else { return nil }; return value
}
func identity(_ s: stat) -> String { "\(s.st_dev):\(s.st_ino)" }
func validIdentity(_ s: String) -> Bool {
  let parts = s.split(separator: ":", omittingEmptySubsequences: false)
  return parts.count == 2 && UInt64(parts[0]) != nil && UInt64(parts[1]) != nil
}
guard let appPID = positivePID(args[pidIndex]),
      (args[hostIndex].isEmpty || positivePID(args[hostIndex]) != nil),
      let seconds = Int(args[waitIndex]), seconds >= 0, seconds <= Int(Int32.max / 10),
      validIdentity(args[oldIdentityIndex]), validIdentity(args[stagedIdentityIndex]),
      [targetIndex, stagedIndex, newIndex, backupIndex, stagingIndex, logIndex].allSatisfy({ args[$0].hasPrefix("/") }),
      args[stagedIndex] == args[newIndex], ["open", "exec"].contains(args[kindIndex]),
      ["keep", "delete"].contains(args[13]), ["foreground", "background", "none"].contains(args[14]),
      args[relaunchIndex].hasPrefix("/"), args[oldRelaunchIndex].hasPrefix("/"),
      (args[cancelIndex].isEmpty || args[cancelIndex].hasPrefix("/")),
      !args[generationIndex].contains("/"), !args[generationIndex].contains("\n") else { exit(64) }

func log(_ message: String) {
  let fd = open(args[logIndex], O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC, 0o600)
  guard fd >= 0 else { return }
  let line = "goat2-update-supervisor: \(message)\n"
  _ = line.withCString { write(fd, $0, strlen($0)) }
  close(fd)
}
func runScript() -> Never {
  let argv: [UnsafeMutablePointer<CChar>?] = (["/bin/sh"] + args).map { strdup($0) } + [nil]
  argv.withUnsafeBufferPointer { ptr in _ = execv("/bin/sh", ptr.baseAddress!) }
  _exit(127)
}
func cancelled() -> Bool { !args[cancelIndex].isEmpty && access(args[cancelIndex], F_OK) == 0 }
func alive(_ pid: pid_t) -> Bool { kill(pid, 0) == 0 }

func identityAt(_ path: String) -> String? {
  var found = stat()
  return lstat(path, &found) == 0 ? identity(found) : nil
}

/// A person put another bundle at the installed path. It must survive: the script's own cancel marker makes
/// it discard the update. Without a usable marker the script must not run at all.
func standDown() -> Never {
  log("another app is at the installed path; leaving it unchanged")
  args[waitIndex] = "1"
  if !args[cancelIndex].isEmpty {
    let marker = open(args[cancelIndex], O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0o600)
    if marker >= 0 { close(marker) }
    if cancelled() { runScript() }
  }
  if identityAt(args[stagedIndex]) == args[stagedIdentityIndex] {
    try? FileManager.default.removeItem(atPath: args[stagedIndex])
  }
  exit(1)
}

/// Runs the script on the original paths, unless something else is installed there by now.
func runInPlace() -> Never {
  if let found = identityAt(args[targetIndex]), found != args[oldIdentityIndex] { standDown() }
  runScript()
}

let fd = open(args[targetIndex], O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
guard fd >= 0 else { runInPlace() }
var oldStat = stat()
guard fstat(fd, &oldStat) == 0, identity(oldStat) == args[oldIdentityIndex] else { runInPlace() }

if !args[generationIndex].isEmpty {
  let tmp = args[stagingIndex] + "/helper.ready.tmp"
  let ready = args[stagingIndex] + "/helper.ready"
  let readyFD = open(tmp, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0o600)
  if readyFD >= 0 {
    let line = "\(args[generationIndex]):\(getpid())\n"
    let count = line.withCString { write(readyFD, $0, strlen($0)) }
    close(readyFD)
    if count == line.utf8.count { _ = rename(tmp, ready) }
  }
}
let limit = seconds > 0 ? seconds : 900
let start = ProcessInfo.processInfo.systemUptime
while alive(appPID) || (positivePID(args[hostIndex]).map(alive) ?? false) {
  if cancelled() || ProcessInfo.processInfo.systemUptime - start >= Double(limit) {
    args[waitIndex] = "1"
    runInPlace()
  }
  usleep(100_000)
}
args[waitIndex] = String(max(1, Int(Double(limit) - (ProcessInfo.processInfo.systemUptime - start))))
if cancelled() { runScript() }
var pathBuffer = [CChar](repeating: 0, count: Int(MAXPATHLEN))
guard fcntl(fd, F_GETPATH, &pathBuffer) == 0 else { runInPlace() }
let current = String(cString: pathBuffer)
var currentStat = stat(), parentStat = stat()
let parent = (current as NSString).deletingLastPathComponent
let valid = lstat(current, &currentStat) == 0 && identity(currentStat) == args[oldIdentityIndex]
let sameDevice = stat(parent, &parentStat) == 0 && parentStat.st_dev == oldStat.st_dev
let writable = access(parent, W_OK) == 0
let decision = relocationDecision(original: args[targetIndex], current: current, identityMatches: valid, sameDevice: sameDevice, writable: writable)
guard decision != .unchanged else { runInPlace() }
let oldTarget = args[targetIndex]
func rewriteTarget() {
  args[targetIndex] = current
  args[relaunchIndex] = relocatedRelaunch(args[relaunchIndex], oldTarget: oldTarget, newTarget: current)
  args[oldRelaunchIndex] = relocatedRelaunch(args[oldRelaunchIndex], oldTarget: oldTarget, newTarget: current)
}
if parent == (oldTarget as NSString).deletingLastPathComponent {
  // Renamed in place: the staged copy is already beside it.
  log("following the renamed app")
  rewriteTarget(); runScript()
}
let movedAlong = (parent as NSString).appendingPathComponent((args[stagedIndex] as NSString).lastPathComponent)
if identityAt(args[stagedIndex]) != args[stagedIdentityIndex], identityAt(movedAlong) == args[stagedIdentityIndex] {
  // The folder that holds the app moved, and the staged copy with it.
  log("following the moved folder")
  args[stagedIndex] = movedAlong
  args[newIndex] = movedAlong
  args[backupIndex] = (parent as NSString).appendingPathComponent((args[backupIndex] as NSString).lastPathComponent)
  rewriteTarget(); runScript()
}
guard decision == .relocate, let sibling = relocatedSibling(originalSibling: args[newIndex], oldTarget: oldTarget, newTarget: current) else {
  log("relocation cannot move staged update; refusing swap")
  rewriteTarget(); runScript()
}
if cancelled() { runScript() }
if renamex_np(args[stagedIndex], sibling, UInt32(RENAME_EXCL)) != 0 {
  log("could not move staged update; refusing swap")
  rewriteTarget(); runScript()
}
args[stagedIndex] = sibling
args[newIndex] = sibling
let oldName = (oldTarget as NSString).lastPathComponent
let newName = (current as NSString).lastPathComponent
let backupName = (args[backupIndex] as NSString).lastPathComponent.replacingOccurrences(of: oldName, with: newName, options: [.anchored], range: nil)
let hiddenBackupName = backupName.hasPrefix(".\(oldName)") ? ".\(newName)" + backupName.dropFirst(oldName.count + 1) : backupName
args[backupIndex] = (parent as NSString).appendingPathComponent(hiddenBackupName)
rewriteTarget()
var movedStat = stat()
if lstat(sibling, &movedStat) != 0 || identity(movedStat) != args[stagedIdentityIndex] {
  log("staged update identity changed after move")
} else {
  log("staged update followed moved app")
}
runScript()
