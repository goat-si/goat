import AppKit
import CoreFoundation
import Foundation

struct SettleRuntime {
  let now: () -> Int64
  let schedule: (Int64, @escaping () -> Void) -> (() -> Void)
  let bundleID: (Int32) -> String?
  let watch: (Int32, UInt32, @escaping () -> Bool) -> SettleWatch
  let readStructuredText: (Int32) -> [String: Any]
  let listMenubarShortcuts: (Int32) -> [String: Any]
  /// A new persistent observer for a process, or nil where there is none.
  let revisions: (Int32) -> AXRevisionSource?

  init(
    now: @escaping () -> Int64,
    schedule: @escaping (Int64, @escaping () -> Void) -> (() -> Void),
    bundleID: @escaping (Int32) -> String?,
    watch: @escaping (Int32, UInt32, @escaping () -> Bool) -> SettleWatch,
    readStructuredText: @escaping (Int32) -> [String: Any] = { _ in
      nativeToolFailure("unsupported", "Structured text read is not wired in this runtime.")
    },
    listMenubarShortcuts: @escaping (Int32) -> [String: Any] = { _ in
      nativeToolFailure("unsupported", "Menubar shortcuts listing is not wired in this runtime.")
    },
    revisions: @escaping (Int32) -> AXRevisionSource? = { _ in nil }
  ) {
    self.now = now
    self.schedule = schedule
    self.bundleID = bundleID
    self.watch = watch
    self.readStructuredText = readStructuredText
    self.listMenubarShortcuts = listMenubarShortcuts
    self.revisions = revisions
  }

  static let live = SettleRuntime(
    now: { Int64(DispatchTime.now().uptimeNanoseconds / 1_000_000) },
    schedule: { at, action in
      let timer = DispatchSource.makeTimerSource(queue: .global(qos: .userInitiated))
      let remaining = max(0, at - Int64(DispatchTime.now().uptimeNanoseconds / 1_000_000))
      timer.schedule(deadline: .now() + .milliseconds(Int(remaining)))
      timer.setEventHandler(handler: action)
      timer.resume()
      return { timer.cancel() }
    },
    bundleID: { NSRunningApplication(processIdentifier: $0)?.bundleIdentifier },
    watch: makeWindowSettleWatch,
    readStructuredText: { pid in
      switch AXStructuredTextReader.readFocused(pid: pid) {
      case .success(let res):
        var structured = res.toDictionary()
        structured["pid"] = Int(pid)
        return [
          "content": [["type": "text", "text": res.text]],
          "structuredContent": structured,
        ]
      case .failure(let err):
        return nativeToolFailure(err.rawValue, "Structured text read refused (\(err.rawValue)).")
      }
    },
    listMenubarShortcuts: { pid in
      switch AXMenubarShortcuts.list(pid: pid) {
      case .success(let items):
        let rows = items.map { $0.toDictionary() }
        return [
          "content": [["type": "text", "text": "Listed \(items.count) menubar shortcuts."]],
          "structuredContent": ["pid": Int(pid), "items": rows, "count": items.count],
        ]
      case .failure(let err):
        return nativeToolFailure(err.rawValue, "Menubar shortcuts read refused (\(err.rawValue)).")
      }
    },
    revisions: makeAXRevisionSource)
}

private struct McpIdentity {
  let raw: Data
  let key: String
  let text: String?
  init(_ raw: Data) {
    self.raw = raw
    let value = try? JSONSerialization.jsonObject(with: raw, options: [.fragmentsAllowed])
    text = value as? String
    // Swift keys normalize Unicode equality; JSON-RPC identities preserve scalar sequences.
    if let text { key = "s:" + Data(text.utf8).base64EncodedString() }
    else if let number = Self.numberKey(raw) { key = number }
    else if value is NSNull { key = "null" }
    else { key = "opaque:" + raw.base64EncodedString() }
  }

  /// A double merges integers above 2^53, so numbers key by their exact decimal value read from
  /// the JSON text: 7, 7.0 and 70e-1 match, 9007199254740992 and 9007199254740993 do not.
  private static func numberKey(_ raw: Data) -> String? {
    let bytes = Array(raw.drop { [0x20, 0x09, 0x0a, 0x0d].contains($0) }
      .reversed().drop { [0x20, 0x09, 0x0a, 0x0d].contains($0) }.reversed())
    var index = 0
    let negative = bytes.first == 0x2d
    if negative { index += 1 }
    func digits() -> [UInt8] {
      let start = index
      while index < bytes.count, (0x30...0x39).contains(bytes[index]) { index += 1 }
      return Array(bytes[start..<index])
    }
    let whole = digits()
    guard !whole.isEmpty, whole.count == 1 || whole[0] != 0x30 else { return nil }
    var fraction: [UInt8] = []
    if index < bytes.count, bytes[index] == 0x2e {
      index += 1
      fraction = digits()
      guard !fraction.isEmpty else { return nil }
    }
    var exponent = 0
    if index < bytes.count, bytes[index] == 0x65 || bytes[index] == 0x45 {
      index += 1
      var sign = 1
      if index < bytes.count, bytes[index] == 0x2b || bytes[index] == 0x2d {
        if bytes[index] == 0x2d { sign = -1 }
        index += 1
      }
      let written = digits()
      // Longer exponents stay opaque: still exact identities, only without spelling equivalence.
      guard !written.isEmpty, written.count <= 9, let value = Int(String(decoding: written, as: UTF8.self))
      else { return nil }
      exponent = sign * value
    }
    guard index == bytes.count else { return nil }
    var significant = Array((whole + fraction).drop { $0 == 0x30 })
    guard !significant.isEmpty else { return "n:0" }
    exponent -= fraction.count
    while significant.last == 0x30 { significant.removeLast(); exponent += 1 }
    return "n:" + (negative ? "-" : "") + String(decoding: significant, as: UTF8.self) + "e" + String(exponent)
  }
}

