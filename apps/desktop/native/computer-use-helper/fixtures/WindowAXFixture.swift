import Foundation

private func check(_ condition: @autoclosure () -> Bool, _ message: String) {
  if !condition() {
    FileHandle.standardError.write(Data("FAIL \(message)\n".utf8))
    exit(1)
  }
}

private func manifest(_ apps: [String], tools: [String] = ["get_window_state"]) -> String {
  func quote(_ value: String) -> String {
    String(data: try! JSONSerialization.data(withJSONObject: value, options: [.fragmentsAllowed, .withoutEscapingSlashes]), encoding: .utf8)!
  }
  return (["# Written by GOAT at each driver start. See ADR-0022.", "version: 3",
    "resources:", "  desktop:", "    display: true"]
    + (apps.isEmpty ? ["  apps: []"] : ["  apps:"] + apps.map { "    - bundle_id: " + quote($0) })
    + ["allow:", "  tools:"] + tools.map { "    - " + quote($0) } + [""]).joined(separator: "\n")
}

private final class ManualAXExecutor: WindowAXExecutor {
  var work: [() -> Void] = []
  var finished = false
  func start(_ body: @escaping () -> Void) { work.append(body) }
  func enqueue(_ body: @escaping () -> Void) { if !finished { work.append(body) } }
  func finish() { finished = true }
  func drain() {
    // Work is finite and explicitly supplied by the test; this never polls an external condition.
    let batch = work
    work = []
    for body in batch { body() }
  }
}

private final class FakeAXSubscription: WindowAXSubscription {
  var registered: [String] = []
  var roots: [String] = []
  var failNotification: String?
  var unsupportedOptional: Set<String> = []
  var failedOptional: String?
  var attached = false
  var invalidated = false
  var detached = false
  var duringAdd: (() -> Void)?
  var duringAttach: (() -> Void)?
  var duringDetach: (() -> Void)?
  func add(_ element: WindowAXElement, notification: String) -> Bool {
    roots.append(element.reference as! String)
    registered.append(notification)
    duringAdd?()
    return notification != failNotification
  }
  func addOptional(_ element: WindowAXElement, notification: String) -> WindowAXAddResult {
    roots.append(element.reference as! String)
    registered.append(notification)
    duringAdd?()
    if notification == failedOptional { return .failed(-25211) }
    if unsupportedOptional.contains(notification) || notification == failNotification {
      return .unsupported
    }
    return .added
  }
  func attach() {
    duringAttach?()
    if !invalidated { attached = true }
  }
  func invalidate() { invalidated = true }
  func detach() { duringDetach?(); invalidate(); detached = true }
}

private final class FakeAX: WindowAXFunctions {
  let app = WindowAXElement("app" as NSString)
  let window = WindowAXElement("window" as NSString)
  let other = WindowAXElement("other" as NSString)
  let child = WindowAXElement("child" as NSString)
  let foreignChild = WindowAXElement("foreign-child" as NSString)
  let focus = WindowAXElement("focus" as NSString)
  let unknown = WindowAXElement("unknown" as NSString)
  let group = WindowAXElement("group" as NSString)
  let button = WindowAXElement("button" as NSString)
  let field = WindowAXElement("field" as NSString)
  let mystery = WindowAXElement("mystery" as NSString)
  let web = WindowAXElement("web" as NSString)
  let subscription = FakeAXSubscription()
  var receive: ((WindowAXElement, String) -> Void)?
  var queries: [String] = []
  var permission = true
  var owner: Int32? = 42
  var privateFocus = false
  var missingFocus = false
  // No focused element at all (AX noValue), as in Calculator; the window tree decides privacy.
  var noFocus = false
  var secureInTree = false
  var unreadableTree = false
  var hugeTree = false
  // attributeUnsupported for focus: the app's focus is unknown, unlike noValue.
  var unsupportedFocus = false
  var unknownInTree = false
  var opaqueWebInTree = false
  var leafCount: Int?
  var chainLength: Int?
  var childRequests: [Int] = []
  // Real app shapes (Calculator, #1585) as per-element tables; they take precedence when set.
  var focusOverride: String?
  var roles: [String: String] = [:]
  var subroles: [String: WindowAXAttribute] = [:]
  var childrenMap: [String: WindowAXAttribute] = [:]
  var parents: [String: String] = [:]
  // AXUIElementGetAttributeValueCount results for AXChildren; unset falls back to the children read.
  var childCounts: [String: WindowAXCount] = [:]
  var missingSubrole = false
  var duplicateTarget = false
  /// Any other attribute, by "element:name"; it takes precedence over every table above.
  var attributes: [String: WindowAXAttribute] = [:]
  var unknownMapping = false
  var cannotComplete = false
  var duringAttribute: (() -> Void)?
  var duringObserver: (() -> Void)?
  var observerCount = 0
  var windowPID: Int32? = 42
  var childWindowID: UInt32?
  var childParent: WindowAXElement?

