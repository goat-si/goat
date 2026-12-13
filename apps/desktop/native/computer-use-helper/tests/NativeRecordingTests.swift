// Pure checks of NativeRecording.swift (path confinement, symlink rejection, state machine,
// parameter validation) plus McpModeFlags / McpReadOnlyPolicy checks.

import Darwin
import Foundation

struct HelperError: Error {
  let code: String
  let message: String
}
func randomToken() -> String { "testtoken" }
func focusedSecureField() -> FocusedSecureField { .none }
func monotonicNanoseconds() -> UInt64 { DispatchTime.now().uptimeNanoseconds }

private var failed = false
private func check(_ name: String, _ condition: Bool) {
  if condition {
    print("ok   \(name)")
  } else {
    fputs("FAIL \(name)\n", stderr)
    failed = true
  }
}

@main
struct NativeRecordingTests {
  static func main() {
    // 1. StartRequest validation: reject caller-supplied outputPath/path.
    if case .failure(let err) = NativeRecordingPolicy.parseStart([
      "pid": 42, "windowId": 7, "outputPath": "/tmp/evil.mp4",
    ]) {
      check("rejects caller-supplied outputPath", err.code == "bad_request")
    } else {
      check("rejects caller-supplied outputPath", false)
    }

    if case .success(let req) = NativeRecordingPolicy.parseStart([
      "pid": 42, "windowId": 7, "maxDurationSec": 9999, "format": "MOV",
    ]) {
      check(
        "clamps maxDurationSec to hard cap and normalizes format",
        req.maxDurationSec == NativeRecordingPolicy.hardMaxDurationSec && req.fileExtension == "mov")
    } else {
      check("clamps maxDurationSec to hard cap and normalizes format", false)
    }

    if case .failure = NativeRecordingPolicy.parseStart([
      "pid": 42, "windowId": 7, "format": "mkv",
    ]) {
      check("rejects disallowed container format", true)
    } else {
      check("rejects disallowed container format", false)
    }

    // 2. Private 0700 directory verification, symlink rejection, CSPRNG allocation & safe unlink.
    let tmpBase = (NSTemporaryDirectory() as NSString)
      .appendingPathComponent("goat2-rec-test-\(getpid())-\(Int.random(in: 1000...9999))")
    defer { try? FileManager.default.removeItem(atPath: tmpBase) }
    _ = mkdir(tmpBase, 0o700)
    check("verifyPrivateDirectory accepts 0700 owned dir", NativeRecordingPolicy.verifyPrivateDirectory(tmpBase) != nil)

    // Loose permissions (0755) must fail closed.
    let looseDir = (tmpBase as NSString).appendingPathComponent("loose")
    _ = mkdir(looseDir, 0o755)
    _ = chmod(looseDir, 0o755)
    check("verifyPrivateDirectory rejects 0755 dir", NativeRecordingPolicy.verifyPrivateDirectory(looseDir) == nil)

    // Symlink base dir must fail closed (O_NOFOLLOW).
    let linkDir = (tmpBase as NSString).appendingPathComponent("link")
    _ = symlink(tmpBase, linkDir)
    check("verifyPrivateDirectory rejects symlink", NativeRecordingPolicy.verifyPrivateDirectory(linkDir) == nil)

    // Allocate recording target, fail on duplicate token (EEXIST), and safe-unlink regular file.
    if let target = NativeRecordingPolicy.allocateRecordingTarget(
      baseDir: tmpBase, token: "tok_abc123", fileExtension: "mp4")
    {
      check("allocateRecordingTarget creates private subdir", FileManager.default.fileExists(atPath: target.dirPath))
      check(
        "duplicate token fails closed on EEXIST",
        NativeRecordingPolicy.allocateRecordingTarget(
          baseDir: tmpBase, token: "tok_abc123", fileExtension: "mp4") == nil)
      FileManager.default.createFile(atPath: target.filePath, contents: Data("fake-mp4".utf8))
      let unlinked = NativeRecordingPolicy.safeUnlinkRecording(
        dirPath: target.dirPath, fileName: target.fileName)
      check("safeUnlinkRecording removes file and subdir", unlinked && !FileManager.default.fileExists(atPath: target.dirPath))
    } else {
      check("allocateRecordingTarget creates private subdir", false)
    }

    // 3. State machine: max 1 concurrent recording, abort resets cleanly.
    var st = NativeRecordingState()
    check("begin succeeds from idle", st.begin(recordingId: "r1", pid: 42, windowId: 7))
    check("concurrent begin rejected", !st.begin(recordingId: "r2", pid: 42, windowId: 8))
    check("abort returns recordingId and records reason", st.abort(reason: "private") == "r1" && st.abortReason == "private")
    st.reset()
    check("begin succeeds after reset", st.begin(recordingId: "r3", pid: 42, windowId: 9))
    check("stop transitions back to idle", st.stop() == "r3" && st.phase == .idle)

    exit(failed ? 1 : 0)
  }
}