private final class SettleOperation {
  let id: McpIdentity
  let request: SettleRequest
  let started: Int64
  let app: String
  let observation = McpGeneration()
  let delivery = McpGeneration()
  var state: WindowSettleState
  var watch: SettleWatch?
  var quiet: (() -> Void)?
  var deadline: (() -> Void)?
  var sampleID: String?
  var driverCode: Any?
  var didRead = false
  var checkingSample = false
  init(id: McpIdentity, request: SettleRequest, app: String, now: Int64) {
    self.id = id; self.request = request; self.app = app; started = now
    state = WindowSettleState(request: request, now: now)
  }
}

private struct NativePending {
  let original: McpIdentity
  let forwarded: Data
  // Routing flags only: retained method or tool strings would escape the ID byte budget.
  let catalog: Bool
  let toolCall: Bool
  let recovery: Bool
  let input: Bool
  let read: Bool
  let target: DeltaWindow?
  let candidate: DeltaCandidate?
}

/// A read waiting, for a few milliseconds, for the observer thread to say what it saw.
private struct HeldRead {
  let serial: UInt64
  let id: McpIdentity
  let frame: Data
  let request: DeltaRequest
  let source: AXRevisionSource
  var cancel: (() -> Void)?
}

/// One native tool shares the existing child and authority; it never opens another driver.
/// State locks are never held across pipe writes or AX setup, so interruption stays local.
final class McpNativeSession {
  private typealias Action = () throws -> Void
  private let lock = NSRecursiveLock()
  private let generation = McpGeneration()
  private let driverOutput = McpGeneration()
  private let driver: any McpWriting
  private let provider: any McpWriting
  private let manifest: NativeManifest?
  private let readManifest: (() -> NativeManifest?)?
  private let flags: McpModeFlags
  private let runtime: SettleRuntime
  private let fail: (Int32, String) -> Void
  private var serial: UInt64 = 0
  private var pending: [String: NativePending] = [:]
  private var pendingBytes = 0
  private var samples: [String: SettleOperation] = [:]
  private var active: SettleOperation?
  private var deliveries: [String: McpGeneration] = [:]
  private var recovery: SettleRequest?
  private var invalidated = Set<String>()
  // A queued result that carries sampled tokens; losing it before delivery needs recovery.
  private var undelivered: [String: (request: SettleRequest, invalidated: Set<String>)] = [:]
  private let namespace = "goat-native-settle:"
  private static let metadataTools: Set<String> = [
    "health_report", "check_permissions", "get_guide", "list_apps", "list_windows"]
  private var delta = DeltaReads()
  private var held: HeldRead?
  private var cancelIdle: (() -> Void)?
  /// A held read on its way to the driver. No later frame may overtake it.
  private let forwarding = DispatchGroup()
  private let fastWrites = DispatchGroup()

  init(driver: any McpWriting, provider: any McpWriting, manifest: NativeManifest?,
       readManifest: (() -> NativeManifest?)? = nil,
       flags: McpModeFlags = .default, runtime: SettleRuntime = .live,
       fail: @escaping (Int32, String) -> Void) {
    self.driver = driver; self.provider = provider; self.manifest = manifest
    self.readManifest = readManifest
    self.flags = flags; self.runtime = runtime; self.fail = fail
  }

  private func perform(_ body: () throws -> [Action]) throws {
    lock.lock()
    let actions: [Action]
    do { actions = try body() } catch { lock.unlock(); throw error }
    lock.unlock()
    for action in actions { try action() }
  }

  private func asynchronous(_ body: () throws -> [Action]) {
    do { try perform(body) }
    catch { fail(74, "The native MCP operation failed.") }
  }

  private func next(_ purpose: String) -> String {
    serial += 1
    return namespace + purpose + String(serial)
  }

  private func response(_ id: McpIdentity, result: [String: Any]) throws -> Data {
    var frame = Data("{\"jsonrpc\":\"2.0\",\"id\":".utf8)
    frame.append(id.raw)
    frame.append(Data(",\"result\":".utf8))
    frame.append(try mcpJSON(result)); frame.append(0x7d)
    return frame
  }

  private func answer(_ id: McpIdentity, result: [String: Any], gate: McpGeneration? = nil) throws -> Action {
    let frame = try response(id, result: result)
    let delivery = gate ?? McpGeneration()
    deliveries[id.key] = delivery
    return { [self] in
      provider.enqueue(frame, live: { self.generation.isActive && delivery.isActive }) { written in
        self.lock.lock()
        if self.deliveries[id.key] === delivery { self.deliveries.removeValue(forKey: id.key) }
        if let lost = self.undelivered.removeValue(forKey: id.key), !written { self.requireRecovery(lost) }
        self.lock.unlock()
      }
    }
  }

  private func requireRecovery(_ lost: (request: SettleRequest, invalidated: Set<String>)) {
    recovery = lost.request
    invalidated.formUnion(lost.invalidated)
  }

  private func refusal(_ id: McpIdentity, code: String, message: String) throws -> [Action] {
    [try answer(id, result: nativeToolFailure(code, message))]
  }