  func key(_ element: WindowAXElement) -> String { element.reference as! String }
  func trusted() -> Bool { queries.append("trusted"); return permission }
  func ownerPID(_ windowID: UInt32) -> Int32? { queries.append("owner"); return owner }
  func application(_ pid: Int32) -> WindowAXElement? { queries.append("application"); return app }
  func pid(_ element: WindowAXElement) -> Int32? {
    queries.append("pid:\(key(element))")
    return element.same(window) ? windowPID : 42
  }
  func windowID(_ element: WindowAXElement) -> UInt32? {
    queries.append("id:\(key(element))")
    if cannotComplete { return nil }
    if element.same(window) { return unknownMapping ? nil : 7 }
    if element.same(child) { return childWindowID }
    return element.same(other) ? 8 : nil
  }
  func attribute(_ element: WindowAXElement, _ name: String) -> WindowAXAttribute {
    queries.append("\(key(element)):\(name)")
    duringAttribute?()
    if cannotComplete { return .failure }
    let k = key(element)
    if let value = attributes["\(k):\(name)"] { return value }
    if name == "AXFocusedUIElement", let focusOverride { return .element(WindowAXElement(focusOverride as NSString)) }
    if name == "AXRole", let role = roles[k] { return .string(role) }
    if name == "AXSubrole", let subrole = subroles[k] { return subrole }
    if name == "AXChildren", let children = childrenMap[k] { return children }
    if name == "AXParent", let parent = parents[k] { return .element(WindowAXElement(parent as NSString)) }
    switch name {
    case "AXWindows": return .elements(duplicateTarget ? [window, window] : [window, other])
    case "AXFocusedUIElement":
      if unsupportedFocus { return .unsupported }
      return missingFocus ? .failure : noFocus ? .absent : .element(focus)
    case "AXRole":
      if element.same(group) { return .string("AXGroup") }
      if key(element).hasPrefix("chain-") { return .string("AXGroup") }
      if element.same(mystery) { return .string("AXUnknown") }
      if element.same(web) { return .string("AXWebArea") }
      if element.same(button) || key(element).hasPrefix("leaf-") { return .string("AXButton") }
      if element.same(field) { return .string("AXTextField") }
      return .string(element.same(window) || element.same(other) ? "AXWindow" : "AXTextField")
    case "AXSubrole":
      if element.same(button) || element.same(group) || element.same(mystery) || element.same(web)
        || key(element).hasPrefix("leaf-") || key(element).hasPrefix("chain-") { return .absent }
      if element.same(field) { return .string(secureInTree ? "AXSecureTextField" : "AXSearchField") }
      return missingSubrole ? .absent : .string(privateFocus && element.same(focus) ? "AXSecureTextField" : "AXStandardWindow")
    case "AXChildren":
      if element.same(window) { return .elements([group]) }
      if element.same(group) {
        if unreadableTree { return .failure }
        if hugeTree { return .elements((0..<2000).map { WindowAXElement("leaf-\($0)" as NSString) }) }
        if let leafCount { return .elements((0..<leafCount).map { WindowAXElement("leaf-\($0)" as NSString) }) }
        if chainLength != nil { return .elements([WindowAXElement("chain-1" as NSString)]) }
        return .elements([button, field] + (unknownInTree ? [mystery] : []) + (opaqueWebInTree ? [web] : []))
      }
      if let chainLength, key(element).hasPrefix("chain-"), let n = Int(key(element).dropFirst(6)) {
        return n < chainLength ? .elements([WindowAXElement("chain-\(n + 1)" as NSString)]) : .absent
      }
      // Real controls often do not support AXChildren at all; a button is still a known leaf.
      if element.same(button) || element.same(mystery) || element.same(web) { return .unsupported }
      return .absent
    case "AXParent":
      if element.same(focus) { return .element(window) }
      if element.same(child) { return .element(childParent ?? window) }
      if element.same(foreignChild) { return .element(other) }
      if element.same(window) || element.same(other) { return .element(app) }
      return .failure
    default: return .failure
    }
  }
  func childCount(_ element: WindowAXElement) -> WindowAXCount {
    queries.append("\(key(element)):AXChildrenCount")
    if let count = childCounts[key(element)] { return count }
    switch attribute(element, "AXChildren") {
    case .elements(let list): return .count(list.count)
    case .absent: return .absent
    case .unsupported: return .unsupported
    case .error(let code): return .error(code)
    default: return .error(-25200)
    }
  }
  /// Bounded read like AXUIElementCopyAttributeValues: at most `max` children come back.
  func children(_ element: WindowAXElement, max: Int) -> WindowAXAttribute {
    childRequests.append(max)
    let all = attribute(element, "AXChildren")
    if case .elements(let list) = all { return .elements(Array(list.prefix(max))) }
    return all
  }
  func observer(_ pid: Int32, _ receive: @escaping (WindowAXElement, String) -> Void) -> WindowAXSubscription? {
    observerCount += 1
    self.receive = receive
    duringObserver?()
    return subscription
  }
}

private final class WatchFixture {
  let api = FakeAX()
  let executor = ManualAXExecutor()
  var events: [String] = []
  var readyCoverage: [String] = []
  var received = 0
  var ignored = 0
  var diagnostics = ""
  var admitted = true
  var duringPermitted: (() -> Void)?
  lazy var watch = WindowAXWatch(pid: 42, windowID: 7, api: api, executor: executor,
    permitted: { [weak self] in self?.duringPermitted?(); return self?.admitted == true })
  func start() {
    watch.start { [self] event in
      switch event {
      case .ready(let coverage):
        check(api.subscription.attached, "ready only after attach")
        check(coverage.contains("AXUIElementDestroyed"), "coverage includes destruction")
        readyCoverage = coverage
        events.append("ready")
      case .changed: events.append("changed")
      case .resized: events.append("resized")
      case .received: received += 1
      case .ignored: ignored += 1
      case .destroyed: events.append("destroyed")
      // Refusals end with "seen:" read summaries; events keep the decision, diagnostics the rest.
      case .unsupported(let reason):
        diagnostics = reason
        events.append("unsupported:" + reason.split(separator: ",").filter { !$0.hasPrefix("seen:") }.joined(separator: ","))
      }
    }
    executor.drain()
  }
  func send(_ element: WindowAXElement, _ name: String = "AXValueChanged") { api.receive?(element, name) }
  func unsupported(_ why: String) {
    check(events.last?.hasPrefix("unsupported:") == true, why)
    check(!events.contains("destroyed"), "unknown AX errors never become destruction")
  }
}

/// Calculator as WS13's live run saw it (#1585): the app reports a focused element whose role is
/// AXUnknown, and the window holds 63 nodes at depth 2, mostly keypad buttons.
private func calculator(_ api: FakeAX) {
  let el = { (name: String) in WindowAXElement(name as NSString) }
  api.focusOverride = "calc-focus"
  api.roles["calc-focus"] = "AXUnknown"
  api.subroles["calc-focus"] = .absent
  api.childrenMap["calc-focus"] = .absent
  api.parents["calc-focus"] = "window"
  let keys = (0..<53).map { "key-\($0)" }
  let labels = (0..<6).map { "label-\($0)" }
  for name in keys {
    api.roles[name] = "AXButton"; api.subroles[name] = .absent; api.childrenMap[name] = .unsupported
    api.parents[name] = "keypad"
  }
  for name in labels + ["display"] {
    api.roles[name] = "AXStaticText"; api.subroles[name] = .absent; api.childrenMap[name] = .unsupported
    api.parents[name] = "window"
  }
  api.roles["keypad"] = "AXGroup"; api.subroles["keypad"] = .absent; api.parents["keypad"] = "window"
  api.childrenMap["keypad"] = .elements(keys.map(el))
  api.childrenMap["window"] = .elements((["keypad", "display", "calc-focus"] + labels).map(el))
}

/// A browser window: a toolbar with its buttons beside a tab whose page sits a few groups down.
private func browser(_ api: FakeAX, loaded: WindowAXAttribute = .flag(true), reload: [String: String] = [:]) {
  let el = { (name: String) in WindowAXElement(name as NSString) }
  for name in ["split", "bar", "tabs", "scroll"] { api.subroles[name] = .absent }
  api.roles = ["split": "AXSplitGroup", "bar": "AXToolbar", "tabs": "AXTabGroup", "scroll": "AXScrollArea",
    "page": "AXWebArea", "back": "AXButton", "reload": "AXButton", "address": "AXTextField"]
  api.childrenMap = ["window": .elements([el("split")]), "split": .elements([el("tabs"), el("bar")]),
    "bar": .elements([el("back"), el("address"), el("reload")]), "tabs": .elements([el("scroll")]),
    "scroll": .elements([el("page")]), "page": .elements([el("article")])]
  api.attributes["back:AXDescription"] = .string("Go back")
  api.attributes["page:AXLoaded"] = loaded
  for (name, value) in reload { api.attributes["reload:\(name)"] = .string(value) }
}

