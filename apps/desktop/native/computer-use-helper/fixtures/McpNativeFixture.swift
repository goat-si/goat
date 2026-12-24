import Foundation

// The production AX adapter is deliberately absent from this executable. Any accidental
// default-runtime use must fail rather than inspect the host or request TCC permission.
enum SettleWatchEvent {
  case ready([String]), received, changed, resized, ignored, destroyed, unsupported(String)
}
protocol SettleWatch: AnyObject {
  func start(_ emit: @escaping (SettleWatchEvent) -> Void)
  func check(_ ready: @escaping (Bool) -> Void)
  func pageLoading(_ reply: @escaping (Bool) -> Void)
  func cancel()
}
func makeWindowSettleWatch(pid: Int32, windowID: UInt32, permitted: @escaping () -> Bool) -> SettleWatch {
  fatalError("The injected fixture must never construct a live AX observer.")
}
func makeAXRevisionSource(pid: Int32) -> AXRevisionSource? {
  fatalError("The injected fixture must never construct a live AX observer.")
}

private struct ContractFailure: Error, CustomStringConvertible {
  let description: String
}
private func require(_ condition: @autoclosure () throws -> Bool, _ message: String) throws {
  if try !condition() { throw ContractFailure(description: message) }
}
private func dictionary(_ data: Data) throws -> [String: Any] {
  guard let value = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
    throw ContractFailure(description: "Expected a JSON object")
  }
  return value
}
private func object(_ value: Any?) -> [String: Any] { value as? [String: Any] ?? [:] }

private final class ManualClock {
  private final class Alarm {
    let at: Int64
    let order: Int
    let action: () -> Void
    var active = true
    init(_ at: Int64, _ order: Int, _ action: @escaping () -> Void) {
      self.at = at; self.order = order; self.action = action
    }
  }
  var now: Int64 = 0
  private var next = 0
  private var alarms: [Alarm] = []
  func schedule(_ at: Int64, _ action: @escaping () -> Void) -> (() -> Void) {
    next += 1
    let alarm = Alarm(at, next, action)
    alarms.append(alarm)
    return { alarm.active = false }
  }
  func advance(_ to: Int64) throws {
    try require(to >= now, "Manual time cannot move backwards")
    while let alarm = alarms.filter({ $0.active && $0.at <= to }).min(by: {
      $0.at == $1.at ? $0.order < $1.order : $0.at < $1.at
    }) {
      alarm.active = false
      now = alarm.at
      alarm.action()
    }
    now = to
  }
}

private final class FakeWatch: SettleWatch {
  var started = false
  var cancelled = false
  var holdChecks = false
  var allowed = true
  var loading = false
  private var checks: [(Bool) -> Void] = []
  var emit: ((SettleWatchEvent) -> Void)?
  func start(_ emit: @escaping (SettleWatchEvent) -> Void) { started = true; self.emit = emit }
  func cancel() { cancelled = true }
  func check(_ ready: @escaping (Bool) -> Void) {
    if holdChecks { checks.append(ready) }
    else { ready(allowed && !cancelled) }
  }
  func pageLoading(_ reply: @escaping (Bool) -> Void) { reply(loading) }
  func completeChecks(_ allowed: Bool) {
    let pending = checks
    checks.removeAll()
    for ready in pending { ready(allowed) }
  }
  // Keep the callback so tests can deliver a callback already queued at cancellation.
  func send(_ event: SettleWatchEvent) { emit?(event) }
}

private final class FakeWriter: McpWriting {
  private struct Queued {
    let data: Data
    let live: () -> Bool
    let done: (Bool) -> Void
  }
  var frames: [Data] = []
  var held = false
  private var closed = false
  private var queued: [Queued] = []
  @discardableResult
  func write(_ frame: Data, live: () -> Bool) throws -> Bool {
    guard live() else { return false }
    frames.append(frame)
    return true
  }
  func enqueue(_ frame: Data, live: @escaping () -> Bool, done: @escaping (Bool) -> Void) {
    guard !closed else { done(false); return }
    queued.append(Queued(data: frame, live: live, done: done))
    if !held { flush() }
  }
  func flush() {
    while !queued.isEmpty {
      let item = queued.removeFirst()
      let written = item.live()
      if written { frames.append(item.data) }
      item.done(written)
    }
  }
  func closeNative() {
    closed = true
    let items = queued
    queued.removeAll()
    for item in items { item.done(false) }
  }
}

private let allowedManifest = """
# Written by GOAT at each driver start. See ADR-0022.
version: 3
resources:
  desktop:
    display: true
  apps:
    - bundle_id: "si.goat.fixture"
allow:
  tools:
    - "get_window_state"

"""

private final class Harness {
  let clock = ManualClock()
  let watch = FakeWatch()
  let driver = FakeWriter()
  let provider = FakeWriter()
  private(set) var watchCount = 0
  private(set) var observedTarget: (Int32, UInt32)?
  private(set) var failures: [String] = []
  var session: McpNativeSession!
  init(manifest: String = allowedManifest, bundle: String? = "si.goat.fixture") {
    session = McpNativeSession(driver: driver, provider: provider,
      manifest: NativeManifest(text: manifest), runtime: SettleRuntime(
        now: { [clock] in clock.now },
        schedule: { [clock] at, action in clock.schedule(at, action) },
        bundleID: { _ in bundle },
        watch: { [unowned self] pid, window, _ in
          self.watchCount += 1
          self.observedTarget = (pid, window)
          return self.watch
        }), fail: { [unowned self] code, message in self.failures.append("\(code): \(message)") })
  }
  func input(_ frame: Data) throws {
    try validateMcpObjectSyntax(frame)
    try session.fromProvider(frame)
    try require(failures.isEmpty, "Native transport failed: \(failures)")
  }
  func call(_ id: Any = "wait", _ tool: String = "wait_for_window_settle",
            _ args: [String: Any] = ["pid": 41, "window_id": 73, "quiet_ms": 200, "timeout_ms": 1000]) throws {
    try input(mcpJSON(["jsonrpc": "2.0", "id": id, "method": "tools/call",
      "params": ["name": tool, "arguments": args]]))
  }
  func ready() { watch.send(.ready(["window", "application"])) }
  func cancel(_ id: Any = "wait") throws {
    try input(mcpJSON(["jsonrpc": "2.0", "method": "notifications/cancelled", "params": ["requestId": id]]))
  }
  func reply(_ index: Int, token: String = "snapshot", invalidated: [String] = [],
             code: String? = nil, rpcCode: Int? = nil, degraded: Bool = false) throws {
    let request = try dictionary(driver.frames[index])
    guard let id = request["id"] else { throw ContractFailure(description: "Driver request has no ID") }
    var envelope: [String: Any] = ["jsonrpc": "2.0", "id": id]
    if let rpcCode {
      envelope["error"] = ["code": rpcCode, "message": "CannotComplete"]
    } else {
      var structured: [String: Any] = ["snapshot_id": token, "invalidated_snapshot_ids": invalidated,
        "tree": "fixture-tree", "degraded": degraded, "pid": 41, "window_id": 73]
      if let code { structured["code"] = code }
      envelope["result"] = ["structuredContent": structured, "isError": code != nil,
        "content": [["type": "text", "text": "fixture sample"],
          ["type": "image", "mimeType": "image/png", "data": "Zml4dHVyZQ=="]]]
    }
    try driverReply(mcpJSON(envelope))
  }
  func driverReply(_ frame: Data) throws {
    try validateMcpObjectSyntax(frame)
    try session.fromDriver(frame)
    try require(failures.isEmpty, "Native transport failed: \(failures)")
  }
  func result(_ index: Int = 0) throws -> [String: Any] {
    try require(provider.frames.count > index, "Missing provider result \(index)")
    return object(try dictionary(provider.frames[index])["result"])
  }
  func detail(_ index: Int = 0) throws -> [String: Any] { object(try result(index)["structuredContent"]) }
  func expectCode(_ code: String, _ index: Int = 0) throws {
    try require(try result(index)["isError"] as? Bool == true, "\(code) must be an MCP tool error")
    try require(try detail(index)["code"] as? String == code, "Expected error \(code), got \(try detail(index))")
  }
  func expectOutcome(_ outcome: String, unavailable: Bool, _ index: Int = 0) throws {
    let detail = try detail(index)
    try require(object(detail["settle"])["outcome"] as? String == outcome, "Expected \(outcome), got \(detail)")
    let sample = object(detail["sample"])
    try require(sample["unavailable"] as? Bool == unavailable, "Incorrect sample availability: \(sample)")
    if unavailable { try require(!(sample["reason"] as? String ?? "").isEmpty, "Unavailable sample requires a reason") }
  }
}