  func fromProvider(_ frame: Data) throws {
    try settleHeld()
    try perform {
      guard generation.isActive else { return [] }
      guard let object = McpObject(frame) else {
        if flags.readOnly { throw McpFrameError.invalidObject }
        return [{ try self.driver.write(frame, live: { self.generation.isActive }) }]
      }
      if flags.readOnly && object.count("method") > 1 {
        throw McpFrameError.invalidObject
      }
      guard let method = object.string("method") else {
        if let raw = object.raw("id"), McpIdentity(raw).text?.hasPrefix(namespace) == true { return [] }
        return [{ try self.driver.write(frame, live: { self.generation.isActive }) }]
      }
      if flags.readOnly && method == "tools/call" && object.raw("id") == nil {
        // Never allow notification-form tools/call to bypass read-only enforcement.
        return []
      }
      if method == "notifications/cancelled", let raw = object.object("params")?.raw("requestId") {
        let id = McpIdentity(raw)
        if let gate = deliveries[id.key] {
          gate.invalidate()
          // Fence now: the blocked writer reports the drop later, after the next call may arrive.
          // A frame already written gets one redundant full read, which is the safe direction.
          if let lost = undelivered.removeValue(forKey: id.key) { requireRecovery(lost) }
        }
        if let op = active, op.id.key == id.key { return try effects(op, op.state.receive(.cancel, now: runtime.now())) }
        if let found = pending.first(where: { $0.value.original.key == id.key }),
          found.key != id.key, let params = object.object("params") {
          let changed = params.replacing("requestId", with: found.value.forwarded)
          return [{ try self.driver.write(changed, live: { self.generation.isActive }) }]
        }
        // An unrecognized external cancellation cannot address a private sample ID.
        if id.text?.hasPrefix(namespace) == true { return [] }
        return [{ try self.driver.write(frame, live: { self.generation.isActive }) }]
      }
      guard let raw = object.raw("id") else {
        if method == "tools/call" { delta.noteInput() }
        return [{ try self.driver.write(frame, live: { self.generation.isActive }) }]
      }
      let id = McpIdentity(raw)
      guard pending.count < 128, raw.count <= mcpFrameLimit - pendingBytes,
        !pending.values.contains(where: { $0.original.key == id.key }), active?.id.key != id.key,
        deliveries[id.key] == nil
      else { throw McpFrameError.invalidObject }
      let params = object.object("params")
      let tool = method == "tools/call" ? params?.string("name") : nil
      var canonicalMenuBarArgs: [String: Any]? = nil
      if flags.readOnly && method == "tools/call" {
        guard object.count("method") == 1,
          object.count("params") == 1,
          let params,
          params.count("name") == 1,
          params.count("arguments") <= 1,
          let toolName = tool,
          McpReadOnlyPolicy.isAllowed(toolName: toolName, rawArguments: params.raw("arguments"))
        else {
          return try refusal(
            id, code: "read_only_mode",
            message: "This MCP session is running in --read-only mode; mutating tools are refused.")
        }
        if toolName == "menu_bar_extras" {
          guard
            let cleanArgs = McpReadOnlyPolicy.sanitizedMenuBarExtrasArguments(
              rawArguments: params.raw("arguments"))
          else {
            return try refusal(
              id, code: "read_only_mode",
              message: "This MCP session is running in --read-only mode; mutating tools are refused.")
          }
          canonicalMenuBarArgs = cleanArgs
        }
      }
      if tool == readStructuredTextToolName || tool == listMenubarShortcutsToolName {
        guard generation.isActive else { return [] }
        guard object.count("id") == 1, object.count("method") == 1, object.count("params") == 1,
          params?.count("name") == 1, params?.count("arguments") == 1,
          let arguments = params?.raw("arguments"), let pid = singlePidArgument(arguments)
        else {
          return try refusal(id, code: "invalid_arguments", message: "Expected a single positive pid.")
        }
        guard let app = runtime.bundleID(pid) else {
          return try refusal(
            id, code: "app_not_approved",
            message: "The native AX read is outside this helper's approved app ceiling.")
        }
        if HelperSafety.isBlockedApp(
          bundleId: app, extraBlocked: Set(DisplayMaskPolicy.defaultExcludedBundleIds))
        {
          return try refusal(
            id, code: "app_excluded",
            message: HelperSafety.excludedAppRefusalMessage(
              bundleId: app,
              defaultMessage: "Target app is excluded from native AX reads."))
        }
        guard (readManifest.map { $0() } ?? manifest)?.permits(bundleID: app) == true else {
          return try refusal(
            id, code: "app_not_approved",
            message: "The native AX read is outside this helper's approved app ceiling.")
        }
        let result =
          tool == readStructuredTextToolName
          ? runtime.readStructuredText(pid)
          : runtime.listMenubarShortcuts(pid)
        return [try answer(id, result: result)]
      }
      if tool == windowSettleToolName {
        guard generation.isActive else { return [] }
        guard object.count("id") == 1, object.count("method") == 1, object.count("params") == 1,
          params?.count("name") == 1, params?.count("arguments") == 1,
          let arguments = params?.raw("arguments"), let request = settleArguments(arguments)
        else { return try refusal(id, code: "invalid_arguments", message: "Settle needs one exact PID/window and valid quiet/deadline bounds.") }
        guard active == nil, samples.isEmpty, recovery == nil, deliveries.isEmpty,
          !pending.values.contains(where: { $0.toolCall })
        else { return try refusal(id, code: "busy", message: "Another observation or tool call is outstanding. Finish it before waiting for notifications.") }
        guard let app = runtime.bundleID(request.pid) else {
          return try refusal(id, code: "app_not_approved", message: "The native observation is outside this helper's app or observation ceiling.")
        }
        if HelperSafety.isBlockedApp(
          bundleId: app, extraBlocked: Set(DisplayMaskPolicy.defaultExcludedBundleIds))
        {
          return try refusal(
            id, code: "app_excluded",
            message: HelperSafety.excludedAppRefusalMessage(
              bundleId: app,
              defaultMessage: "Target app is excluded from native observation."))
        }
        guard (readManifest.map { $0() } ?? manifest)?.permits(bundleID: app) == true else {
          return try refusal(id, code: "app_not_approved", message: "The native observation is outside this helper's app or observation ceiling.")
        }
        let op = SettleOperation(id: id, request: request, app: app, now: runtime.now())
        active = op
        delta.noteRead(nil)
        return try effects(op, op.state.begin())
      }
      var outgoing = frame
      if let cleanArgs = canonicalMenuBarArgs, let params {
        outgoing = params.replacing("arguments", with: try mcpJSON(cleanArgs))
      }
      var recovering = false
      if method == "tools/call" {
        if let rawArgs = params?.raw("arguments"),
          let args = try? JSONSerialization.jsonObject(with: rawArgs) as? [String: Any]
        {
          let excludedSet = Set(DisplayMaskPolicy.defaultExcludedBundleIds)
          let argBundles = ["bundle_id", "bundleId", "app_id", "appId", "app"].compactMap {
            args[$0] as? String
          }
          let pidBundle: [String] =
            ((args["pid"] as? NSNumber)?.int32Value)
            .flatMap { $0 > 0 ? runtime.bundleID($0) : nil }
            .map { [$0] } ?? []
          if let blocked = (argBundles + pidBundle).first(where: {
            HelperSafety.isBlockedApp(bundleId: $0, extraBlocked: excludedSet)
          }) {
            return try refusal(
              id, code: "app_excluded",
              message: HelperSafety.excludedAppRefusalMessage(
                bundleId: blocked,
                defaultMessage: "Target app is excluded from computer use."))
          }
        }
        guard active == nil, samples.isEmpty else {
          return try refusal(id, code: "busy", message: "A notification observation is still in flight; this call did not run.")
        }
        if let target = recovery {
          if !Self.metadataTools.contains(tool ?? "") {
            guard !pending.values.contains(where: { $0.recovery }) else {
              return try refusal(id, code: "busy", message: "The required full recovery observation is still outstanding.")
            }
            guard tool == "get_window_state", let arguments = params?.raw("arguments"),
              var args = try? JSONSerialization.jsonObject(with: arguments) as? [String: Any],
              (args["pid"] as? NSNumber)?.int64Value == Int64(target.pid),
              (args["window_id"] as? NSNumber)?.uint64Value == UInt64(target.windowID),
              // Swift String equality normalizes Unicode; the driver keys sessions by bytes.
              (args["session"] as? String).map({ Data($0.utf8) }) == target.session.map({ Data($0.utf8) }),
              let params
            else { return try refusal(id, code: "fresh_observation_required", message: "A cancelled or expired sample may have changed tokens. Read that exact PID/window and session fully before acting.") }
            args.removeValue(forKey: "since")
            args["include_accessibility_tree"] = true
            args["display_only"] = false
            args["full_output"] = false
            args["tree_format"] = "elements"
            outgoing = params.replacing("arguments", with: try mcpJSON(args))
            recovering = true
          }
        }
      }
      if !recovering && method == "tools/call" && flags.compact && tool == "get_window_state",
        let params,
        let arguments = params.raw("arguments"),
        var args = try? JSONSerialization.jsonObject(with: arguments) as? [String: Any]
      {
        McpCompactPolicy.applyToGetWindowStateArgs(&args)
        outgoing = params.replacing("arguments", with: try mcpJSON(args))
      }
      let read = tool == "get_window_state"
      let input = method == "tools/call" && !read && !Self.metadataTools.contains(tool ?? "")
      if input { delta.noteInput() }
      var target: DeltaWindow?
      if read, let sent = McpObject(outgoing)?.object("params"), let raw = sent.raw("arguments"),
        var args = try? JSONSerialization.jsonObject(with: raw) as? [String: Any]
      {
        target = deltaTarget(args)
        if args[axRevisionParameter] != nil {
          let request = takeDeltaRequest(&args)
          outgoing = sent.replacing("arguments", with: try mcpJSON(args))
          if !recovering, recovery == nil, let request, let actions = hold(id, outgoing, request) {
            return actions
          }
        }
      }
      if read { delta.noteRead(target) }
      return [try relay(id, outgoing, catalog: method == "tools/list", toolCall: tool != nil,
        recovery: recovering, input: input, read: read, target: target)]
    }
  }