private func pageLoadFixture() {
  func answer(_ f: WatchFixture) -> [Bool] {
    var answers: [Bool] = []
    f.watch.pageLoading { answers.append($0) }
    check(answers.isEmpty, "the probe runs on the observer executor")
    f.executor.drain()
    return answers
  }
  let f = WatchFixture()
  f.start()
  browser(f.api, reload: ["AXIdentifier": "ReloadButton", "AXDescription": "Reload this page"])
  f.api.queries = []
  check(answer(f) == [false], "a loaded page at rest is not loading")
  check(!f.api.queries.contains { $0.hasPrefix("article") || $0 == "page:AXChildren" }, "the page is never entered")
  check(!f.api.queries.contains { $0.hasPrefix("address:") && $0 != "address:AXRole" }, "a text field is never read")
  f.api.queries = []
  f.api.attributes["page:AXLoaded"] = .flag(false)
  check(answer(f) == [true], "AXLoaded false is loading")
  check(f.api.queries.filter { $0.hasSuffix("AXChildren") || $0.hasSuffix("AXRole") }.isEmpty,
    "the page and the button are cached: \(f.api.queries)")
  f.api.attributes["page:AXLoaded"] = .flag(true)
  f.api.attributes["reload:AXDescription"] = .string("Stop")
  check(answer(f) == [true], "the reload button showing stop is loading")
  f.api.attributes["reload:AXDescription"] = .string("Reload this page")
  check(answer(f) == [false], "the button back at rest is not loading")

  // A navigation replaces the page element.
  f.api.attributes["page:AXLoaded"] = .error(-25202)
  f.api.childrenMap["scroll"] = .elements([WindowAXElement("next-page" as NSString)])
  f.api.roles["next-page"] = "AXWebArea"
  f.api.attributes["next-page:AXLoaded"] = .flag(false)
  check(answer(f) == [true], "the replaced page is found again at once")

  // Nothing to go by: a native window, another toolbar's stop button, a hidden flag.
  let native = WatchFixture()
  native.start()
  check(answer(native) == [false], "a window without a page is not loading")
  native.api.queries = []
  check(answer(native) == [false] && !native.api.queries.contains { $0.hasSuffix("AXChildren") },
    "a window without a page is never walked again")
  let other = WatchFixture()
  other.start()
  browser(other.api, loaded: .unsupported, reload: ["AXDescription": "Stop"])
  check(answer(other) == [false], "a stop button nobody saw reload is not a load")
  let first = WatchFixture()
  first.start()
  browser(first.api, loaded: .unsupported, reload: ["AXDescription": "Stop loading this page"])
  check(answer(first) == [true], "a load already under way is recognised")

  // Bounds: a wide window stops at the node limit, a slow one at the time budget.
  let wide = WatchFixture()
  wide.start()
  wide.api.hugeTree = true
  wide.api.queries = []
  check(answer(wide) == [false], "an endless toolbar gives no answer")
  check(wide.api.queries.filter { $0.hasSuffix(":AXRole") }.count <= PageLoadProbe.nodeLimit, "the walk is bounded")
  var clock: Int64 = 0
  let slowApi = FakeAX()
  browser(slowApi, loaded: .flag(false))
  slowApi.duringAttribute = { clock += 100 }
  let slow = PageLoadProbe(api: slowApi, admitted: { true }, now: { clock })
  check(!slow.isLoading(slowApi.window) && slowApi.queries.count <= 4, "a slow app ends the walk: \(slowApi.queries)")

  // The approval can go away in between: no answer, and nothing more is read.
  let revoked = WatchFixture()
  revoked.start()
  browser(revoked.api, loaded: .flag(false))
  revoked.admitted = false
  revoked.api.queries = []
  check(answer(revoked).isEmpty && revoked.api.queries.isEmpty, "a revoked app is not probed")
  revoked.unsupported("a revoked app ends the watch")
}