private func fresh() throws {
  let h = Harness()
  try h.call("wait", "wait_for_window_settle", ["pid": 41, "window_id": 73,
    "quiet_ms": 200, "timeout_ms": 1000, "session": "fixture-session"])
  try require(h.watch.started && h.driver.frames.isEmpty, "Subscription readiness must precede the baseline")
  try require(h.observedTarget?.0 == 41 && h.observedTarget?.1 == 73, "Observer must use the exact requested PID/window")
  h.ready()
  try require(h.driver.frames.count == 1, "Ready must dispatch baseline")
  let baseline = object(object(try dictionary(h.driver.frames[0])["params"])["arguments"])
  try require(baseline["pid"] as? Int == 41 && baseline["window_id"] as? Int == 73, "Sample must use the exact observed PID/window")
  try require(baseline["session"] as? String == "fixture-session", "Samples must use the same driver session")
  try h.clock.advance(20)
  try h.reply(0, token: "baseline", invalidated: ["older"])
  try h.clock.advance(199)
  try require(h.driver.frames.count == 1 && h.provider.frames.isEmpty, "Baseline cannot establish settled")
  try h.clock.advance(200)
  try require(h.driver.frames.count == 2, "Quiet must start a fresh final read")
  try h.clock.advance(210)
  try h.reply(1, token: "final", invalidated: ["baseline", "older"])
  try h.expectOutcome("settled", unavailable: false)
  let detail = try h.detail()
  try require(detail["snapshot_id"] as? String == "final", "Must retain the actual final snapshot token")
  try require(object(detail["sample"])["started_after_ms"] as? Int == 200, "Fresh sample must start after quiet")
  try require(object(detail["sample"])["completed_after_ms"] as? Int == 210, "Sample completion must reflect the read")
  try require(Set(detail["invalidated_snapshot_ids"] as? [String] ?? []) == ["older", "baseline"], "Withheld invalidations must aggregate")
  let content = try h.result()["content"] as? [[String: Any]] ?? []
  try require(content.contains { $0["type"] as? String == "image" }, "Screenshot content must remain at the reply root")
  try require(h.watch.cancelled, "Settled must detach observer")
  let slow = Harness()
  try slow.call(); slow.ready(); try slow.clock.advance(250)
  try require(slow.driver.frames.count == 1 && slow.provider.frames.isEmpty, "Quiet cannot overlap a second read with a slow baseline")
  try slow.reply(0, token: "slow-baseline")
  try require(slow.driver.frames.count == 2 && slow.provider.frames.isEmpty, "A baseline completing after quiet still requires a new final read")
  try slow.clock.advance(260); try slow.reply(1, token: "fresh-after-slow")
  try slow.expectOutcome("settled", unavailable: false)
  try require(object(try slow.detail()["sample"])["started_after_ms"] as? Int == 250, "A slow baseline cannot supply final start metadata")
}

private func dirtyFinal() throws {
  let h = Harness()
  try h.call(); h.ready(); try h.reply(0, token: "baseline")
  try h.clock.advance(200)
  try h.clock.advance(250); h.watch.send(.changed)
  try h.clock.advance(260); try h.reply(1, token: "dirty", invalidated: ["baseline"])
  try require(h.provider.frames.isEmpty, "An event during the final read invalidates settled")
  try h.clock.advance(449)
  try require(h.driver.frames.count == 2, "Dirty final needs a new quiet interval")
  try h.clock.advance(450)
  try require(h.driver.frames.count == 3, "New quiet interval must start another read")
  try h.clock.advance(460); try h.reply(2, token: "clean", invalidated: ["dirty"])
  try h.expectOutcome("settled", unavailable: false)
  try require(try h.detail()["snapshot_id"] as? String == "clean", "Dirty sample must never escape")
  try require(object(try h.detail()["sample"])["started_after_ms"] as? Int == 450, "Final freshness must use the new quiet interval")
}

private func attribution() throws {
  // The observer reports receipt before its blocking attribution queries; the final reply waits.
  let h = Harness()
  try h.call(); h.ready(); try h.reply(0, token: "baseline")
  try h.clock.advance(200)
  h.watch.send(.received)
  try h.clock.advance(210); try h.reply(1, token: "held")
  try require(h.provider.frames.isEmpty, "A final reply cannot settle while a received notification is unattributed")
  h.watch.send(.ignored)
  try h.expectOutcome("settled", unavailable: false)
  try require(try h.detail()["snapshot_id"] as? String == "held", "An ignored notification releases the held final sample")
  let changed = Harness()
  try changed.call(); changed.ready(); try changed.reply(0, token: "baseline")
  try changed.clock.advance(200)
  changed.watch.send(.received)
  try changed.clock.advance(210); try changed.reply(1, token: "dirty")
  changed.watch.send(.changed)
  try require(changed.provider.frames.isEmpty && changed.driver.frames.count == 2,
    "A target change resolved after the final reply discards it")
  try changed.clock.advance(410)
  try require(changed.driver.frames.count == 3, "The change needs a new quiet interval and read")
  try changed.clock.advance(420); try changed.reply(2, token: "clean")
  try changed.expectOutcome("settled", unavailable: false)
  try require(try changed.detail()["snapshot_id"] as? String == "clean", "The dirty sample never escapes")
}

private func deadline() throws {
  for phase in ["startup", "baseline", "final"] {
    let h = Harness()
    try h.call()
    if phase != "startup" { h.ready() }
    if phase == "final" { try h.reply(0, token: "baseline"); try h.clock.advance(200) }
    try h.clock.advance(1000)
    try h.expectOutcome("pending", unavailable: true)
    try require(try h.detail()["snapshot_id"] == nil, "Deadline must not reuse a baseline while final is in flight")
    try require(h.watch.cancelled, "Deadline must synchronously detach")
    let outputs = h.provider.frames.count
    h.watch.send(.ready(["late"])); h.watch.send(.changed)
    try h.clock.advance(5000)
    try require(h.provider.frames.count == outputs, "Late observer callbacks cannot produce results")
  }
  let h = Harness()
  try h.call("wait", "wait_for_window_settle", ["pid": 41, "window_id": 73, "quiet_ms": 50, "timeout_ms": 100])
  h.ready(); try h.reply(0, token: "latest")
  try h.clock.advance(50)
  try require(h.driver.frames.count == 1 && h.provider.frames.isEmpty, "An insufficient read budget must await the actual deadline")
  try h.clock.advance(100)
  try h.expectOutcome("pending", unavailable: false)
  try require(try h.detail()["snapshot_id"] as? String == "latest", "Completed post-subscription sample may accompany pending")
  // The sample's own content must not displace the summary: providers that drop or fold the
  // structured fields have only this line to tell a pending result from a settled one (#1585).
  let content = try h.result()["content"] as? [[String: Any]] ?? []
  try require((content.first?["text"] as? String)?.hasPrefix("Notification settle: pending (deadline).") == true,
    "A pending result with sample content still leads with its settle summary: \(content)")
  try require(content.contains { $0["type"] as? String == "image" }, "The sample's screenshot stays in the content")
}

private let metadataTools = ["health_report", "check_permissions", "get_guide", "list_apps", "list_windows"]