  private func relay(_ id: McpIdentity, _ frame: Data, catalog: Bool = false, toolCall: Bool = true,
                     recovery: Bool = false, input: Bool = false, read: Bool = false,
                     target: DeltaWindow? = nil, candidate: DeltaCandidate? = nil) throws -> Action {
    var outgoing = frame
    var forwardedID = id
    if id.text?.hasPrefix(namespace) == true {
      forwardedID = McpIdentity(try mcpJSON(next("forward:")))
      guard let changed = McpObject(outgoing) else { throw McpFrameError.invalidObject }
      outgoing = changed.replacing("id", with: forwardedID.raw)
    }
    pending[forwardedID.key] = NativePending(original: id, forwarded: forwardedID.raw,
      catalog: catalog, toolCall: toolCall, recovery: recovery, input: input, read: read,
      target: target, candidate: candidate)
    pendingBytes += id.raw.count
    return { [self, outgoing] in try driver.write(outgoing, live: { self.generation.isActive }) }
  }

  // MARK: Reads answered from notifications

  private func permitted(_ pid: Int32) -> Data? {
    guard let app = runtime.bundleID(pid),
      (readManifest.map { $0() } ?? manifest)?.permits(bundleID: app) == true
    else { return nil }
    return Data(app.utf8)
  }