private func runObserverFixture(_ scenario: String) {
  switch scenario {
  case "filter":
    let f = WatchFixture()
    f.start()
    check(f.events == ["ready"], "known target starts")
    f.send(f.api.foreignChild)
    f.executor.drain()
    check(f.events == ["ready"], "proven other-window descendant ignored")
    f.api.childWindowID = 7
    f.send(f.api.child)
    check(f.events == ["ready", "changed"], "attributed change is delivered before the callback returns")
    for _ in 0..<10_000 { f.send(f.api.child) }
    check(f.executor.work.isEmpty, "event floods never enqueue change delivery")
    f.executor.drain()
    check(f.events.last == "changed", "a child's window ID does not replace exact ancestor identity")
    f.send(f.api.unknown)
    f.unsupported("unattributable event fails closed")
    check(f.api.subscription.detached, "ambiguous event detaches")
    let cycle = WatchFixture()
    cycle.start()
    cycle.api.childParent = cycle.api.child
    cycle.send(cycle.api.child)
    cycle.unsupported("ancestry cycle fails closed")
    let optionalWatch = WatchFixture()
    optionalWatch.start()
    for name in WindowAXWatch.optional {
      let before = optionalWatch.events.count
      optionalWatch.send(optionalWatch.api.child, name)
      check(
        optionalWatch.events.count == before + 1 && optionalWatch.events.last == "changed",
        "optional notification \(name) delivers changed")
    }
  case "attribution":
    let f = WatchFixture()
    f.start()
    // The first blocking query of a callback must find the coordinator already fenced.
    var fencedAtFirstQuery: Bool?
    f.api.duringAttribute = { if fencedAtFirstQuery == nil { fencedAtFirstQuery = f.received == 1 } }
    // Admission runs session code (a bundle lookup), during which a final reply can land.
    var fencedAtAdmission: Bool?
    f.duringPermitted = { if fencedAtAdmission == nil { fencedAtAdmission = f.received == 1 } }
    f.send(f.api.window)
    check(fencedAtAdmission == true, "receipt reaches the coordinator before admission lookups")
    check(fencedAtFirstQuery == true, "receipt reaches the coordinator before attribution queries")
    check(f.events == ["ready", "changed"] && f.ignored == 0, "exact target change resolves the receipt")
    f.send(f.api.foreignChild)
    check(f.received == 2 && f.ignored == 1 && f.events == ["ready", "changed"],
      "other-window notification releases its receipt without a change")
  case "destruction":
    let f = WatchFixture()
    f.start()
    f.api.queries = []
    f.send(f.api.other, "AXUIElementDestroyed")
    check(f.events == ["ready"] && f.api.queries.isEmpty, "known other destroyed window ignored without querying")
    f.api.cannotComplete = true
    // Real detachment is blocking AX IPC; the coordinator must already hold the terminal state.
    var destroyedBeforeDetach = false
    f.api.subscription.duringDetach = { destroyedBeforeDetach = f.events.last == "destroyed" }
    f.send(WindowAXElement("window" as NSString), "AXUIElementDestroyed")
    check(f.events == ["ready", "destroyed"], "CFEqual exact target destruction")
    check(destroyedBeforeDetach, "destruction reaches the coordinator before blocking detachment")
    check(f.api.queries.isEmpty, "never query destroyed reference")
    check(f.api.subscription.detached, "destruction detaches")
    let child = WatchFixture()
    child.start()
    child.api.queries = []
    child.send(child.api.child, "AXUIElementDestroyed")
    child.unsupported("dead descendant cannot be attributed by querying it")
    check(child.api.queries.isEmpty, "unknown destruction performs zero AX queries")
    let failed = WatchFixture()
    failed.start()
    failed.api.cannotComplete = true
    failed.send(failed.api.child)
    failed.unsupported("cannotComplete is not destruction")
  case "coverage":
    for notification in WindowAXWatch.required {
      let f = WatchFixture()
      f.api.subscription.failNotification = notification
      f.start()
      f.unsupported("each required registration is mandatory")
      check(!f.events.contains("ready"), "partial coverage cannot start")
      check(f.api.subscription.detached, "partial registration cleaned up")
      check(f.api.subscription.roots.allSatisfy { $0 == "app" }, "register app root")
    }
    let partialOptional = WatchFixture()
    partialOptional.api.subscription.unsupportedOptional = Set(WindowAXWatch.optional)
    partialOptional.start()
    check(partialOptional.events == ["ready"], "unsupported optional notifications still reach ready")
    check(
      partialOptional.readyCoverage == WindowAXWatch.required,
      "unsupported optional notifications are omitted from ready coverage")
    let failedOptional = WatchFixture()
    failedOptional.api.subscription.failedOptional = "AXMenuOpened"
    failedOptional.start()
    failedOptional.unsupported("non-ignorable optional notification failure refuses")
    check(!failedOptional.events.contains("ready"), "failed optional notification does not reach ready")
    for defect in ["owner", "mapping", "duplicate", "pid"] {
      let f = WatchFixture()
      if defect == "owner" { f.api.owner = 9 }
      if defect == "mapping" { f.api.unknownMapping = true }
      if defect == "duplicate" { f.api.duplicateTarget = true }
      if defect == "pid" { f.api.windowPID = 9 }
      f.start()
      f.unsupported("exact target verification \(defect)")
      check(f.api.observerCount == 0, "target gate precedes observer")
    }
  case "privacy":
    for defect in ["permission", "private", "unknown", "subrole"] {
      let f = WatchFixture()
      if defect == "permission" { f.api.permission = false }
      if defect == "private" { f.api.privateFocus = true }
      if defect == "unknown" { f.api.missingFocus = true }
      if defect == "subrole" { f.api.missingSubrole = true }
      f.start()
      f.unsupported("privacy gate \(defect)")
      check(f.api.observerCount == 0, "privacy gate precedes observation")
      // The reason names the failed check and at most a role, never a value (#1585 diagnostics).
      let expected = ["private": "focus_subrole:AXTextField", "unknown": "focus_unreadable",
        "subrole": "focus_subrole:AXTextField"][defect]
      if let expected {
        check(f.events.last == "unsupported:private_or_unknown_focus:" + expected,
          "privacy gate \(defect) names its check: \(f.events)")
      }
    }
    // App-supplied role names are reported only when they are standard AX names.
    let named = WatchFixture()
    named.api.roles["focus"] = "AXCustomerAliceSecret123"
    named.api.subroles["focus"] = .failure
    named.start()
    check(named.events == ["unsupported:private_or_unknown_focus:focus_subrole_unreadable:other"],
      "a non-standard role name never reaches the reason: \(named.events)")
    let documentRole = WatchFixture()
    documentRole.api.roles["focus"] = "AXDocument"
    documentRole.api.subroles["focus"] = .failure
    documentRole.start()
    check(
      documentRole.events == ["unsupported:private_or_unknown_focus:focus_subrole_unreadable:AXDocument"],
      "AXDocument is reportable in refusal reasons: \(documentRole.events)")
    let f = WatchFixture()
    f.start()
    f.api.privateFocus = true
    var refusedBeforeDetach = false
    f.api.subscription.duringDetach = { refusedBeforeDetach = f.events.last?.hasPrefix("unsupported:") == true }
    f.send(f.api.child)
    f.unsupported("private focus at callback receipt fails closed")
    check(refusedBeforeDetach, "privacy refusal reaches the coordinator before blocking detachment")
    check(!f.events.contains("changed"), "private callback never delivers changed")
    let revoked = WatchFixture()
    revoked.start()
    revoked.api.permission = false
    revoked.send(revoked.api.child)
    revoked.executor.drain()
    revoked.unsupported("revoked AX trust cannot deliver changes")
  case "no-focus":
    // Calculator reports no focused element; a window tree without secure fields is safe (#1585).
    let calm = WatchFixture()
    calm.api.noFocus = true
    calm.start()
    check(calm.events == ["ready"], "a window with no focused element and no secure field starts: \(calm.events)")
    check(calm.api.queries.contains("field:AXSubrole"), "the walk reads every node's subrole")
    calm.send(calm.api.window)
    check(calm.events == ["ready", "changed"], "changes are delivered while focus stays absent")
    for defect in ["secure", "unreadable", "huge", "unsupported-focus", "unknown", "opaque-web"] {
      let f = WatchFixture()
      f.api.noFocus = true
      if defect == "secure" { f.api.secureInTree = true }
      if defect == "unreadable" { f.api.unreadableTree = true }
      if defect == "huge" { f.api.hugeTree = true }
      if defect == "unsupported-focus" { f.api.unsupportedFocus = true }
      if defect == "unknown" { f.api.unknownInTree = true }
      if defect == "opaque-web" { f.api.opaqueWebInTree = true }
      f.start()
      f.unsupported("no focus with a \(defect) window tree fails closed")
      check(f.api.observerCount == 0, "the tree check precedes observation (\(defect))")
      let expected = ["secure": "tree_subrole:AXTextField", "unreadable": "tree_children_unreadable:AXGroup:count_err25200",
        "huge": "tree_node_limit", "unsupported-focus": "focus_unsupported", "unknown": "tree_role:AXUnknown",
        "opaque-web": "tree_children_unsupported:AXWebArea"][defect] ?? ""
      check(f.events.last == "unsupported:private_or_unknown_focus:" + expected,
        "no focus with a \(defect) window tree names its check: \(f.events)")
    }
    let appears = WatchFixture()
    appears.api.noFocus = true
    appears.start()
    appears.api.secureInTree = true
    appears.send(appears.api.window)
    appears.unsupported("a secure field that appears later ends the wait")
    check(!appears.events.contains("changed"), "no change is delivered once a secure field is present")
    let huge = WatchFixture()
    huge.api.noFocus = true
    huge.api.hugeTree = true
    huge.start()
    huge.unsupported("a window with too many children fails closed")
    check(!huge.api.childRequests.isEmpty && huge.api.childRequests.allSatisfy { $0 <= 513 },
      "children are read within the remaining budget plus one: \(huge.api.childRequests)")
    for (leaves, ok) in [(510, true), (511, false)] {
      let f = WatchFixture()
      f.api.noFocus = true
      f.api.leafCount = leaves
      f.start()
      check(f.events == (ok ? ["ready"] : ["unsupported:private_or_unknown_focus:tree_node_limit"]),
        "\(leaves + 2) nodes: \(ok ? "within" : "past") the 512-node bound: \(f.events)")
    }
    for (links, ok) in [(31, true), (32, false)] {
      let f = WatchFixture()
      f.api.noFocus = true
      f.api.chainLength = links
      f.start()
      check(f.events == (ok ? ["ready"] : ["unsupported:private_or_unknown_focus:tree_depth_limit"]),
        "depth \(links + 1): \(ok ? "within" : "past") the depth-32 bound: \(f.events)")
    }
    // Focus can move while the window is read; the sample gate's verdict holds only if focus is
    // checked again after the walk.
    for secure in [true, false] {
      let f = WatchFixture()
      f.api.noFocus = true
      f.start()
      check(f.events == ["ready"], "a no-focus window starts before its sample gate")
      f.api.duringAttribute = { [unowned f] in
        if f.api.queries.last == "field:AXSubrole" { f.api.noFocus = false; f.api.privateFocus = secure }
      }
      var answers: [Bool] = []
      f.watch.check { answers.append($0) }
      f.executor.drain()
      check(answers == [!secure],
        "focus that moved into a \(secure ? "secure" : "plain") field during the gate's walk: \(answers)")
    }
  case "calculator":
    let calm = WatchFixture()
    calculator(calm.api)
    calm.start()
    check(calm.events == ["ready"], "Calculator's AXUnknown focus inside a clean window starts: \(calm.events)")
    var answers: [Bool] = []
    calm.watch.check { answers.append($0) }
    calm.executor.drain()
    check(answers == [true], "the sample gate allows Calculator's window: \(answers)")
    let cases: [(String, (FakeAX) -> Void, String)] = [
      ("focus outside the window", { $0.parents["calc-focus"] = "other" }, "focus_outside_window"),
      ("focus under a secure field", { api in
        api.roles["secret"] = "AXTextField"; api.subroles["secret"] = .string("AXSecureTextField")
        api.parents["secret"] = "window"; api.parents["calc-focus"] = "secret"
      }, "focus_ancestor:AXTextField"),
      ("a secure field in the window", { api in
        api.roles["display"] = "AXTextField"; api.subroles["display"] = .string("AXSecureTextField")
      }, "tree_subrole:AXTextField"),
      ("another AXUnknown node", { $0.roles["label-0"] = "AXUnknown" }, "tree_role:AXUnknown"),
      ("focused AXUnknown hiding its children", { $0.childrenMap["calc-focus"] = .unsupported },
        "tree_children_unsupported:AXUnknown"),
    ]
    for (name, mutate, reason) in cases {
      let f = WatchFixture()
      calculator(f.api)
      mutate(f.api)
      f.start()
      check(f.events == ["unsupported:private_or_unknown_focus:" + reason], "Calculator with \(name): \(f.events)")
    }
    // The same focused element can turn secure, or move out of the window, after its node was read.
    let sameCases: [(String, (FakeAX) -> Void)] = [
      ("turns secure", { $0.subroles["calc-focus"] = .string("AXSecureTextField") }),
      ("moves outside the window", { $0.parents["calc-focus"] = "other" }),
      ("becomes a secure field by role", { $0.roles["calc-focus"] = "AXSecureTextField" }),
    ]
    for (name, mutate) in sameCases {
      let f = WatchFixture()
      calculator(f.api)
      f.start()
      f.api.duringAttribute = { [unowned f] in
        if f.api.queries.last == "key-52:AXRole" { mutate(f.api) }
      }
      var gate: [Bool] = []
      f.watch.check { gate.append($0) }
      f.executor.drain()
      check(gate == [false], "the same focused element that \(name) during the walk refuses: \(gate)")
    }
    // An ancestor that loses its known role after the walk visited it fails the final recheck.
    for role in ["AXUnknown", ""] {
      let f = WatchFixture()
      calculator(f.api)
      let el = { (name: String) in WindowAXElement(name as NSString) }
      f.api.roles["pane"] = "AXGroup"; f.api.subroles["pane"] = .absent; f.api.parents["pane"] = "window"
      f.api.childrenMap["pane"] = .elements([el("calc-focus")])
      f.api.parents["calc-focus"] = "pane"
      // Listed after the keypad, so the walk visits the pane before the keypad's buttons.
      f.api.childrenMap["window"] = .elements((["keypad", "display", "pane"] + (0..<6).map { "label-\($0)" }).map(el))
      f.start()
      check(f.events == ["ready"], "Calculator's focus under a known group starts: \(f.events)")
      f.api.duringAttribute = { [unowned f] in
        if f.api.queries.last == "key-52:AXRole" { f.api.roles["pane"] = role }
      }
      var gate: [Bool] = []
      f.watch.check { gate.append($0) }
      f.executor.drain()
      check(gate == [false], "an ancestor whose role became '\(role)' during the walk refuses: \(gate)")
    }
    // WS13's rerun: reading a Calculator button's AXChildren returns an AX error, not noValue.
    let erring = WatchFixture()
    calculator(erring.api)
    for i in 0..<53 {
      erring.api.childrenMap["key-\(i)"] = .error(-25204)
      erring.api.childCounts["key-\(i)"] = .count(0)
    }
    erring.start()
    check(erring.events == ["ready"], "a child read that errors but counts zero means no children: \(erring.events)")
    // A role proves nothing about children: a "button" hiding a secure field behind a failing read refuses.
    for (count, reason) in [(WindowAXCount.count(1), "tree_children_unreadable:AXButton:err25204:count1"),
                            (WindowAXCount.error(-25204), "tree_children_unreadable:AXButton:err25204:count_err25204")] {
      let f = WatchFixture()
      calculator(f.api)
      for i in 0..<53 { f.api.childrenMap["key-\(i)"] = .error(-25204); f.api.childCounts["key-\(i)"] = .count(0) }
      f.api.childCounts["key-7"] = count
      f.start()
      check(f.events == ["unsupported:private_or_unknown_focus:" + reason],
        "a button whose child read errors and whose count is not zero refuses: \(f.events)")
    }
    let container = WatchFixture()
    calculator(container.api)
    container.api.childrenMap["keypad"] = .error(-25204)
    container.start()
    check(container.events == ["unsupported:private_or_unknown_focus:tree_children_unreadable:AXGroup:err25204:count_err25204"],
      "a container whose child read and count both error refuses with the codes: \(container.events)")
    // Every distinct problem in one run, so a live check shows all remaining blockers at once.
    let several = WatchFixture()
    calculator(several.api)
    several.api.childrenMap["keypad"] = .error(-25204)
    several.api.roles["label-0"] = "AXUnknown"
    several.api.roles["display"] = "AXTextField"; several.api.subroles["display"] = .string("AXSecureTextField")
    several.start()
    let reason = several.events.last ?? ""
    for problem in ["tree_children_unreadable:AXGroup:err25204", "tree_role:AXUnknown", "tree_subrole:AXTextField"] {
      check(reason.hasPrefix("unsupported:private_or_unknown_focus:") && reason.contains(problem),
        "the reason lists \(problem): \(reason)")
    }
    // A focus whose parent claims the window but which the window never lists cannot be judged.
    let hidden = WatchFixture()
    calculator(hidden.api)
    hidden.api.childrenMap["window"] = .elements(["keypad", "display"].map { WindowAXElement($0 as NSString) })
    hidden.api.childrenMap["calc-focus"] = .unsupported
    hidden.start()
    check(hidden.events == ["unsupported:private_or_unknown_focus:tree_children_unsupported:AXUnknown"],
      "an unknown focus the window never lists is walked from itself and still judged: \(hidden.events)")
    // WS13's third run: button subrole reads error too, and the window does not list the focus.
    let live = WatchFixture()
    calculator(live.api)
    live.api.childrenMap["window"] = .elements((["keypad", "display"] + (0..<6).map { "label-\($0)" }).map { WindowAXElement($0 as NSString) })
    for i in 0..<53 {
      live.api.childrenMap["key-\(i)"] = .error(-25204)
      live.api.childCounts["key-\(i)"] = .count(0)
      live.api.subroles["key-\(i)"] = .error(-25204)
    }
    live.start()
    check(live.events == ["ready"], "Calculator as WS13 saw it settles: \(live.events) \(live.diagnostics)")
    // A subrole read error refuses only where the role could be a secure text input.
    let textField = WatchFixture()
    calculator(textField.api)
    textField.api.roles["display"] = "AXTextField"
    textField.api.subroles["display"] = .error(-25204)
    textField.start()
    check(textField.events == ["unsupported:private_or_unknown_focus:tree_subrole_unreadable:AXTextField:err25204"],
      "a text field whose subrole cannot be read refuses: \(textField.events)")
    // The focus's own subtree is walked even when the window does not list the focus.
    let underFocus = WatchFixture()
    calculator(underFocus.api)
    underFocus.api.childrenMap["window"] = .elements(["keypad", "display"].map { WindowAXElement($0 as NSString) })
    underFocus.api.roles["secret"] = "AXTextField"
    underFocus.api.subroles["secret"] = .string("AXSecureTextField")
    underFocus.api.childrenMap["calc-focus"] = .elements([WindowAXElement("secret" as NSString)])
    underFocus.start()
    check(underFocus.events == ["unsupported:private_or_unknown_focus:tree_subrole:AXTextField"],
      "a secure field under an unlisted focus refuses: \(underFocus.events)")
    // An ancestor the window does not list is walked too, so a secure sibling of the focus refuses.
    for container in ["AXGroup", "AXSheet", "AXPopover"] {
      let f = WatchFixture()
      calculator(f.api)
      let el = { (name: String) in WindowAXElement(name as NSString) }
      f.api.roles["pane"] = container; f.api.subroles["pane"] = .absent; f.api.parents["pane"] = "window"
      f.api.roles["secret"] = "AXTextField"; f.api.subroles["secret"] = .string("AXSecureTextField")
      f.api.parents["secret"] = "pane"
      f.api.childrenMap["pane"] = .elements([el("calc-focus"), el("secret")])
      f.api.parents["calc-focus"] = "pane"
      f.start()
      check(f.events == ["unsupported:private_or_unknown_focus:tree_subrole:AXTextField"],
        "a secure sibling of the focus under an unlisted \(container) refuses: \(f.events)")
    }
    // An unreadable subrole counts as none only on controls known not to take input.
    for (role, name) in [("AXGroup", "AXGroup"), ("AXCustomVault", "other")] {
      let f = WatchFixture()
      calculator(f.api)
      f.api.roles["label-0"] = role
      f.api.subroles["label-0"] = .error(-25204)
      f.api.childrenMap["label-0"] = .absent
      f.start()
      check(f.events == ["unsupported:private_or_unknown_focus:tree_subrole_unreadable:\(name):err25204"],
        "an unreadable subrole on \(role) refuses: \(f.events)")
    }
    // A refusal summarizes what each kind of node returned, with roles, codes and counts only.
    check(textField.diagnostics.contains("seen:AXButton:sub_absent:kids_unsupported:x53")
      && textField.diagnostics.contains("seen:AXTextField:sub_err25204"),
      "a refusal carries the read summary: \(textField.diagnostics)")
    let moved = WatchFixture()
    calculator(moved.api)
    moved.start()
    moved.api.roles["secret"] = "AXTextField"
    moved.api.subroles["secret"] = .string("AXSecureTextField")
    moved.api.parents["secret"] = "window"
    moved.api.duringAttribute = { [unowned moved] in
      if moved.api.queries.last == "key-52:AXRole" { moved.api.focusOverride = "secret" }
    }
    var movedAnswers: [Bool] = []
    moved.watch.check { movedAnswers.append($0) }
    moved.executor.drain()
    check(movedAnswers == [false], "focus that moved into a secure field during the walk refuses: \(movedAnswers)")
  case "resize":
    let f = WatchFixture()
    f.start()
    f.send(f.api.window, "AXResized")
    f.send(f.api.child, "AXResized")
    f.send(f.api.window, "AXMoved")
    check(f.events == ["ready", "resized", "changed", "changed"], "only the window's own resize is one: \(f.events)")
  case "page-load":
    pageLoadFixture()
  case "sample-gate":
    let safe = WatchFixture()
    safe.start()
    var permits: [Bool] = []
    safe.api.queries = []
    safe.watch.check { value in
      check(safe.events.first == "ready" && safe.api.subscription.attached, "subscription precedes sample permission")
      permits.append(value)
    }
    check(permits.isEmpty && safe.api.queries.isEmpty, "sample validation runs on observer executor")
    safe.executor.drain()
    check(permits == [true], "known safe exact target permits sample")
    for defect in ["private", "permission", "unknown", "subrole", "owner", "mapping", "pid"] {
      let f = WatchFixture()
      f.start()
      f.send(f.api.child)
      check(f.events.last == "changed", "dirty event reaches core before sample gate")
      var answers: [Bool] = []
      f.watch.check { value in
        f.unsupported("sample gate refusal is terminal before answering false")
        answers.append(value)
      }
      if defect == "private" { f.api.privateFocus = true }
      if defect == "permission" { f.api.permission = false }
      if defect == "unknown" { f.api.missingFocus = true }
      if defect == "subrole" { f.api.missingSubrole = true }
      if defect == "owner" { f.api.owner = nil }
      if defect == "mapping" { f.api.unknownMapping = true }
      if defect == "pid" { f.api.windowPID = nil }
      f.executor.drain()
      check(answers == [false] && f.api.subscription.detached, "sample gate rejects changed \(defect)")
    }
    let cancelled = WatchFixture()
    cancelled.start()
    var cancelledAnswers: [Bool] = []
    cancelled.watch.check { cancelledAnswers.append($0) }
    cancelled.watch.cancel()
    check(cancelled.api.subscription.invalidated, "cancel invalidates source immediately before executor drain")
    check(!cancelled.api.subscription.detached, "cancel retains registrations and refcon for original-runloop cleanup")
    cancelled.api.queries = []
    cancelled.executor.drain()
    check(cancelledAnswers == [false] && cancelled.api.queries.isEmpty, "queued check after cancel makes no AX queries or true callback")
    cancelled.watch.check { cancelledAnswers.append($0) }
    check(cancelledAnswers == [false, false] && cancelled.api.queries.isEmpty, "check after invalidation answers false without AX")
    let destroyed = WatchFixture()
    destroyed.start()
    var destroyedAnswers: [Bool] = []
    destroyed.watch.check { destroyedAnswers.append($0) }
    destroyed.api.queries = []
    destroyed.send(destroyed.api.window, "AXUIElementDestroyed")
    destroyed.executor.drain()
    check(destroyedAnswers == [false] && destroyed.api.queries.isEmpty, "destruction fences queued validation without querying dead refs")
    let interrupted = WatchFixture()
    interrupted.start()
    var interruptedAnswers: [Bool] = []
    interrupted.watch.check { interruptedAnswers.append($0) }
    interrupted.api.duringAttribute = { interrupted.watch.cancel() }
    interrupted.executor.drain()
    check(interruptedAnswers == [false], "cancel during validation never permits sample")
    check(interrupted.api.queries.last == "app:AXFocusedUIElement", "validation stops querying after in-flight call returns invalidated")
  case "admission":
    let denied = WatchFixture()
    denied.admitted = false
    denied.start()
    check(denied.events == ["unsupported:app_not_approved"] && denied.api.queries.isEmpty,
      "unapproved incarnation cannot reach initial AX queries")
    let event = WatchFixture()
    event.start()
    event.admitted = false
    event.api.queries = []
    event.send(event.api.child)
    check(event.events.last == "unsupported:app_not_approved" && event.api.queries.isEmpty,
      "revoked app ceiling blocks event AX queries and reports unsupported")
    check(event.api.subscription.invalidated && event.api.subscription.detached, "revoked event detaches observer")
    let sample = WatchFixture()
    sample.start()
    var answers: [Bool] = []
    sample.watch.check { answers.append($0) }
    sample.admitted = false
    sample.api.queries = []
    sample.executor.drain()
    check(answers == [false] && sample.api.queries.isEmpty, "revoked app ceiling blocks queued sample queries")
    check(sample.events.last == "unsupported:app_not_approved" && sample.api.subscription.detached,
      "revoked sample reports unsupported and detaches")
    let query = WatchFixture()
    query.start()
    query.api.duringAttribute = { query.admitted = false }
    query.watch.check { check(!$0, "ceiling revoked during query cannot permit sample") }
    query.executor.drain()
    check(query.events.last == "unsupported:app_not_approved", "ceiling checked between AX queries")
    check(query.api.queries.last == "app:AXFocusedUIElement", "unapproved incarnation receives no subsequent AX query")
    let attaching = WatchFixture()
    var queriesAtRevoke = 0
    attaching.api.subscription.duringAttach = {
      attaching.admitted = false
      queriesAtRevoke = attaching.api.queries.count
    }
    attaching.start()
    check(attaching.events == ["unsupported:app_not_approved"], "ceiling rechecked before ready")
    check(attaching.api.queries.count == queriesAtRevoke && attaching.api.subscription.detached,
      "post-attachment revalidation cannot query revoked incarnation")
  case "lifetime":
    let before = WatchFixture()
    before.watch.cancel()
    before.start()
    check(before.api.queries.isEmpty && before.events.isEmpty, "cancel before start performs no AX work")
    let setup = WatchFixture()
    setup.api.duringAttribute = { setup.watch.cancel() }
    setup.start()
    check(setup.api.queries.last == "app:AXWindows", "invalidation during query prevents later queries")
    check(setup.api.observerCount == 0 && setup.events.isEmpty, "pending setup cannot publish")
    let registration = WatchFixture()
    registration.api.subscription.duringAdd = {
      registration.watch.cancel()
      check(registration.api.subscription.invalidated, "published source invalidated during pending registration")
      check(!registration.api.subscription.detached, "pending registration keeps refcon alive")
    }
    registration.start()
    check(registration.api.subscription.registered.count == 1, "no registrations after cancel")
    check(registration.api.subscription.detached && registration.events.isEmpty, "cancelled setup detaches")
    let observer = WatchFixture()
    observer.api.duringObserver = { observer.watch.cancel() }
    observer.start()
    check(observer.api.subscription.detached && observer.api.subscription.registered.isEmpty, "late observer return cleans up")
    let attaching = WatchFixture()
    attaching.api.subscription.duringAttach = { attaching.watch.cancel() }
    attaching.start()
    check(attaching.api.subscription.invalidated && !attaching.api.subscription.attached,
      "cancel before source attachment prevents attachment afterward")
    check(attaching.events.isEmpty && attaching.api.subscription.detached, "cancel during attach cannot publish ready")
    let blocked = WatchFixture()
    blocked.start()
    blocked.api.duringAttribute = {
      blocked.watch.cancel()
      check(blocked.api.subscription.invalidated, "in-flight AX query cannot delay local source invalidation")
      check(!blocked.api.subscription.detached, "in-flight query retains context until returning to original runloop")
    }
    blocked.watch.check { check(!$0, "cancelled in-flight validation cannot permit sample") }
    blocked.executor.drain()
    check(blocked.api.subscription.invalidated && !blocked.api.subscription.detached,
      "source stays invalid while original-runloop cleanup is queued")
    blocked.executor.drain()
    check(blocked.api.subscription.detached, "returning query permits original-runloop teardown")
    let f = WatchFixture()
    f.start()
    f.send(f.api.child)
    f.watch.cancel()
    f.api.queries = []
    f.send(f.api.child)
    f.executor.drain()
    check(f.events == ["ready", "changed"] && f.api.queries.isEmpty, "late callbacks fenced after already-delivered dirty event")
    check(f.api.subscription.detached && f.executor.finished, "cancel retires observer executor")
    f.watch.cancel()
  default: check(false, "unknown fixture scenario")
  }
}