private func recovery(cancel: Bool) throws {
  let h = Harness()
  try h.call(); h.ready(); try h.reply(0, token: "baseline", invalidated: ["old"])
  try h.clock.advance(200)
  if cancel { try h.cancel(); try h.expectCode("cancelled") }
  else { try h.clock.advance(1000); try h.expectOutcome("pending", unavailable: true) }
  let nativeOutputs = h.provider.frames.count
  for (index, tool) in (metadataTools + ["click", "get_window_state", "wait_for_window_settle"]).enumerated() {
    try h.call("busy-\(index)", tool)
    try h.expectCode("busy", nativeOutputs + index)
  }
  try require(h.driver.frames.count == 2, "No tool may pass the outstanding actual-read drain barrier")
  let beforeDrain = h.provider.frames.count
  try h.reply(1, token: "late", invalidated: ["baseline"])
  try require(h.provider.frames.count == beforeDrain, "Actual late read reply must be discarded")
  for (index, tool) in metadataTools.enumerated() {
    let driverIndex = h.driver.frames.count
    try h.call("metadata-\(index)", tool)
    try require(h.driver.frames.count == driverIndex + 1, "Metadata \(tool) is allowed after drain")
    try h.reply(driverIndex)
  }
  let denied = h.provider.frames.count
  try h.call("action", "click"); try h.expectCode("fresh_observation_required", denied)
  try h.call("wrong-window", "get_window_state", ["pid": 41, "window_id": 74])
  try h.expectCode("fresh_observation_required", denied + 1)
  let readIndex = h.driver.frames.count
  try h.call("recover", "get_window_state", ["pid": 41, "window_id": 73, "since": "late",
    "include_accessibility_tree": false, "display_only": true, "full_output": true, "tree_format": "none"])
  let args = object(object(try dictionary(h.driver.frames[readIndex])["params"])["arguments"])
  try require(args["since"] == nil && args["include_accessibility_tree"] as? Bool == true,
    "Recovery must force a full same-target read without since")
  try require(args["display_only"] as? Bool == false && args["full_output"] as? Bool == false && args["tree_format"] as? String == "elements",
    "Recovery must return structured elements instead of a display-only or full-text tree")
  let recoveryOutput = h.provider.frames.count
  try h.reply(readIndex, code: "CannotComplete")
  try h.call("action-after-failed-recovery", "click")
  try h.expectCode("fresh_observation_required", recoveryOutput + 1)
  let retryIndex = h.driver.frames.count
  try h.call("recover-again", "get_window_state", ["pid": 41, "window_id": 73, "since": "baseline"])
  let successfulOutput = h.provider.frames.count
  try h.reply(retryIndex, token: "recovered", invalidated: ["late"])
  try require(Set(try h.detail(successfulOutput)["invalidated_snapshot_ids"] as? [String] ?? []) == ["old", "baseline", "late"],
    "Recovery must surface all invalidations, including the privately drained read")
  let actionIndex = h.driver.frames.count
  try h.call("action-after-recovery", "click")
  try require(h.driver.frames.count == actionIndex + 1, "Action must resume only after successful full recovery")
}

private func cancellation() throws {
  let h = Harness()
  try h.call(); try h.cancel(); try h.expectCode("cancelled")
  h.watch.send(.ready(["late"])); h.watch.send(.changed)
  try h.clock.advance(5000)
  try require(h.driver.frames.isEmpty && h.provider.frames.count == 1, "Cancelled observation cannot start reads or emit later results")
  let queued = Harness()
  try queued.call(); queued.ready(); try queued.reply(0); try queued.clock.advance(200)
  queued.provider.held = true
  try queued.reply(1, token: "undelivered", invalidated: ["queued-old"])
  try queued.cancel()
  queued.provider.flush()
  try require(queued.provider.frames.isEmpty, "Cancellation must invalidate a native result already queued for delivery")
  queued.provider.held = false
  // The provider never saw the sampled tokens, so the next action needs the same recovery fence.
  try queued.call("action", "click"); try queued.expectCode("fresh_observation_required")
  let readIndex = queued.driver.frames.count
  try queued.call("recover", "get_window_state", ["pid": 41, "window_id": 73])
  try queued.reply(readIndex, token: "recovered")
  try require(Set(try queued.detail(1)["invalidated_snapshot_ids"] as? [String] ?? []) == ["queued-old"],
    "Recovery must surface invalidations from the undelivered result")
  let actionIndex = queued.driver.frames.count
  try queued.call("action-after-recovery", "click")
  try require(queued.driver.frames.count == actionIndex + 1, "Action resumes after full recovery")
}

private func sessionBytes() throws {
  // Swift String equality treats these canonically equivalent sessions as one; the driver does not.
  let h = Harness()
  try h.call("wait", "wait_for_window_settle", ["pid": 41, "window_id": 73, "quiet_ms": 200,
    "timeout_ms": 1000, "session": "caf\u{e9}"])
  h.ready(); try h.reply(0, token: "baseline"); try h.clock.advance(200)
  try h.cancel(); try h.expectCode("cancelled")
  try h.reply(1, token: "late")
  let denied = h.provider.frames.count
  try h.call("other-session", "get_window_state", ["pid": 41, "window_id": 73, "session": "cafe\u{301}"])
  try h.expectCode("fresh_observation_required", denied)
  try h.call("action", "click"); try h.expectCode("fresh_observation_required", denied + 1)
  let readIndex = h.driver.frames.count
  try h.call("same-session", "get_window_state", ["pid": 41, "window_id": 73, "session": "caf\u{e9}"])
  try require(h.driver.frames.count == readIndex + 1, "The byte-identical session recovers")
}