  /// Holds a read while its observer is asked. Nil when the app may not be observed at all.
  private func hold(_ id: McpIdentity, _ frame: Data, _ request: DeltaRequest) -> [Action]? {
    let pid = request.target.pid, window = request.target.window, now = runtime.now()
    guard request.whole, let app = permitted(pid) else { return nil }
    var actions: [Action] = []
    let observer: DeltaReads.Observer
    if let known = delta.observers[pid], known.app == app {
      observer = known
    } else {
      guard let source = runtime.revisions(pid) else { return nil }
      observer = DeltaReads.Observer(pid: pid, app: app, source: source, now: now)
      actions += delta.insert(observer).map(retire)
      actions.append { [weak self, id = source.id] in
        source.start { self?.observerEnded(pid, id) }
      }
    }
    observer.usedAt = now
    if !observer.admitted.contains(window), observer.checks[window] == nil,
      observer.refusedAt[window].map({ now - $0 >= DeltaReads.admissionRetryMs }) ?? true {
      // The settle observer's own window and privacy checks, run once for this window.
      // The walk asks this at every step, so it uses the identity just checked against the manifest.
      let check = runtime.watch(pid, window) { [weak self] in
        guard let self, self.generation.isActive else { return false }
        return self.runtime.bundleID(pid).map { Data($0.utf8) } == app
      }
      observer.checks[window] = check
      actions.append { [weak self, id = observer.source.id] in
        check.start { event in self?.admission(event, pid: pid, window: window, source: id) }
      }
    }
    if cancelIdle == nil { actions.append { [self] in scheduleIdle(at: now + DeltaReads.idleMs) } }
    serial += 1
    let token = serial
    held = HeldRead(serial: token, id: id, frame: frame, request: request, source: observer.source)
    actions.append { [self, source = observer.source] in
      let cancel = runtime.schedule(now + DeltaReads.probeLimitMs) { [weak self] in self?.resolveHeld(token, nil) }
      lock.lock()
      let waiting = held?.serial == token
      if waiting { held?.cancel = cancel }
      lock.unlock()
      if !waiting { cancel() }
      source.probe(window: window) { [weak self] probe in self?.resolveHeld(token, probe) }
    }
    return actions
  }

  private func resolveHeld(_ token: UInt64, _ probe: AXRevisionProbe?) {
    asynchronous {
      guard let read = held, read.serial == token else { return [] }
      held = nil
      var actions: [Action] = read.cancel.map { cancel in [{ cancel() }] } ?? []
      guard generation.isActive else { return actions }
      let now = runtime.now()
      if let probe, recovery == nil, active == nil, samples.isEmpty,
        !pending.values.contains(where: { $0.input || $0.read }),
        let snapshot = read.request.since,
        let age = delta.unchangedAge(read.request, probe: probe, now: now),
        permitted(read.request.target.pid) == delta.observers[read.request.target.pid]?.app {
        delta.touch(read.request.target, now: now)
        let frame = try response(read.id, result: unchangedResult(read.request, snapshot: snapshot, ageMs: age))
        fastWrites.enter()
        actions.append { [self] in
          defer { fastWrites.leave() }
          try provider.write(frame, live: { self.driverOutput.isActive })
        }
        return actions
      }
      let forward = try forwardHeld(read, probe)
      forwarding.enter()
      actions.append { [self] in
        defer { forwarding.leave() }
        try forward()
      }
      return actions
    }
  }

  /// Sends a held read on before anything the provider sent after it.
  private func settleHeld() throws {
    try perform {
      guard let read = held else { return [] }
      held = nil
      let cancel = read.cancel
      let forward = try forwardHeld(read, nil)
      return [{ cancel?() }, forward]
    }
    forwarding.wait()
  }

  private func forwardHeld(_ read: HeldRead, _ probe: AXRevisionProbe?) throws -> Action {
    guard recovery == nil else {
      return try answer(read.id, result: nativeToolFailure("fresh_observation_required",
        "A cancelled or expired sample may have changed tokens. Read that exact PID/window and session fully before acting."))
    }
    let quiet = !pending.values.contains { $0.input || $0.read }
    var candidate: DeltaCandidate?
    if quiet, let probe {
      delta.noteCandidateRead()
      candidate = DeltaCandidate(request: read.request, source: read.source.id, probe: probe,
        sentAt: runtime.now(), inputs: delta.inputs, reads: delta.reads)
    } else { delta.noteRead(read.request.target) }
    return try relay(read.id, read.frame, read: true, target: read.request.target, candidate: candidate)
  }

  private func admission(_ event: SettleWatchEvent, pid: Int32, window: UInt32, source: String) {
    asynchronous {
      guard let observer = delta.observers[pid], observer.source.id == source,
        let check = observer.checks[window]
      else { return [] }
      switch event {
      case .ready: observer.admitted.insert(window); observer.refusedAt[window] = nil
      case .unsupported, .destroyed: observer.refusedAt[window] = runtime.now()
      case .received, .changed, .resized, .ignored: return []
      }
      observer.checks[window] = nil
      return [{ check.cancel() }]
    }
  }