private final class RevisionFixture {
  let api = FakeAX()
  let executor = ManualAXExecutor()
  var secure = false
  var ended = 0
  var exited: (() -> Void)?
  var exitCancelled = false
  lazy var revision = WindowAXRevision(pid: 42, api: api, executor: executor,
    secureInput: { [unowned self] in secure },
    watchExit: { [unowned self] exit in exited = exit; return { [unowned self] in exitCancelled = true } })
  init() {
    api.roles["focus"] = "AXTextArea"
    api.subroles["focus"] = .absent
  }
  func start() { revision.start { [unowned self] in ended += 1 }; executor.drain() }
  func probe(_ window: UInt32 = 7) -> AXRevisionProbe? {
    var result: AXRevisionProbe?
    var answered = 0
    revision.probe(window: window) { result = $0; answered += 1 }
    executor.drain()
    check(answered == 1, "a probe answers once")
    return result
  }
}

private final class ThreadEnd {
  let done: DispatchSemaphore
  init(_ done: DispatchSemaphore) { self.done = done }
  deinit { done.signal() }
}

private func runRevisionFixture(_ scenario: String) {
  switch scenario {
  case "revision-count":
    let f = RevisionFixture()
    check(f.probe() == nil, "no answer before start")
    f.start()
    check(f.api.subscription.attached, "observer attached")
    for name in WindowAXWatch.required + WindowAXRevision.extra {
      check(f.api.subscription.registered.contains(name), "subscribed to \(name)")
    }
    check(f.probe()?.count == 0, "starts at zero")
    f.api.queries = []
    for element in [f.api.child, f.api.foreignChild, f.api.app, f.api.mystery] { f.api.receive?(element, "AXValueChanged") }
    f.api.receive?(f.api.window, "AXUIElementDestroyed")
    check(f.api.queries.isEmpty, "counting makes no accessibility request")
    check(f.probe()?.count == 5, "every notification counts, whatever it names")
  case "revision-doubt":
    let f = RevisionFixture()
    f.start()
    let first = f.probe()
    check(first != nil && f.probe()?.focus == first?.focus, "the same focus keeps its number")
    f.api.focusOverride = "button"
    check(f.probe().map { $0.focus != first?.focus } == true, "another focus has another number")
    f.api.focusOverride = nil
    for (why, doubt, undo) in [
      ("secure input", { f.secure = true }, { f.secure = false }),
      ("lost trust", { f.api.permission = false }, { f.api.permission = true }),
      ("another owner", { f.api.owner = 43 }, { f.api.owner = 42 }),
      ("no focus", { f.api.noFocus = true }, { f.api.noFocus = false }),
      ("secure focus", { f.api.subroles["focus"] = .string("AXSecureTextField") }, { f.api.subroles["focus"] = .absent }),
      ("unknown focus", { f.api.roles["focus"] = "AXUnknown" }, { f.api.roles["focus"] = "AXTextArea" }),
      ("text field without subrole", { f.api.roles["focus"] = "AXTextField" }, { f.api.roles["focus"] = "AXTextArea" }),
      ("unreadable focus", { f.api.cannotComplete = true }, { f.api.cannotComplete = false }),
    ] as [(String, () -> Void, () -> Void)] {
      doubt()
      check(f.probe() == nil, why + " gives no answer")
      undo()
      check(f.probe() != nil, "an answer again after " + why)
    }
  case "revision-ends":
    let refused = RevisionFixture()
    refused.api.subscription.failNotification = "AXLayoutChanged"
    refused.start(); refused.executor.drain()
    check(refused.ended == 1 && refused.api.subscription.detached && refused.executor.finished, "a missing required notification ends it")
    check(refused.probe() == nil, "an ended observer answers nothing")
    let optional = RevisionFixture()
    optional.api.subscription.unsupportedOptional = Set(WindowAXRevision.extra)
    optional.start()
    check(optional.probe() != nil, "optional notifications may be missing")
    let exited = RevisionFixture()
    exited.start(); exited.exited?(); exited.executor.drain()
    check(exited.ended == 1 && exited.exitCancelled && exited.api.subscription.detached, "process exit ends it")
    let stopped = RevisionFixture()
    stopped.start(); stopped.revision.stop()
    check(stopped.api.subscription.invalidated, "stop fences callbacks at once")
    stopped.executor.drain(); stopped.revision.stop(); stopped.executor.drain()
    check(stopped.ended == 0 && stopped.executor.finished, "stop is quiet and happens once")
    let early = RevisionFixture()
    early.revision.start {}; early.revision.stop(); early.executor.drain()
    check(early.executor.finished && !early.api.subscription.attached, "stop before setup leaves nothing attached")
  case "revision-runloop":
    // The real thread: a stop that lands while a probe drains must still end the thread.
    for round in 0..<20 {
      let api = FakeAX()
      api.roles["focus"] = "AXTextArea"; api.subroles["focus"] = .absent
      let done = DispatchSemaphore(value: 0)
      var marked = false
      api.duringObserver = { Thread.current.threadDictionary["end"] = ThreadEnd(done); marked = true }
      let revision = WindowAXRevision(pid: 42, api: api, executor: WindowAXRunLoop(), secureInput: { false },
        watchExit: { _ in {} })
      var stopInside = false
      api.duringAttribute = { if stopInside { stopInside = false; revision.stop() } }
      revision.start {}
      let ready = DispatchSemaphore(value: 0)
      var answer: AXRevisionProbe?
      revision.probe(window: 7) { answer = $0; ready.signal() }
      check(ready.wait(timeout: .now() + 5) == .success && answer != nil && marked, "a live probe answers")
      stopInside = true
      revision.probe(window: 7) { answer = $0; ready.signal() }
      check(ready.wait(timeout: .now() + 5) == .success && answer == nil, "a probe that saw the end answers nothing")
      check(done.wait(timeout: .now() + 5) == .success, "the observer thread ends (round \(round))")
    }
  default: check(false, "unknown revision scenario")
  }
}