private func busy() throws {
  for ready in [false, true] {
    let h = Harness()
    try h.call()
    if ready { h.ready() }
    let reads = h.driver.frames.count
    for (index, tool) in (metadataTools + ["get_window_state", "click", "wait_for_window_settle"]).enumerated() {
      try h.call("busy-\(index)", tool)
      try h.expectCode("busy", index)
    }
    try require(h.driver.frames.count == reads, "Every tool call must be busy while observer startup or a sample is pending")
    let control = Data(#"{"jsonrpc":"2.0","method":"notifications/progress","params":{"progress":1}}"#.utf8)
    try h.input(control)
    try require(h.driver.frames.last == control, "Control notifications must remain serviceable while busy")
    try h.input(Data(#"{"jsonrpc":"2.0","id":"list","method":"tools/list"}"#.utf8))
    try require(try dictionary(h.driver.frames.last ?? Data())["method"] as? String == "tools/list", "tools/list must remain serviceable while busy")
  }
  let ordinary = Harness()
  try ordinary.call("ordinary", "click")
  try ordinary.call(); try ordinary.expectCode("busy")
  try require(ordinary.watchCount == 0 && ordinary.driver.frames.count == 1, "Settle cannot overlap an outstanding ordinary tool call")
}

private func observerChecks() throws {
  for terminal in ["deadline", "cancel", "private"] {
    let h = Harness()
    h.watch.holdChecks = true
    try h.call(); h.ready()
    try require(h.driver.frames.isEmpty, "Observer recheck must complete before baseline dispatch")
    switch terminal {
    case "deadline": try h.clock.advance(1000); try h.expectOutcome("pending", unavailable: true)
    case "cancel": try h.cancel(); try h.expectCode("cancelled")
    default: h.session.interrupt()
    }
    let outputs = h.provider.frames.count
    h.watch.completeChecks(true)
    try h.clock.advance(5000)
    try require(h.driver.frames.isEmpty && h.provider.frames.count == outputs,
      "A late successful observer check cannot dispatch after \(terminal)")
  }
  let privateTarget = Harness()
  privateTarget.watch.allowed = false
  try privateTarget.call(); privateTarget.ready()
  try require(privateTarget.driver.frames.isEmpty, "A failed private-target recheck cannot dispatch baseline")
  try privateTarget.expectOutcome("unsupported", unavailable: true)
  let final = Harness()
  try final.call(); final.ready(); try final.reply(0)
  final.watch.holdChecks = true
  try final.clock.advance(200)
  try require(final.driver.frames.count == 1 && final.provider.frames.isEmpty, "Final sample must also await observer recheck")
  try final.clock.advance(1000)
  try final.expectOutcome("pending", unavailable: true)
  final.watch.completeChecks(true)
  try require(final.driver.frames.count == 1, "Late final recheck cannot dispatch beyond total deadline")
}

private func delayedCheck() throws {
  let h = Harness()
  try h.call(); h.ready(); try h.reply(0)
  h.watch.holdChecks = true
  try h.clock.advance(200)
  try require(h.driver.frames.count == 1, "Final read cannot start before observer check completes")
  try h.clock.advance(300)
  h.watch.completeChecks(true)
  try require(h.driver.frames.count == 2, "Successful observer recheck must dispatch within budget")
  let args = object(object(try dictionary(h.driver.frames[1])["params"])["arguments"])
  let timeout = args["timeout_ms"] as? Int
  try h.clock.advance(310); try h.reply(1, token: "after-check")
  try h.expectOutcome("settled", unavailable: false)
  let start = object(try h.detail()["sample"])["started_after_ms"] as? Int
  try require(timeout == 700 && start == 300,
    "Deferred check must leave timeout_ms=700, started_after_ms=300; got timeout_ms=\(String(describing: timeout)), started_after_ms=\(String(describing: start))")
}

private func interrupts() throws {
  let capture = Harness()
  try capture.call(); capture.ready()
  interruptNativeMcp(["op": "hide", "reason": "capture"], session: capture.session)
  try capture.reply(0); try capture.clock.advance(200); try capture.reply(1)
  try capture.expectOutcome("settled", unavailable: false)
  for reason in ["private", "ended", "human_input", "takeover", "screen_locked"] {
    let h = Harness()
    try h.call(); h.ready()
    let other = Harness()
    try other.call(); other.ready()
    interruptNativeMcp(["op": "hide", "reason": reason], session: h.session)
    try require(!other.watch.cancelled, "\(reason) must leave another session's native work running")
    try require(h.watch.cancelled, "\(reason) must detach synchronously at command receipt")
    try h.reply(0); h.watch.send(.changed); try h.clock.advance(5000)
    try h.call("after-interrupt", "click")
    try require(h.provider.frames.isEmpty && h.driver.frames.count == 1, "\(reason) must suppress late replies and future reads/actions")
    let queued = Harness()
    try queued.call(); queued.ready(); try queued.reply(0); try queued.clock.advance(200)
    queued.provider.held = true; try queued.reply(1)
    interruptNativeMcp(["op": "hide", "reason": reason], session: queued.session); queued.provider.flush()
    try require(queued.provider.frames.isEmpty, "\(reason) must drop native output already queued")
  }
}

private func sampleErrors() throws {
  for final in [false, true] {
    let h = Harness()
    try h.call(); h.ready()
    if final { try h.reply(0); try h.clock.advance(200) }
    try h.reply(final ? 1 : 0, code: "window_id_not_found")
    try h.expectOutcome("destroyed", unavailable: true)
    try require(try h.detail()["snapshot_id"] == nil, "Missing window must not reuse a snapshot")
  }
  for rpc in [false, true] {
    let h = Harness()
    try h.call(); h.ready(); try h.reply(0, code: "CannotComplete")
    try require(h.provider.frames.isEmpty, "Generic baseline failure must not imply destruction")
    try h.clock.advance(200)
    try h.reply(1, code: rpc ? nil : "CannotComplete", rpcCode: rpc ? -32001 : nil)
    try h.expectCode("sample_failed")
    if rpc { try require(try h.detail()["driver_code"] as? Int == -32001, "Numeric driver RPC code must remain numeric") }
    else { try require(try h.detail()["driver_code"] as? String == "CannotComplete", "Actual driver code must remain attached to sample_failed") }
  }
  let destroyed = Harness()
  try destroyed.call(); destroyed.ready(); destroyed.watch.send(.destroyed)
  try destroyed.expectOutcome("destroyed", unavailable: true)
  try require(destroyed.watch.cancelled, "Exact destruction must detach")
}

private func unsupported() throws {
  for reason in ["missing_notification_coverage", "private_target", "unknown_target"] {
    let h = Harness()
    try h.call(); h.watch.send(.unsupported(reason))
    try h.expectOutcome("unsupported", unavailable: true)
    try require(h.driver.frames.isEmpty && h.watch.cancelled, "Unsupported \(reason) must refuse before baseline")
    h.ready(); try h.clock.advance(5000)
    try require(h.driver.frames.isEmpty && h.provider.frames.count == 1, "Unsupported observer must remain terminal")
  }
  let degraded = Harness()
  try degraded.call(); degraded.ready(); try degraded.reply(0); try degraded.clock.advance(200)
  try degraded.reply(1, degraded: true)
  try degraded.expectOutcome("unsupported", unavailable: true)
}

private func admission() throws {
  for (manifest, bundle) in [
    ("{}", "si.goat.fixture"),
    (allowedManifest.replacingOccurrences(of: "version: 3", with: "version: 99"), "si.goat.fixture"),
    (allowedManifest.replacingOccurrences(of: "get_window_state", with: "health_report"), "si.goat.fixture"),
    (allowedManifest, "si.goat.other"),
    (allowedManifest, nil),
  ] as [(String, String?)] {
    let h = Harness(manifest: manifest, bundle: bundle)
    try h.call(); try h.expectCode("app_not_approved")
    try require(h.watchCount == 0 && h.driver.frames.isEmpty, "Manifest and exact bundle admission must precede observation")
  }
}

private func arguments() throws {
  let invalid: [[String: Any]] = [
    ["pid": true], ["pid": 0], ["pid": -1], ["pid": 2147483648], ["pid": 1.5],
    ["window_id": true], ["window_id": 0], ["window_id": -1], ["window_id": 4294967296 as UInt64],
    ["quiet_ms": true], ["quiet_ms": 49], ["quiet_ms": 2001],
    ["timeout_ms": true], ["timeout_ms": 99], ["timeout_ms": 30001],
    ["quiet_ms": 201, "timeout_ms": 200], ["session": ""], ["session": "   "],
    ["session": String(repeating: "a", count: 129)], ["since": "opaque"],
    ["noisy_ceiling_ms": true], ["noisy_ceiling_ms": 99], ["noisy_ceiling_ms": 30001], ["noisy_ceiling_ms": "600"],
    ["page_load_timeout_ms": true], ["page_load_timeout_ms": -1], ["page_load_timeout_ms": 30001],
  ]
  for changes in invalid {
    let h = Harness()
    let args: [String: Any] = ["pid": 41, "window_id": 73, "quiet_ms": 200, "timeout_ms": 1000]
    try h.call("wait", "wait_for_window_settle", args.merging(changes) { _, new in new })
    try h.expectCode("invalid_arguments")
    try require(h.watchCount == 0 && h.driver.frames.isEmpty, "Invalid native arguments must fail before observation: \(changes)")
  }
  for (quiet, timeout) in [(50, 100), (2000, 30000)] {
    let h = Harness()
    try h.call("bounds", "wait_for_window_settle", ["pid": 41, "window_id": 73, "quiet_ms": quiet, "timeout_ms": timeout])
    try require(h.watch.started && h.provider.frames.isEmpty, "Inclusive native bounds must be admitted")
  }
  let targetBounds = Harness()
  try targetBounds.call("target-bounds", "wait_for_window_settle", ["pid": Int32.max, "window_id": UInt32.max])
  try require(targetBounds.observedTarget?.0 == Int32.max && targetBounds.observedTarget?.1 == UInt32.max,
    "Inclusive PID/window bounds must reach the observer without truncation")
  for raw in ["{}", "[]", "null", #"{"pid":41,"window_id":73,"quiet_ms":1e400}"#,
              #"{"pid":41,"window_id":73,"session":"\ud800"}"#] {
    let h = Harness()
    let frame = Data((#"{"jsonrpc":"2.0","id":"invalid","method":"tools/call","params":{"name":"wait_for_window_settle","arguments":"# + raw + "}}").utf8)
    try h.input(frame); try h.expectCode("invalid_arguments")
    try require(h.watchCount == 0 && h.driver.frames.isEmpty, "Malformed native argument shapes cannot reach observation")
  }
  let defaults = Harness()
  try defaults.call("defaults", "wait_for_window_settle", ["pid": 41, "window_id": 73])
  defaults.ready(); try defaults.reply(0); try defaults.clock.advance(199)
  try require(defaults.driver.frames.count == 1, "Default quiet must last 200ms")
  try defaults.clock.advance(200); try defaults.reply(1)
  try defaults.expectOutcome("settled", unavailable: false)
  let defaultDeadline = Harness()
  try defaultDeadline.call("defaults", "wait_for_window_settle", ["pid": 41, "window_id": 73])
  defaultDeadline.ready(); try defaultDeadline.reply(0); try defaultDeadline.clock.advance(4999)
  try require(defaultDeadline.provider.frames.isEmpty, "Default deadline cannot expire before 5000ms")
  try defaultDeadline.clock.advance(5000); try defaultDeadline.expectOutcome("pending", unavailable: true)
}

private func noisyCeiling() throws {
  let h = Harness()
  try h.call("noisy", "wait_for_window_settle",
    ["pid": 41, "window_id": 73, "quiet_ms": 80, "timeout_ms": 1000, "noisy_ceiling_ms": 300])
  h.ready(); try h.reply(0)
  for at in stride(from: Int64(40), through: 320, by: 40) {
    try h.clock.advance(at); h.watch.send(.received); h.watch.send(at == 40 ? .resized : .changed)
  }
  try require(h.driver.frames.count == 1, "No final read before the ceiling")
  try h.clock.advance(340)
  try require(h.driver.frames.count == 2, "The ceiling must start the final read")
  try h.reply(1)
  try h.expectOutcome("settled", unavailable: false)
  let settle = object(try h.detail()["settle"])
  try require(settle["reason"] as? String == "noisy_ceiling" && settle["page_loading"] == nil, "Wrong ceiling reason: \(settle)")
  let next = h.driver.frames.count
  try h.call("after", "click")
  try require(h.driver.frames.count == next + 1, "A ceiling settle must not leave a recovery fence")

  let loading = Harness()
  loading.watch.loading = true
  try loading.call("loading", "wait_for_window_settle",
    ["pid": 41, "window_id": 73, "quiet_ms": 80, "timeout_ms": 1000, "page_load_timeout_ms": 1000])
  loading.ready(); try loading.reply(0); try loading.clock.advance(1000)
  try loading.expectOutcome("pending", unavailable: false)
  try require(object(try loading.detail()["settle"])["page_loading"] as? Bool == true, "A loading page must be reported")
}

/// Some windows only ever give a degraded tree. One exact read must be enough to act again.
private func degradedRecovery() throws {
  let h = Harness()
  try h.call(); h.ready(); try h.reply(0, degraded: true); try h.clock.advance(200)
  try h.reply(1, degraded: true)
  try h.expectOutcome("unsupported", unavailable: true)
  try h.call("early", "click"); try h.expectCode("fresh_observation_required", 1)
  let read = h.driver.frames.count
  try h.call("recover", "get_window_state", ["pid": 41, "window_id": 73])
  try h.reply(read, degraded: true)
  let action = h.driver.frames.count
  try h.call("late", "click")
  try require(h.driver.frames.count == action + 1, "A degraded exact read must clear the fence")
}

private func collisions() throws {
  let h = Harness()
  let original = #""goat-native-settle:\u0073ample:1""#
  let request = Data((#"{"jsonrpc":"2.0","id":"# + original + #", "method":"tools/call","params":{"name":"health_report","arguments":{}},"opaque":"\ud800","huge":1e400}"#).utf8)
  try h.input(request)
  guard let forwarded = McpObject(h.driver.frames[0]), let mapped = forwarded.raw("id") else {
    throw ContractFailure(description: "Missing remapped provider ID")
  }
  try require(mapped != Data(original.utf8), "Every colliding provider ID must be remapped")
  let mappedText = String(decoding: mapped, as: UTF8.self)
  let expectedRequest = Data(String(decoding: request, as: UTF8.self).replacingOccurrences(of: original, with: mappedText).utf8)
  try require(h.driver.frames[0] == expectedRequest, "ID remapping must preserve every byte outside the ID")
  let cancel = Data((#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"# + original + #", "reason":"fixture"},"opaque":"\ud800","huge":1e400}"#).utf8)
  try h.input(cancel)
  let expected = Data(String(decoding: cancel, as: UTF8.self).replacingOccurrences(of: original, with: mappedText).utf8)
  try require(h.driver.frames.count == 2 && h.driver.frames[1] == expected, "Translated cancellation must retain the full envelope and opaque fields")
  var response = Data(#"{"jsonrpc":"2.0","id":"#.utf8)
  response.append(mapped); response.append(Data(#", "result":{"opaque":"\ud800","huge":1e400}}"#.utf8))
  try h.driverReply(response)
  let restored = McpObject(h.provider.frames[0])
  try require(restored?.raw("id") == Data(original.utf8), "Driver reply must restore the exact raw original ID spelling")
  let expectedResponse = Data(String(decoding: response, as: UTF8.self).replacingOccurrences(of: mappedText, with: original).utf8)
  try require(h.provider.frames[0] == expectedResponse, "Remapped reply must retain every opaque result byte")
  let privateRead = Harness()
  try privateRead.call(); privateRead.ready()
  let actual = try dictionary(privateRead.driver.frames[0])["id"]
  guard let actual else { throw ContractFailure(description: "No internal sample ID") }
  try privateRead.input(mcpJSON(["jsonrpc": "2.0", "id": actual, "result": ["forged": true]]))
  try require(privateRead.driver.frames.count == 1, "Provider responses cannot address private sample IDs")
  try privateRead.cancel(actual)
  try require(privateRead.driver.frames.count == 1 && privateRead.provider.frames.isEmpty, "Forged internal cancellation must never reach driver or cancel an unrelated settle")
  try privateRead.reply(0); try privateRead.clock.advance(200); try privateRead.reply(1)
  try privateRead.expectOutcome("settled", unavailable: false)
}

private func opaqueTraffic() throws {
  let h = Harness()
  let request = Data(#"{ "jsonrpc":"2.0", "id":1e0,"method":"fixture/ordinary","params":{"unknown":"\ud800","overflow":1e400},"extra":1e400 }"#.utf8)
  try h.input(request)
  try require(h.driver.frames == [request], "Ordinary request must be forwarded byte-identically")
  let response = Data(#"{ "jsonrpc":"2.0", "id":1e0,"result":{"unknown":"\ud800","overflow":1e400},"extra":1e400 }"#.utf8)
  try h.driverReply(response)
  try require(h.provider.frames == [response], "Ordinary response must preserve opaque surrogate and overflow byte-identically")
  let numeric = Harness()
  try numeric.call(7)
  try numeric.cancel(7.0)
  try numeric.expectCode("cancelled")
  let unicode = Harness()
  let composed = Data(#"{"jsonrpc":"2.0","id":"\u00e9","method":"fixture/ordinary"}"#.utf8)
  let decomposed = Data(#"{"jsonrpc":"2.0","id":"e\u0301","method":"fixture/ordinary"}"#.utf8)
  try unicode.input(composed)
  try unicode.input(decomposed)
  try require(unicode.driver.frames == [composed, decomposed], "Canonically equivalent Unicode IDs are distinct JSON-RPC identities")
}

private func numericIdentity() throws {
  // 2^53 and 2^53 + 1 share one double; JSON-RPC treats them as different requests.
  let h = Harness()
  for id in ["9007199254740992", "9007199254740993"] {
    try h.input(Data((#"{"jsonrpc":"2.0","id":"# + id + #","method":"fixture/ordinary"}"#).utf8))
  }
  try require(h.driver.frames.count == 2, "Distinct large numeric IDs are both outstanding")
  for id in ["9007199254740993", "9007199254740992"] {
    try h.driverReply(Data((#"{"jsonrpc":"2.0","id":"# + id + #","result":{}}"#).utf8))
  }
  try require(h.provider.frames.map { McpObject($0)?.raw("id") } == [Data("9007199254740993".utf8), Data("9007199254740992".utf8)],
    "Each reply returns under its own exact ID")
  let wait = Harness()
  try wait.input(Data(#"{"jsonrpc":"2.0","id":9007199254740992,"method":"tools/call","params":{"name":"wait_for_window_settle","arguments":{"pid":41,"window_id":73}}}"#.utf8))
  try wait.input(Data(#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":9007199254740993}}"#.utf8))
  try require(wait.provider.frames.isEmpty, "Cancelling a neighbouring large ID leaves the settle running")
  try wait.input(Data(#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":9007199254740992}}"#.utf8))
  try wait.expectCode("cancelled")
  let spelled = Harness()
  try spelled.input(Data(#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"wait_for_window_settle","arguments":{"pid":41,"window_id":73}}}"#.utf8))
  try spelled.input(Data(#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":70e-1}}"#.utf8))
  try spelled.expectCode("cancelled")
}

private func discovery() throws -> [String: Any] {
  let h = Harness()
  let request = Data(#"{"jsonrpc":"2.0","id":"list","method":"tools/list","params":{}}"#.utf8)
  try h.input(request)
  try require(h.driver.frames == [request], "Original tools/list request must reach the same driver")
  let reply = Data(#"{"jsonrpc":"2.0","id":"list","result":{"tools":[{"name":"original_tool","inputSchema":{"type":"object","opaque":"\ud800","huge":1e400}}],"cursor":"kept"}}"#.utf8)
  try h.driverReply(reply)
  guard let list = McpObject(h.provider.frames[0])?.object("result"), let tools = list.raw("tools") else {
    throw ContractFailure(description: "Missing tools/list result")
  }
  let text = String(decoding: tools, as: UTF8.self)
  try require(text.contains(#"{"name":"original_tool","inputSchema":{"type":"object","opaque":"\ud800","huge":1e400}}"#), "Native discovery must retain the original opaque descriptor")
  try require(String(decoding: h.provider.frames[0], as: UTF8.self).contains(#""cursor":"kept""#), "Native discovery must retain original result metadata")
  let plain = Harness()
  try plain.input(request)
  try plain.driverReply(Data(#"{"jsonrpc":"2.0","id":"list","result":{"tools":[{"name":"original_tool","inputSchema":{"type":"object"}}]}}"#.utf8))
  return try plain.result()
}

private final class FakeRevision: AXRevisionSource {
  let id: String
  var count: UInt64 = 0
  var focus = 1
  var refuses = false
  var holds = false
  private(set) var stopped = false
  private(set) var started = false
  private(set) var probes = 0
  private var ended: (() -> Void)?
  private var waiting: [(AXRevisionProbe?) -> Void] = []
  init(_ id: String) { self.id = id }
  private var now: AXRevisionProbe? { refuses || stopped ? nil : AXRevisionProbe(count: count, focus: focus) }
  func start(ended: @escaping () -> Void) { started = true; self.ended = ended }
  func probe(window: UInt32, _ done: @escaping (AXRevisionProbe?) -> Void) {
    probes += 1
    if holds { waiting.append(done) } else { done(now) }
  }
  func release() { let all = waiting; waiting = []; for done in all { done(now) } }
  func stop() { stopped = true }
  func exit() { ended?() }
}

/// Lets a test stop a driver write halfway, with the pump and the timer on their own threads.
private final class GatedWriter: McpWriting {
  private let lock = NSLock()
  private var stored: [Data] = []
  var gate: DispatchSemaphore?
  let entered = DispatchSemaphore(value: 0)
  var frames: [Data] { lock.lock(); defer { lock.unlock() }; return stored }
  @discardableResult
  func write(_ frame: Data, live: () -> Bool) throws -> Bool {
    if let gate { entered.signal(); gate.wait() }
    guard live() else { return false }
    lock.lock(); stored.append(frame); lock.unlock()
    return true
  }
  func enqueue(_ frame: Data, live: @escaping () -> Bool, done: @escaping (Bool) -> Void) {
    done((try? write(frame, live: live)) == true)
  }
  func closeNative() {}
}

private final class DeltaHarness {
  let clock = ManualClock()
  let driver: McpWriting
  let provider = FakeWriter()
  var sources: [FakeRevision] = []
  var watches: [FakeWatch] = []
  var manifestText: String? = allowedManifest
  var bundle: String? = "si.goat.fixture"
  var admits = true
  var failures: [String] = []
  private var serial = 0
  var session: McpNativeSession!
  init(driver: McpWriting = FakeWriter()) {
    self.driver = driver
    session = McpNativeSession(driver: driver, provider: provider, manifest: NativeManifest(text: allowedManifest),
      readManifest: { [unowned self] in manifestText.flatMap { NativeManifest(text: $0) } },
      runtime: SettleRuntime(
        now: { [clock] in clock.now },
        schedule: { [clock] at, action in clock.schedule(at, action) },
        bundleID: { [unowned self] _ in bundle },
        watch: { [unowned self] _, _, _ in
          let watch = FakeWatch()
          watches.append(watch)
          return watch
        },
        revisions: { [unowned self] _ in
          let source = FakeRevision("obs\(sources.count + 1)")
          sources.append(source)
          return source
        }), fail: { [unowned self] code, message in failures.append("\(code): \(message)") })
  }
  var source: FakeRevision { sources[sources.count - 1] }
  var sent: [Data] { (driver as? FakeWriter)?.frames ?? (driver as! GatedWriter).frames }
  func input(_ frame: Data) throws {
    try validateMcpObjectSyntax(frame)
    try session.fromProvider(frame)
    try require(failures.isEmpty, "Transport failed: \(failures)")
  }
  func call(_ id: String, _ tool: String, _ args: [String: Any]) throws {
    try input(mcpJSON(["jsonrpc": "2.0", "id": id, "method": "tools/call", "params": ["name": tool, "arguments": args]]))
  }
  func readArgs(_ revision: String?, since: String? = nil, window: Int = 73, pid: Int = 41, extra: [String: Any] = [:]) -> [String: Any] {
    var args: [String: Any] = ["pid": pid, "window_id": window, "include_accessibility_tree": true,
      "include_screenshot": false, "session": "s"]
    if let revision { args["if_ax_revision"] = revision }
    if let since { args["since"] = since }
    return args.merging(extra) { $1 }
  }
  @discardableResult
  func read(_ revision: String?, since: String? = nil, window: Int = 73, pid: Int = 41, extra: [String: Any] = [:]) throws -> String {
    serial += 1
    try call("r\(serial)", "get_window_state", readArgs(revision, since: since, window: window, pid: pid, extra: extra))
    return "r\(serial)"
  }
  func reply(_ id: String, snapshot: String, window: Int = 73, pid: Int = 41, extra: [String: Any] = [:]) throws {
    let state: [String: Any] = ["snapshot_id": snapshot, "pid": pid, "window_id": window].merging(extra) { $1 }
    let frame = try mcpJSON(["jsonrpc": "2.0", "id": id, "result": ["structuredContent": state, "content": []]])
    try validateMcpObjectSyntax(frame)
    try session.fromDriver(frame)
    try require(failures.isEmpty, "Transport failed: \(failures)")
  }
  func detail(_ id: String) throws -> [String: Any]? {
    for frame in provider.frames {
      let value = try dictionary(frame)
      if value["id"] as? String == id { return object(object(value["result"])["structuredContent"]) }
    }
    return nil
  }
  func admit() { for watch in watches where watch.started { watch.send(.ready([])) } }
  /// A first read starts the observer and the window's check. A second one gives the base.
  func based(window: Int = 73, pid: Int = 41, snapshot: String = "snap") throws -> String {
    let first = try read("none", window: window, pid: pid)
    if admits { admit() }
    try reply(first, snapshot: snapshot + "-0", window: window, pid: pid)
    let second = try read("none", window: window, pid: pid)
    try reply(second, snapshot: snapshot, window: window, pid: pid)
    guard let revision = try detail(second)?["ax_revision"] as? String else {
      throw ContractFailure(description: "A quiet whole read must carry a revision")
    }
    return revision
  }
  /// True when the read was answered without the driver.
  func isFast(_ revision: String, since: String = "snap", window: Int = 73, pid: Int = 41, extra: [String: Any] = [:]) throws -> Bool {
    let before = sent.count
    let id = try read(revision, since: since, window: window, pid: pid, extra: extra)
    let answered = try detail(id)?["ax_unchanged"] != nil
    try require(answered == (sent.count == before), "A read is answered once: by the helper or by the driver")
    if !answered { try reply(id, snapshot: "snap-late", window: window, pid: pid) }
    return answered
  }
}

private func deltaFast() throws {
  let h = DeltaHarness()
  let first = try h.read("none")
  let sent = object(object(try dictionary(h.sent[0])["params"])["arguments"])
  try require(sent["if_ax_revision"] == nil && sent["session"] as? String == "s", "The driver never sees the parameter")
  try require(h.source.started && h.watches.count == 1, "The first read starts one observer and one window check")
  try h.reply(first, snapshot: "early")
  try require(try h.detail(first)?["ax_revision"] == nil, "No revision before the window's privacy check passed")
  h.admit()
  try require(h.watches[0].cancelled, "The window check ends once it has answered")
  let second = try h.read("none")
  try h.clock.advance(100)
  try h.reply(second, snapshot: "snap")
  let revision = try h.detail(second)?["ax_revision"] as? String ?? ""
  try require(revision == "obs1.0", "The revision names the observer and its count, got \(revision)")
  try h.clock.advance(400)
  let third = try h.read(revision, since: "snap")
  try require(h.sent.count == 2, "An unchanged read must not reach the driver")
  let detail = try h.detail(third) ?? [:]
  let basis = object(detail["ax_unchanged"])
  try require(detail["since_status"] as? String == "no_change" && detail["snapshot_id"] as? String == "snap"
    && detail["ax_revision"] as? String == revision && detail["elements"] == nil, "Unexpected fast answer \(detail)")
  try require(basis["basis"] as? String == "notifications" && basis["tree_age_ms"] as? Int == 400,
    "The answer names its basis and counts age from when the tree read was sent: \(basis)")
  try require(try h.isFast(revision), "A fast answer keeps the base")
  try h.clock.advance(1_000)
  try require(try h.isFast(revision), "1,000 ms is still inside the limit")
  let late = DeltaHarness()
  let old = try late.based()
  try late.clock.advance(700)
  try require(try late.isFast(old), "Inside the limit")
  try late.clock.advance(1_001)
  try require(try !late.isFast(old), "A fast answer never renews the age")
}

private func deltaRefusals() throws {
  func expectForward(_ why: String, _ change: (DeltaHarness) throws -> Void, extra: [String: Any] = [:]) throws {
    let h = DeltaHarness()
    let revision = try h.based()
    try change(h)
    try require(try !h.isFast(revision, extra: extra), why + " must reach the driver")
  }
  try expectForward("A notification") { $0.source.count += 1 }
  try expectForward("A moved focus") { $0.source.focus = 2 }
  try expectForward("A probe in doubt") { $0.source.refuses = true }
  try expectForward("Another session", { _ in }, extra: ["session": "other"])
  try expectForward("A query", { _ in }, extra: ["query": "Save"])
  try expectForward("A screenshot", { _ in }, extra: ["include_screenshot": true])
  try expectForward("A removed app") { $0.manifestText = allowedManifest.replacingOccurrences(of: "si.goat.fixture", with: "si.goat.other") }
  try expectForward("An unreadable manifest") { $0.manifestText = nil }
  try expectForward("A process with another identity") { $0.bundle = "si.goat.other" }
  try expectForward("Input") { h in
    try h.call("click", "click", ["pid": 41]); try h.reply("click", snapshot: "x")
  }
  try expectForward("An unknown tool") { h in try h.call("odd", "brand_new_tool", [:]) }
  try expectForward("An input notification") { h in
    try h.input(mcpJSON(["jsonrpc": "2.0", "method": "tools/call", "params": ["name": "click", "arguments": [:]]]))
  }
  try expectForward("A read without the parameter") { h in
    let id = try h.read(nil); try h.reply(id, snapshot: "other")
  }
  try expectForward("A retired snapshot") { h in
    let id = try h.read(nil, window: 74); try h.reply(id, snapshot: "w74", window: 74, extra: ["invalidated_snapshot_ids": ["snap"]])
  }
  try expectForward("A settle wait") { h in
    try h.call("settle", "wait_for_window_settle", ["pid": 41, "window_id": 73, "quiet_ms": 200, "timeout_ms": 1000])
    h.watches.last?.send(.unsupported("fixture"))
    try require(object(try h.detail("settle")?["settle"])["outcome"] as? String == "unsupported", "The settle wait must really run")
  }
  let h = DeltaHarness()
  let revision = try h.based()
  try h.call("apps", "list_apps", [:])
  try require(try h.isFast(revision), "Listing apps changes nothing")
  try require(try !h.isFast(revision, since: "older"), "Another snapshot must reach the driver")
  try require(try !h.isFast("obs9.0"), "A revision of another observer must reach the driver")
  // Removed app at first contact: no observer at all.
  let denied = DeltaHarness()
  denied.manifestText = nil
  let id = try denied.read("none")
  try require(denied.sources.isEmpty && denied.sent.count == 1, "An app outside the manifest is never observed")
  try denied.reply(id, snapshot: "snap")
  try require(try denied.detail(id)?["ax_revision"] == nil, "No revision without an observer")
  // A refused privacy check is retried later, and never yields a base before it passes.
  let private_ = DeltaHarness()
  let first = try private_.read("none")
  private_.watches[0].send(.unsupported("private_or_unknown_focus"))
  try private_.reply(first, snapshot: "a")
  let again = try private_.read("none")
  try private_.reply(again, snapshot: "b")
  try require(try private_.detail(again)?["ax_revision"] == nil && private_.watches.count == 1, "A refused window gets no revision")
  try private_.clock.advance(5_000)
  try private_.read("none")
  try require(private_.watches.count == 2, "The check runs again after a while")
}

private func deltaOverlap() throws {
  // A change or an input during a driver read: the tree may be from before it.
  let changed = DeltaHarness()
  _ = try changed.based()
  let during = try changed.read("none")
  changed.source.count += 1
  try changed.reply(during, snapshot: "snap")
  let stale = try changed.detail(during)?["ax_revision"] as? String ?? ""
  try require(stale == "obs1.0", "The revision is the one from before the read was sent, got \(stale)")
  try require(try !changed.isFast(stale), "A notification during the read makes the next check miss")
  let input = DeltaHarness()
  _ = try input.based()
  let read = try input.read("none")
  try input.call("click", "click", ["pid": 41])
  try input.reply(read, snapshot: "snap")
  try require(try input.detail(read)?["ax_revision"] == nil, "Input during a read denies it a revision")
  let before = DeltaHarness()
  let revision = try before.based()
  try before.call("click", "click", ["pid": 41])
  let after = try before.read(revision, since: "snap")
  try before.reply("click", snapshot: "x")
  try before.reply(after, snapshot: "snap")
  try require(try before.detail(after)?["ax_revision"] == nil, "A read sent while input is pending gets no revision")
  let two = DeltaHarness()
  let base = try two.based()
  let a = try two.read(nil)
  let b = try two.read(base, since: "snap")
  try require(try two.detail(b) == nil, "No fast answer while another read is outstanding")
  try two.reply(a, snapshot: "a"); try two.reply(b, snapshot: "b")
  try require(try two.detail(a)?["ax_revision"] == nil && two.detail(b)?["ax_revision"] == nil, "Overlapping reads give no base")
  // Partial, degraded and failed answers are no base.
  for extra in [["truncated": true], ["degraded": true], ["degraded_reason": "warmup"], ["window_id": 99]] as [[String: Any]] {
    let h = DeltaHarness()
    _ = try h.based()
    let id = try h.read("none")
    try h.reply(id, snapshot: "snap", extra: extra)
    try require(try h.detail(id)?["ax_revision"] == nil, "\(extra) is no base")
    try require(try !h.isFast("obs1.0"), "\(extra) clears the base before it")
  }
}

private func deltaSilent() throws {
  let h = DeltaHarness()
  let revision = try h.based()
  try h.clock.advance(1_500)
  let id = try h.read(revision, since: "snap")
  try h.reply(id, snapshot: "next", extra: ["since_status": "diff"])
  let next = try h.detail(id)?["ax_revision"] as? String ?? ""
  try require(!next.isEmpty, "The read itself is still good")
  try require(try !h.isFast(next, since: "next"), "A window that changed without a notification is always read")
}

private func deltaWindows() throws {
  let h = DeltaHarness()
  let one = try h.based(window: 73, snapshot: "snap")
  let two = try h.based(window: 74, snapshot: "other")
  try require(h.sources.count == 1 && h.watches.count == 2, "One observer per process, one privacy check per window")
  try require(try h.isFast(one) && h.isFast(two, since: "other", window: 74), "Both windows keep a base")
  h.source.count += 1
  try require(try !h.isFast(one) && !h.isFast(two, since: "other", window: 74), "A change in the app makes both miss")
  // The least recently used observer makes room for a fifth process.
  let many = DeltaHarness()
  for pid in 41...45 { try many.clock.advance(Int64(pid)); try many.read("none", pid: pid) }
  try require(many.sources.count == 5 && many.sources[0].stopped && !many.sources[1].stopped, "At most four observers live")
}

private func deltaHeld() throws {
  // The timer forwards a slow probe once; its late answer changes nothing.
  let slow = DeltaHarness()
  let revision = try slow.based()
  slow.source.holds = true
  let id = try slow.read(revision, since: "snap")
  try slow.clock.advance(7)
  try require(slow.sent.count == 2, "The read waits for its probe")
  try slow.clock.advance(8)
  try require(slow.sent.count == 3, "After 8 ms the driver reads")
  slow.source.release()
  try require(slow.sent.count == 3 && slow.provider.frames.count == 2, "A late probe is ignored")
  try slow.reply(id, snapshot: "snap")
  try require(try slow.detail(id)?["ax_revision"] == nil, "A read without a probe gets no revision")
  // Approval that ends while the probe is out is noticed before the answer.
  for change in ["app removed", "file unreadable", "identity changed"] {
    let h = DeltaHarness()
    let known = try h.based()
    h.source.holds = true
    try h.read(known, since: "snap")
    switch change {
    case "app removed": h.manifestText = allowedManifest.replacingOccurrences(of: "si.goat.fixture", with: "si.goat.other")
    case "file unreadable": h.manifestText = nil
    default: h.bundle = "si.goat.other"
    }
    h.source.release()
    try require(h.sent.count == 3 && h.provider.frames.count == 2, "\(change) during the probe must reach the driver")
  }
  // Any later frame sends the held read first.
  let next = DeltaHarness()
  let known = try next.based()
  next.source.holds = true
  let held = try next.read(known, since: "snap")
  try next.call("click", "click", ["pid": 41])
  let ids = try next.sent.suffix(2).map { try dictionary($0)["id"] as? String }
  try require(ids == [held, "click"], "The held read goes first, got \(ids)")
  next.source.release()
  try require(next.sent.count == 4 && next.provider.frames.count == 2, "The held read is resolved once")
  let cancel = DeltaHarness()
  let base = try cancel.based()
  cancel.source.holds = true
  let gone = try cancel.read(base, since: "snap")
  try cancel.input(mcpJSON(["jsonrpc": "2.0", "method": "notifications/cancelled", "params": ["requestId": gone]]))
  try require(try dictionary(cancel.sent[2])["id"] as? String == gone
    && dictionary(cancel.sent[3])["method"] as? String == "notifications/cancelled", "A cancellation follows its read")
  // Settle starts only after the held read left, and is then busy.
  let settle = DeltaHarness()
  let s = try settle.based()
  settle.source.holds = true
  try settle.read(s, since: "snap")
  try settle.call("settle", "wait_for_window_settle", ["pid": 41, "window_id": 73])
  try require(try settle.detail("settle")?["code"] as? String == "busy", "A held read counts as outstanding")
}

private func deltaOrder() throws {
  // The timer's write is stopped halfway. A click arriving then must not overtake it.
  let writer = GatedWriter()
  let h = DeltaHarness(driver: writer)
  let revision = try h.based()
  h.source.holds = true
  let held = try h.read(revision, since: "snap")
  let gate = DispatchSemaphore(value: 0)
  writer.gate = gate
  let timer = DispatchGroup(), pump = DispatchGroup()
  DispatchQueue.global().async(group: timer) { try? h.clock.advance(8) }
  try require(writer.entered.wait(timeout: .now() + 5) == .success, "The timer writes the held read")
  DispatchQueue.global().async(group: pump) { try? h.call("click", "click", ["pid": 41]) }
  try require(pump.wait(timeout: .now() + 0.2) == .timedOut, "The pump waits for that write")
  try require(writer.frames.count == 2, "Nothing overtakes the held read")
  gate.signal(); gate.signal()
  try require(timer.wait(timeout: .now() + 5) == .success && pump.wait(timeout: .now() + 5) == .success, "Both writes finish")
  let ids = try writer.frames.suffix(2).map { try dictionary($0)["id"] as? String }
  try require(ids == [held, "click"], "The read reaches the driver before the click, got \(ids)")
  // End of input during such a write waits for it as well.
  let eofWriter = GatedWriter()
  let eof = DeltaHarness(driver: eofWriter)
  let base = try eof.based()
  eof.source.holds = true
  let last = try eof.read(base, since: "snap")
  let hold = DispatchSemaphore(value: 0)
  eofWriter.gate = hold
  let writing = DispatchGroup(), closing = DispatchGroup()
  DispatchQueue.global().async(group: writing) { try? eof.clock.advance(8) }
  try require(eofWriter.entered.wait(timeout: .now() + 5) == .success, "The timer writes the held read")
  DispatchQueue.global().async(group: closing) { eof.session.finishInput() }
  try require(closing.wait(timeout: .now() + 0.2) == .timedOut, "End of input waits for that write")
  hold.signal()
  try require(closing.wait(timeout: .now() + 5) == .success && writing.wait(timeout: .now() + 5) == .success, "End of input completes")
  try require(try dictionary(eofWriter.frames.last!)["id"] as? String == last, "The read being written is not lost")
}

private func deltaTeardown() throws {
  func held() throws -> (DeltaHarness, String) {
    let h = DeltaHarness()
    let revision = try h.based()
    h.source.holds = true
    return (h, try h.read(revision, since: "snap"))
  }
  let (eof, id) = try held()
  eof.session.finishInput()
  try require(try dictionary(eof.sent.last!)["id"] as? String == id, "End of input sends the held read")
  try require(eof.source.stopped, "End of input stops the observer")
  for end in ["interrupt", "driver exit"] {
    let (h, _) = try held()
    if end == "interrupt" { h.session.interrupt() } else { h.session.endInput() }
    let count = h.sent.count
    h.source.release()
    try h.clock.advance(60_000)
    try require(count == 2 && h.sent.count == 2 && h.provider.frames.count == 2, "\(end) drops the held read")
    try require(h.source.stopped, "\(end) stops the observer")
  }
  let idle = DeltaHarness()
  let revision = try idle.based()
  try idle.clock.advance(20_000)
  try idle.read(revision, since: "snap")
  try idle.clock.advance(49_999)
  try require(!idle.source.stopped, "A delta read keeps the observer for another 30 s")
  try idle.clock.advance(50_000)
  try require(idle.source.stopped, "An idle observer is stopped")
  let exit = DeltaHarness()
  let last = try exit.based()
  exit.source.exit()
  try require(exit.source.stopped, "Process exit detaches the observer")
  try require(try !exit.isFast(last) && exit.sources.count == 2, "The next read starts a new observer and reaches the driver")
  let pending = DeltaHarness()
  try pending.read("none")
  pending.session.endInput()
  try require(pending.watches[0].cancelled, "An unfinished window check is cancelled")
}

private func deltaDiscovery() throws -> [String: Any] {
  let h = DeltaHarness()
  let request = Data(#"{"jsonrpc":"2.0","id":"list","method":"tools/list"}"#.utf8)
  try h.input(request)
  try h.session.fromDriver(Data(#"{"jsonrpc":"2.0","id":"list","result":{"tools":[{"name":"a","x":"\ud800"},{"name":"get_window_state","inputSchema":{"type":"object","properties":{"pid":{"type":"integer"},"since":{"type":"string"},"huge":1e400}}}]}}"#.utf8))
  let text = String(decoding: h.provider.frames[0], as: UTF8.self)
  try require(text.contains(#""properties":{"if_ax_revision":{"type":"string","minLength":1,"maxLength":64},"pid""#), "The parameter is listed: \(text)")
  try require(text.contains(#"{"name":"a","x":"\ud800"}"#) && text.contains("1e400"), "Every other byte is kept")
  let old = DeltaHarness()
  try old.input(request)
  try old.session.fromDriver(Data(#"{"jsonrpc":"2.0","id":"list","result":{"tools":[{"name":"get_window_state","inputSchema":{"properties":{"pid":{}}}}]}}"#.utf8))
  try require(!String(decoding: old.provider.frames[0], as: UTF8.self).contains("if_ax_revision"), "A driver without since gets no parameter")
  return ["listed": true]
}

@main
private struct McpNativeFixture {
  static func main() {
    let name = CommandLine.arguments.dropFirst().first ?? ""
    do {
      var output: [String: Any] = ["ok": true, "case": name]
      switch name {
      case "fresh": try fresh()
      case "dirty-final": try dirtyFinal()
      case "attribution": try attribution()
      case "deadline": try deadline()
      case "deadline-recovery": try recovery(cancel: false)
      case "cancel-recovery": try recovery(cancel: true)
      case "cancellation": try cancellation()
      case "session-bytes": try sessionBytes()
      case "busy": try busy()
      case "observer-checks": try observerChecks()
      case "delayed-check": try delayedCheck()
      case "interrupts": try interrupts()
      case "sample-errors": try sampleErrors()
      case "unsupported": try unsupported()
      case "admission": try admission()
      case "arguments": try arguments()
      case "noisy-ceiling": try noisyCeiling()
      case "degraded-recovery": try degradedRecovery()
      case "collisions": try collisions()
      case "opaque": try opaqueTraffic()
      case "numeric-identity": try numericIdentity()
      case "discovery": output["result"] = try discovery()
      case "delta-fast": try deltaFast()
      case "delta-refusals": try deltaRefusals()
      case "delta-overlap": try deltaOverlap()
      case "delta-silent": try deltaSilent()
      case "delta-windows": try deltaWindows()
      case "delta-held": try deltaHeld()
      case "delta-order": try deltaOrder()
      case "delta-teardown": try deltaTeardown()
      case "delta-discovery": output["result"] = try deltaDiscovery()
      default: throw ContractFailure(description: "Unknown fixture case \(name)")
      }
      FileHandle.standardOutput.write(try mcpJSON(output)); FileHandle.standardOutput.write(Data([10]))
    } catch {
      FileHandle.standardError.write(Data("\(name): \(error)\n".utf8))
      exit(1)
    }
  }
}