  private func observerEnded(_ pid: Int32, _ source: String) {
    asynchronous {
      guard delta.observers[pid]?.source.id == source, let observer = delta.remove(pid) else { return [] }
      return [retire(observer)]
    }
  }

  private func retire(_ observer: DeltaReads.Observer) -> Action {
    let checks = Array(observer.checks.values)
    observer.checks.removeAll()
    return {
      for check in checks { check.cancel() }
      observer.source.stop()
    }
  }

  private func scheduleIdle(at: Int64) {
    let cancel = runtime.schedule(at) { [weak self] in self?.sweepIdle() }
    lock.lock()
    let live = generation.isActive && cancelIdle == nil
    if live { cancelIdle = cancel }
    lock.unlock()
    if !live { cancel() }
  }

  private func sweepIdle() {
    asynchronous {
      cancelIdle = nil
      var actions = delta.removeIdle(now: runtime.now()).map(retire)
      if generation.isActive, let next = delta.observers.values.map(\.usedAt).min() {
        actions.append { [self] in scheduleIdle(at: next + DeltaReads.idleMs) }
      }
      return actions
    }
  }

  func fromDriver(_ frame: Data) throws {
    try perform {
      guard driverOutput.isActive else { return [] }
      guard let object = McpObject(frame), object.string("method") == nil, let raw = object.raw("id") else {
        return [{ try self.provider.write(frame, live: { self.driverOutput.isActive }) }]
      }
      let id = McpIdentity(raw)
      if let name = id.text, let op = samples.removeValue(forKey: name) {
        op.sampleID = nil
        let result = decodeSample(object, operation: op)
        if op.state.isFinished || active !== op {
          collect(result)
          recovery = op.request
          return []
        }
        return try effects(op, op.state.receive(.sampled(result), now: runtime.now()))
      }
      guard let call = pending.removeValue(forKey: id.key) else { return [{ try self.provider.write(frame, live: { self.driverOutput.isActive }) }] }
      pendingBytes -= call.original.raw.count
      var outgoing = object.replacing("id", with: call.original.raw)
      if call.input { delta.noteInput() }
      if call.read {
        let reply = deltaReply(object.object("result"), target: call.target)
        if let revision = delta.receive(reply, target: call.target, candidate: call.candidate),
          let structured = McpObject(outgoing)?.object("result")?.object("structuredContent"),
          structured.count("ax_revision") == 0 {
          outgoing = structured.inserting("ax_revision", value: try mcpJSON(revision))
        }
      }
      if call.catalog { outgoing = advertiseAXRevision(outgoing) }
      if call.catalog, let tools = object.object("result")?.span("tools"), frame[tools.lowerBound] == 0x5b {
        if flags.readOnly,
          let resultData = McpObject(outgoing)?.raw("result"),
          var resultObj = try? JSONSerialization.jsonObject(with: resultData) as? [String: Any],
          let existing = resultObj["tools"] as? [[String: Any]]
        {
          var filtered = existing.filter { entry in
            guard let name = entry["name"] as? String else { return false }
            return McpReadOnlyPolicy.isToolListedInReadOnly(name)
          }
          filtered.append(windowSettleTool)
          filtered.append(readStructuredTextTool)
          filtered.append(listMenubarShortcutsTool)
          resultObj["tools"] = filtered
          if let revised = McpObject(outgoing) {
            outgoing = revised.replacing("result", with: try mcpJSON(resultObj))
          }
        } else {
          var insertion = try mcpJSON(windowSettleTool)
          let content = frame[(tools.lowerBound + 1)..<(tools.upperBound - 1)]
          if content.contains(where: { ![UInt8(0x20), 0x09, 0x0d, 0x0a].contains($0) }) { insertion.insert(0x2c, at: 0) }
          // Replace the id first, then find the array again because its offsets may move.
          guard let revised = McpObject(outgoing), let array = revised.object("result")?.span("tools") else { throw McpFrameError.invalidObject }
          outgoing.insert(contentsOf: insertion, at: array.upperBound - 1)
        }
      }
      if call.recovery, let resultData = McpObject(outgoing)?.raw("result"),
        var result = try? JSONSerialization.jsonObject(with: resultData) as? [String: Any] {
        var structured = result["structuredContent"] as? [String: Any] ?? [:]
        let ids = structured["invalidated_snapshot_ids"] as? [String] ?? []
        structured["invalidated_snapshot_ids"] = Array(invalidated.union(ids)).sorted()
        result["structuredContent"] = structured
        // A degraded read counts, as it does for a sample: some windows never give a better one, and
        // it still tells the provider which tokens are gone.
        let degraded = structured["degraded"] as? Bool == true || structured["degraded_reason"] != nil
        let complete = result["isError"] as? Bool != true && (degraded || structured["snapshot_id"] is String)
        if complete || structured["code"] as? String == "window_id_not_found" {
          recovery = nil; invalidated.removeAll()
        }
        if let revised = McpObject(outgoing) { outgoing = revised.replacing("result", with: try mcpJSON(result)) }
      }
      return [{ try self.provider.write(outgoing, live: { self.driverOutput.isActive }) }]
    }
  }