@main
private struct WindowAXFixture {
  static func main() {
    let scenario = CommandLine.arguments[1]
    if scenario == "manifest" {
      let text = manifest(["org.goat.fixture", "org.goat.한글"])
      check(NativeManifest(text: text)?.permits(bundleID: "org.goat.fixture") == true, "generated manifest grants exact app/tool")
      check(NativeManifest(text: text)?.permits(bundleID: "org.goat") == false, "no app prefix expansion")
      check(NativeManifest(text: manifest(["org.goat.caf\u{e9}"]))?.permits(bundleID: "org.goat.cafe\u{301}") == false,
        "bundle ceiling does not normalize distinct identifiers")
      check(NativeManifest(text: text)?.permits(bundleID: "org.goat.fixture", tool: "click") == false, "no tool expansion")
      check(NativeManifest(text: manifest([]))?.permits(bundleID: "org.goat.fixture") == false, "empty apps deny")
      check(NativeManifest(text: manifest(["org.goat.fixture"], tools: []))?.permits(bundleID: "org.goat.fixture") == false, "empty tools deny")
      for bad in [text.replacingOccurrences(of: "version: 3", with: "version: 4"),
        text.replacingOccurrences(of: "display: true", with: "display: false"),
        text + "allow:\n  tools:\n    - \"click\"\n",
        text.replacingOccurrences(of: "\"org.goat.fixture\"", with: "*all"),
        text.replacingOccurrences(of: "\"get_window_state\"", with: "[get_window_state]"),
        String(repeating: " ", count: 1_048_577)] {
        check(NativeManifest(text: bad) == nil, "unknown manifest format denies")
      }
      check(NativeManifest(text: manifest((0..<1000).map { "org.goat.fixture\($0)" })) != nil, "normal generated app ceiling fits")
    } else if scenario.hasPrefix("revision-") {
      runRevisionFixture(scenario)
    } else {
      runObserverFixture(scenario)
    }
    print("PASS \(scenario)")
  }
}