  private func decodeSample(_ object: McpObject, operation: SettleOperation) -> SettleSampleResult {
    operation.didRead = true
    if let error = object.object("error") {
      let code = error.raw("code").flatMap { try? JSONSerialization.jsonObject(with: $0, options: [.fragmentsAllowed]) }
      operation.driverCode = code
      return .failure(code: code.map { String(describing: $0) }, message: error.string("message") ?? "Driver RPC error.")
    }
    guard let data = object.raw("result"), let result = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
      operation.driverCode = nil
      return .failure(code: nil, message: "The driver returned an invalid sample.")
    }
    let structured = result["structuredContent"] as? [String: Any] ?? [:]
    operation.driverCode = structured["code"]
    guard (structured["pid"] as? NSNumber)?.int64Value == Int64(operation.request.pid),
      (structured["window_id"] as? NSNumber)?.uint64Value == UInt64(operation.request.windowID)
    else { return .failure(code: nil, message: "The driver sample did not identify the exact requested window.") }
    let ids = structured["invalidated_snapshot_ids"] as? [String] ?? []
    invalidated.formUnion(ids)
    if result["isError"] as? Bool == true {
      if structured["code"] as? String == "window_id_not_found" { return .missing }
      let text = (result["content"] as? [[String: Any]])?.compactMap { $0["text"] as? String }.joined(separator: "\n")
      return .failure(code: structured["code"] as? String, message: String((text ?? "Driver observation failed.").prefix(2048)))
    }
    let degraded = structured["degraded"] as? Bool == true || structured["degraded_reason"] != nil
    guard degraded || structured["snapshot_id"] is String else {
      return .failure(code: nil, message: "The driver sample contained no fresh accessibility snapshot.")
    }
    return .success(SettleSnapshot(result: data, invalidated: ids, degraded: degraded))
  }

  private func collect(_ result: SettleSampleResult) {
    if case .success(let sample) = result { invalidated.formUnion(sample.invalidated) }
  }

  private func event(_ event: SettleEvent, operation: SettleOperation) {
    asynchronous {
      guard self.active === operation, self.generation.isActive else { return [] }
      return try self.effects(operation, operation.state.receive(event, now: self.runtime.now()))
    }
  }

  private func effects(_ op: SettleOperation, _ effects: [SettleEffect]) throws -> [Action] {
    var actions: [Action] = []
    for effect in effects {
      switch effect {
      case .observe:
        actions.append { [self, op] in
          guard op.observation.isActive, self.generation.isActive else { return }
          let watch = self.runtime.watch(op.request.pid, op.request.windowID) { [weak self, weak op] in
            guard let self, let op, op.observation.isActive, self.generation.isActive,
              let app = self.runtime.bundleID(op.request.pid), Data(app.utf8) == Data(op.app.utf8)
            else { return false }
            return self.manifest?.permits(bundleID: app) == true
          }
          self.lock.lock(); op.watch = watch; self.lock.unlock()
          guard op.observation.isActive, self.generation.isActive else { watch.cancel(); return }
          watch.start { [weak self, weak op] event in
            guard let self, let op, op.observation.isActive else { return }
            switch event {
            case .ready(let coverage): self.event(.ready(coverage: coverage), operation: op)
            case .received: self.event(.received, operation: op)
            case .changed: self.event(.changed, operation: op)
            case .resized: self.event(.resized, operation: op)
            case .ignored: self.event(.ignored, operation: op)
            case .destroyed: self.event(.destroyed, operation: op)
            case .unsupported(let reason): self.event(.unsupported(reason), operation: op)
            }
          }
        }
      case .detach:
        op.observation.invalidate()
        if let watch = op.watch { actions.append { watch.cancel() } }
      case .scheduleQuiet(let epoch, let at):
        actions.append { [self, op] in
          let cancel = self.runtime.schedule(at) { [weak self, weak op] in
            if let self, let op { self.event(.quiet(epoch), operation: op) }
          }
          self.lock.lock()
          if op.state.isFinished { self.lock.unlock(); cancel() }
          else { op.quiet = cancel; self.lock.unlock() }
        }
      case .scheduleDeadline(let at):
        actions.append { [self, op] in
          let cancel = self.runtime.schedule(at) { [weak self, weak op] in
            if let self, let op { self.event(.deadline, operation: op) }
          }
          self.lock.lock()
          if op.state.isFinished { self.lock.unlock(); cancel() }
          else { op.deadline = cancel; self.lock.unlock() }
        }
      case .cancelQuiet:
        if let cancel = op.quiet { actions.append(cancel); op.quiet = nil }
      case .cancelDeadline:
        if let cancel = op.deadline { actions.append(cancel); op.deadline = nil }
      case .probePageLoad:
        actions.append { [self, op] in
          guard let watch = op.watch else { self.event(.pageLoad(loading: false), operation: op); return }
          watch.pageLoading { [weak self, weak op] loading in
            if let self, let op { self.event(.pageLoad(loading: loading), operation: op) }
          }
        }
      case .sample(let final, let timeout):
        let id = next("sample:")
        op.sampleID = id; samples[id] = op; op.checkingSample = true
        var args: [String: Any] = ["pid": Int(op.request.pid), "window_id": Int(op.request.windowID),
          "tree_format": "elements", "include_accessibility_tree": true, "include_screenshot": final, "timeout_ms": min(timeout, 1000)]
        if let session = op.request.session { args["session"] = session }
        let frame = try mcpJSON(["jsonrpc": "2.0", "id": id, "method": "tools/call",
          "params": ["name": "get_window_state", "arguments": args]])
        actions.append { [self, op] in
          guard let watch = op.watch else { self.checkedSample(false, frame: frame, id: id, operation: op); return }
          watch.check { [weak self, weak op] allowed in
            if let self, let op { self.checkedSample(allowed, frame: frame, id: id, operation: op) }
          }
        }
      case .cancelSample:
        // Do not replace the eventual tool reply with an early cancellation acknowledgement:
        // its blocking AX walk may still publish a snapshot. Drain the actual read, privately.
        if op.sampleID != nil { recovery = op.request }
      case .finish(let completion):
        invalidated.formUnion(completion.invalidated)
        active = nil
        delta.noteRead(nil)
        if op.checkingSample, let id = op.sampleID {
          samples.removeValue(forKey: id); op.sampleID = nil; op.checkingSample = false
          if !op.didRead && samples.isEmpty { recovery = nil }
        }
        if op.sampleID != nil || (completion.sample == nil && op.didRead) {
          recovery = op.request
        }
        var result = settleToolResult(completion, request: op.request, startedAt: op.started, driverCode: op.driverCode)
        if completion.outcome == "cancelled" {
          result = nativeToolFailure("cancelled", "The notification observation was cancelled.")
        }
        if !invalidated.isEmpty {
          var structured = result["structuredContent"] as? [String: Any] ?? [:]
          structured["invalidated_snapshot_ids"] = Array(invalidated).sorted()
          result["structuredContent"] = structured
        }
        if generation.isActive {
          if completion.sample != nil || !invalidated.isEmpty {
            undelivered[op.id.key] = (op.request, invalidated)
          }
          actions.append(try answer(op.id, result: result, gate: op.delivery))
        }
        if samples.isEmpty && recovery == nil { invalidated.removeAll() }
      }
    }
    return actions
  }

  private func discardUnwritten(_ id: String, operation op: SettleOperation) {
    lock.lock()
    if samples[id] === op {
      samples.removeValue(forKey: id); op.sampleID = nil; op.checkingSample = false
      if !op.didRead && samples.isEmpty { recovery = nil }
    }
    lock.unlock()
  }

  private func checkedSample(_ allowed: Bool, frame: Data, id: String, operation op: SettleOperation) {
    lock.lock()
    let live = samples[id] === op && active === op && op.observation.isActive && generation.isActive
    lock.unlock()
    guard live else { discardUnwritten(id, operation: op); return }
    let remaining = op.started + op.request.timeoutMs - runtime.now()
    if remaining <= 0 {
      event(.deadline, operation: op); discardUnwritten(id, operation: op); return
    }
    guard allowed else {
      event(.unsupported("pre_sample_check_failed"), operation: op)
      discardUnwritten(id, operation: op); return
    }
    guard remaining >= 100 else { discardUnwritten(id, operation: op); return }
    lock.lock()
    let admitted = samples[id] === op && active === op && op.observation.isActive && generation.isActive
    if admitted { op.checkingSample = false }
    lock.unlock()
    guard admitted else { discardUnwritten(id, operation: op); return }
    // The privacy check consumed part of the total budget; do not send the earlier allowance.
    var outgoing = frame
    if let object = McpObject(frame), let args = object.object("params")?.object("arguments") {
      outgoing = args.replacing("timeout_ms", with: Data(String(min(1000, remaining)).utf8))
    }
    driver.enqueue(outgoing, live: { self.beginSampleDispatch(id, operation: op) }) { written in
      if !written { self.discardUnwritten(id, operation: op) }
    }
  }

  private func beginSampleDispatch(_ id: String, operation op: SettleOperation) -> Bool {
    lock.lock()
    let live = samples[id] === op && active === op && op.observation.isActive && generation.isActive
    lock.unlock()
    guard live else { return false }
    event(.sampleStarted, operation: op)
    lock.lock()
    let admitted = samples[id] === op && active === op && op.observation.isActive && generation.isActive
    lock.unlock()
    return admitted
  }

  /// Called at fd3 receipt, before AppKit queues its hide/ack. A pause is irreversible in
  /// this helper generation; the proxy starts a new child when control resumes.
  func interrupt() {
    driverOutput.invalidate()
    endInput()
  }

  /// The provider sent its last frame. A held read still reaches the driver, and an answer already
  /// being written is finished, before native work ends.
  func finishInput() {
    do { try settleHeld() } catch { fail(74, "The native MCP operation failed.") }
    _ = fastWrites.wait(timeout: .now() + 1)
    endInput()
  }

  /// Normal input EOF still drains ordinary driver replies, while cancelling native work.
  func endInput() {
    generation.invalidate()
    lock.lock()
    let op = active
    op?.observation.invalidate(); op?.delivery.invalidate()
    for gate in deliveries.values { gate.invalidate() }
    active = nil
    let dropped = held?.cancel
    held = nil
    let retired = delta.removeAll().map(retire)
    let idle = cancelIdle
    cancelIdle = nil
    lock.unlock()
    dropped?(); idle?()
    for action in retired { try? action() }
    op?.watch?.cancel(); op?.quiet?(); op?.deadline?()
    driver.closeNative(); provider.closeNative()
  }
}

/// A hide that pauses or ends control interrupts the native work of the channel's own session,
/// never another's.
func interruptNativeMcp(_ command: [String: Any], session: McpNativeSession?) {
  guard command["op"] as? String == "hide", let reason = command["reason"] as? String,
    ["human_input", "takeover", "private", "screen_locked", "ended"].contains(reason) else { return }
  session?.interrupt()
}
