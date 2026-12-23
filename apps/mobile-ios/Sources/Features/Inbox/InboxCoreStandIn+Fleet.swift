#if !canImport(GoatClientCore)
import Foundation

// The joined list (fleet.rs, record.rs) and the open requests of a thread (matcher.rs). See InboxCoreStandIn.swift.

private typealias Wire = [String: Any]

private func words(_ value: Any?) -> String? {
    guard let text = (value as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else { return nil }
    return text
}

private func isHooks(_ kind: Any?) -> Bool { ["codex-hooks", "codex_hooks"].contains(words(kind)?.lowercased()) }

private func approvalDecisions(_ options: Any?) -> [String] {
    ((options as? [Any]) ?? []).compactMap { option in
        guard let option = option as? Wire, option["label"] is String else { return nil }
        return option["decision"] as? String
    }
}

private func jsonArray(_ json: String) throws -> [Any] {
    guard json.utf8.count <= 32 * 1024 * 1024 else { throw FfiInboxListError.TooLarge(maxBytes: 32 * 1024 * 1024) }
    guard let list = try? JSONSerialization.jsonObject(with: Data(json.utf8)) as? [Any] else { throw FfiInboxListError.InvalidJson(reason: "not a list") }
    return list
}

private func json(_ value: Any) -> String {
    (try? JSONSerialization.data(withJSONObject: value, options: [.sortedKeys])).map { String(decoding: $0, as: UTF8.self) } ?? ""
}

extension FfiInboxRequestKind {
    /// nil for a usage limit, which is never an Inbox request.
    init?(wire: String) {
        switch wire {
        case "approval", "permission": self = .approval
        case "question", "user_input": self = .question
        case "decision": self = .decision
        case "resend": self = .resend
        case "signin": self = .signin
        case "secret": self = .secret
        case "handoff": self = .handoff
        case "usage_limit": return nil
        default: self = .unsupported
        }
    }
}

private struct InboxRecord: Equatable {
    var itemID: String, threadID: String, requestID: String?, title: String, createdAt: String
    var machineNode: String?, machineName: String?, readiness: FfiInboxReadiness, facts: FfiInboxRequestFacts, routedToParent: Bool

    /// nil for an item that is no open Inbox request.
    init?(_ value: Any) {
        guard let wire = value as? Wire, let id = words(wire["id"]), (words(wire["status"]) ?? "open") == "open",
              let projected = WireInboxItemProjection.project(wire), var kind = FfiInboxRequestKind(wire: projected.kind) else { return nil }
        let pending = wire["pending"] as? Wire, approval = pending?["approval"] as? Wire
        let asksQuestions = (pending?["questions"] as? [Any])?.isEmpty == false
        if projected.kind == "unknown", words(wire["kind"]) == nil {
            if asksQuestions { kind = .question } else if approval != nil { kind = .approval }
        }
        (itemID, threadID) = (id, words(projected.threadID) ?? "")
        requestID = words(projected.requestID)
        // A durable decision's id holds its request id.
        if requestID == id, !threadID.isEmpty,
           let prefix = ["pending:\(threadID):", "decision:\(threadID):"].first(where: id.hasPrefix), id.count > prefix.count {
            requestID = String(id.dropFirst(prefix.count))
        }
        if requestID.map(inboxIsOwnerOnlyRequest(requestId:)) == true || isHooks(approval?["kind"]) {
            readiness = .ownerOnly
        } else if kind == .unsupported || threadID.isEmpty {
            readiness = .unsupported
        } else {
            readiness = projected.isLiveAnswerable && kind != .secret && (kind != .question || asksQuestions) ? .ready : .needsLoading
        }
        (title, createdAt) = (words(wire["title"]) ?? "", words(wire["createdAt"]) ?? "")
        let machine = wire["machine"] as? Wire
        (machineNode, machineName) = (words(machine?["nodeId"]), words(machine?["name"]))
        facts = FfiInboxRequestFacts(
            kind: kind, approvalDecisions: approvalDecisions(approval?["options"]),
            hasOptions: (wire["options"] as? [Any])?.isEmpty == false, secretKind: nil
        )
        routedToParent = words(wire["routedTo"]) == "parent"
    }
}

/// One record as one computer lists it.
private struct InboxView {
    let environmentID: String, ownerID: String, record: InboxRecord

    var isDirect: Bool { ownerID == environmentID }
    var isWhole: Bool { record.readiness == .ready }
    var key: String {
        ([ownerID, record.threadID] + (record.requestID.map { [$0] } ?? ["", record.itemID])).joined(separator: "\u{1F}")
    }

    func isSameAsk(_ other: InboxView) -> Bool {
        ownerID == other.ownerID && record.threadID == other.record.threadID && record.facts.kind == other.record.facts.kind
    }

    /// The better record of one request: a whole one, then the asking computer's own, then a fixed order.
    func isBetter(than other: InboxView) -> Bool {
        if isWhole != other.isWhole { return isWhole }
        if isDirect != other.isDirect { return isDirect }
        return (environmentID, record.itemID) < (other.environmentID, other.record.itemID)
    }

    /// A summary that another record already covers.
    func isCovered(by all: [InboxView]) -> Bool {
        !isDirect && !isWhole && all.contains { other in
            (other.isDirect && other.ownerID == ownerID && other.record.threadID == record.threadID)
                || (record.requestID == nil && isSameAsk(other) && (other.record.requestID != nil || other.isBetter(than: self)))
        }
    }
}

final class InboxFleetHandle: @unchecked Sendable {
    private let lock = NSLock()
    private var computers: [String: FfiInboxComputer] = [:]
    private var lists: [String: [InboxRecord]] = [:]

    func setComputers(computers next: [FfiInboxComputer]) -> Bool {
        let next = Dictionary(next.filter { !$0.environmentId.isEmpty }.map { ($0.environmentId, $0) }) { $1 }
        return lock.withLock { defer { computers = next }; return computers != next }
    }

    func applyList(environmentId: String, itemsJson: String) throws -> FfiInboxListReport {
        let records = try jsonArray(itemsJson).compactMap(InboxRecord.init)
        return lock.withLock {
            defer { lists[environmentId] = records }
            return FfiInboxListReport(changed: lists[environmentId] != records, listed: UInt32(records.count))
        }
    }

    func removeComputer(environmentId: String) -> Bool {
        lock.withLock {
            let (computer, list) = (computers.removeValue(forKey: environmentId), lists.removeValue(forKey: environmentId))
            return computer != nil || list != nil
        }
    }

    func rows() -> [FfiInboxRow] {
        lock.withLock {
            let all = views(connected: true)
            var best: [String: InboxView] = [:]
            for view in all where !view.isCovered(by: all) {
                if let kept = best[view.key], !view.isBetter(than: kept) { continue }
                best[view.key] = view
            }
            return best.values.map(row).sorted { ($1.createdAt, $0.itemId, $0.key) < ($0.createdAt, $1.itemId, $1.key) }
        }
    }

    func find(wanted: FfiInboxRequestRef) throws -> FfiInboxRow { try lock.withLock { try findLocked(wanted) } }

    func answerTarget(wanted: FfiInboxRequestRef, loadedRequestId: String?) throws -> FfiInboxAnswerTarget {
        let loaded = given(loadedRequestId), asked = given(wanted.requestId), item = given(wanted.itemId)
        if [loaded, asked, item].contains(where: { $0.map(inboxIsOwnerOnlyRequest(requestId:)) == true }) { throw FfiInboxAnswerRefusal.OwnerOnly }
        let row = try find(wanted: wanted)
        if let loaded, let asked, loaded != asked { throw FfiInboxAnswerRefusal.RequestChanged }
        if row.readiness == .ownerOnly { throw FfiInboxAnswerRefusal.OwnerOnly }
        if row.readiness == .unsupported { throw FfiInboxAnswerRefusal.Unsupported }
        let isNamed = loaded != nil || asked != nil || item == row.itemId || item == row.requestId
        if !isNamed || (row.readiness == .needsLoading && loaded == nil) { throw FfiInboxAnswerRefusal.NeedsLoading }
        if let listed = row.requestId, let loaded, listed != loaded { throw FfiInboxAnswerRefusal.RequestChanged }
        guard let request = row.requestId ?? loaded else { throw FfiInboxAnswerRefusal.NeedsLoading }
        return FfiInboxAnswerTarget(
            environmentId: row.routeEnvironmentId, machine: row.routeMachine, threadId: row.threadId, requestId: request, key: row.key,
            isConnected: row.isConnected
        )
    }

    private func given(_ id: String?) -> String? { id.flatMap { $0.isEmpty ? nil : $0 } }
    private func isConnected(_ id: String) -> Bool { computers[id]?.isConnected ?? (lists[id] != nil) }

    private func environment(of node: String) -> String? {
        computers.values.filter { $0.environmentId == node || $0.nodeId == node }.map(\.environmentId).min()
    }

    private func views(connected: Bool) -> [InboxView] {
        lists.keys.sorted().filter { isConnected($0) == connected }.flatMap { id in
            (lists[id] ?? []).map { record in
                InboxView(environmentID: id, ownerID: record.machineNode.map { environment(of: $0) ?? $0 } ?? id, record: record)
            }
        }
    }

    private func row(_ view: InboxView) -> FfiInboxRow {
        let record = view.record, isDirectRoute = view.isDirect || isConnected(view.ownerID)
        let route = isDirectRoute ? view.ownerID : view.environmentID
        return FfiInboxRow(
            key: view.key, environmentId: view.environmentID, itemId: record.itemID, ownerId: view.ownerID,
            ownerName: given(computers[view.ownerID]?.name) ?? record.machineName, threadId: record.threadID, requestId: record.requestID,
            title: record.title, createdAt: record.createdAt, readiness: record.readiness, revision: record.createdAt + "\u{1F}" + record.title,
            facts: record.facts, routedToParent: record.routedToParent, routeEnvironmentId: route,
            routeMachine: isDirectRoute ? nil : record.machineNode.map { FfiInboxMachineRef(nodeId: $0, name: record.machineName ?? $0) },
            isConnected: isConnected(route)
        )
    }

    private func findLocked(_ wanted: FfiInboxRequestRef) throws -> FfiInboxRow {
        let isPlaced = given(wanted.environmentId) != nil || given(wanted.threadId) != nil
        var row: FfiInboxRow
        do {
            row = try find(in: views(connected: true), wanted)
            // The id alone may also name a request of a computer that is away.
            if !isPlaced {
                do {
                    let away = try find(in: views(connected: false), wanted)
                    if (away.ownerId, away.threadId) != (row.ownerId, row.threadId) { throw FfiInboxAnswerRefusal.Ambiguous }
                } catch FfiInboxAnswerRefusal.NotFound {}
            }
        } catch FfiInboxAnswerRefusal.NotFound {
            row = try find(in: views(connected: false), wanted)
        }
        if let asked = given(wanted.requestId), let listed = row.requestId, asked != listed { throw FfiInboxAnswerRefusal.RequestChanged }
        return row
    }

    private func find(in all: [InboxView], _ wanted: FfiInboxRequestRef) throws -> FfiInboxRow {
        let remote = wanted.threadId.flatMap(LiveGoatCoreClient.parseRemoteThreadPrefix)
        let thread = given(remote?.rawThreadID ?? wanted.threadId)
        let owner = remote.map { environment(of: $0.nodeID) ?? $0.nodeID }
        let fitting = all.filter { (thread == nil || $0.record.threadID == thread) && (owner == nil || $0.ownerID == owner) }
        let item = given(wanted.itemId), byItem = item == nil ? [] : fitting.filter { $0.record.itemID == item }
        var found: [InboxView] = []
        if let request = given(wanted.requestId) {
            found = fitting.filter { view in
                let prefix = item.flatMap { item in ["pending:", "decision:"].first(where: item.hasPrefix) }
                return view.record.requestID == request && (prefix == nil || item?.hasPrefix(prefix! + view.record.threadID + ":") == true)
            }
            // The item of a summary without a request id: its thread named the request.
            if found.isEmpty { found = byItem.filter { $0.record.requestID == nil } }
        } else if let item {
            found = byItem.isEmpty ? fitting.filter { $0.record.requestID == item } : byItem
        }
        if let place = given(wanted.environmentId) {
            let asked = environment(of: place) ?? place
            let near = Set(found.filter { $0.environmentID == asked || $0.ownerID == asked }.map(\.key))
            if !near.isEmpty || thread == nil { found.removeAll { !near.contains($0.key) } }
        }
        // A summary without a request id leads to the one request it can stand for.
        let keys = Set(found.map { view in
            let named = Set(all.filter { view.record.requestID == nil && $0.record.requestID != nil && view.isSameAsk($0) }.map(\.key))
            return named.count == 1 ? named.first! : view.key
        })
        if keys.count > 1 { throw FfiInboxAnswerRefusal.Ambiguous }
        guard let best = all.filter({ $0.key == keys.first }).min(by: { $0.isBetter(than: $1) }) else { throw FfiInboxAnswerRefusal.NotFound }
        return row(best)
    }
}

// MARK: The open requests of a thread

func inboxMatchRequest(listed: FfiInboxListedRequest, open: [FfiInboxOpenRequest], keeping: String?, answered: [String]) -> String? {
    func oneLine(_ text: String) -> String { text.split(whereSeparator: \.isWhitespace).joined(separator: " ") }
    let waiting = open.filter { !answered.contains($0.requestId) }
    if let id = listed.requestId, !id.isEmpty { return waiting.first { $0.requestId == id }?.requestId }
    let sameKind = waiting.filter { $0.kind == listed.kind }, said = listed.words.map(oneLine).filter { !$0.isEmpty }
    func saysSame(_ text: String) -> Bool {
        said.contains { words in
            if words == text { return true }
            let start = words.hasSuffix("…") ? oneLine(String(words.dropLast())) : ""
            return !start.isEmpty && text.hasPrefix(start)
        }
    }
    return (sameKind.first { $0.requestId == keeping } ?? sameKind.last { $0.texts.map(oneLine).contains(where: saysSame) } ?? sameKind.last)?.requestId
}

func inboxOpenRequests(linesJson: String) throws -> [FfiInboxOpenRequest] {
    func order(_ line: Wire) -> UInt64 { (line["seq"] as? NSNumber)?.uint64Value ?? .max }
    let lines = try jsonArray(linesJson).compactMap { $0 as? Wire }.enumerated()
        .sorted { (order($0.element), $0.offset) < (order($1.element), $1.offset) }.map(\.element)
    var open: [Wire] = [], items: [(run: String, id: String, item: Wire)] = []
    for line in lines {
        switch line["type"] as? String {
        case "checkpoint":
            guard let listed = (line["fold"] as? Wire)?["openRequests"] else { continue }
            open = ((listed as? [Any]) ?? []).compactMap { $0 as? Wire }.filter { words($0["requestId"]) != nil }
        case "request.opened", "request_opened":
            guard let id = words(line["requestId"]), !open.contains(where: { words($0["requestId"]) == id }) else { continue }
            open.append(line)
        case "request.resolved", "request_resolved":
            open.removeAll { words($0["requestId"]) == words(line["requestId"]) }
        case "item.completed", "item_completed":
            guard let item = line["item"] as? Wire, let id = item["id"] as? String else { continue }
            items.append((line["runId"] as? String ?? "", id, item))
        default: continue
        }
    }
    return open.compactMap { readOpenRequest($0, items) }
}

private func readOpenRequest(_ line: Wire, _ items: [(run: String, id: String, item: Wire)]) -> FfiInboxOpenRequest? {
    guard let id = words(line["requestId"]), let kind = FfiInboxRequestKind(wire: words(line["kind"]) ?? "") else { return nil }
    let run = words(line["runId"]) ?? "", itemID = words(line["itemId"]) ?? ""
    let item = line["item"] as? Wire ?? items.last { $0.id == itemID && (run.isEmpty || $0.run == run) }?.item
    let secret = line["secret"] as? Wire ?? item?["secret"] as? Wire, handoff = line["handoff"] as? Wire ?? item?["handoff"] as? Wire
    var questions = item?["questions"] as? [Any] ?? []
    if questions.isEmpty { questions = line["restartQuestions"] as? [Any] ?? [] }
    let hasOptions = (line["options"] as? [Any])?.isEmpty == false
    let asked = questions.compactMap { $0 as? Wire }.map { words($0["question"]) ?? words($0["header"]) ?? "" }
    var texts: [String] = []
    let said: [String?] = [words(line["summary"]), words(line["context"]), words(item?["prompt"]), asked.joined(separator: "\n")]
    let named: [String?] = [words(secret?["label"]), words(handoff?["title"])]
    for text in said + asked + named {
        if let text, !text.isEmpty, !texts.contains(text) { texts.append(text) }
    }
    // A request outside a run, and an agent's own, has no item. Its line is all there is.
    let lineIsAll = run.isEmpty || words(line["origin"]) == "agent"
    let isWhole = switch kind {
    case .resend, .signin: true
    case .question: !questions.isEmpty || ((lineIsAll || hasOptions) && !texts.isEmpty)
    case .decision: hasOptions || (lineIsAll && !texts.isEmpty)
    case .approval: !texts.isEmpty && (item != nil || lineIsAll || words(line["context"]) != nil)
    case .secret: words(secret?["kind"]) != nil
    case .handoff: handoff != nil
    case .unsupported: false
    }
    let isLive = [line, item].allSatisfy { ["live", nil].contains(words($0?["responseCapability"])) }
    let readiness: FfiInboxReadiness = if isHooks(item?["requestKind"]) || inboxIsOwnerOnlyRequest(requestId: id) { .ownerOnly }
        else if kind == .unsupported || !isLive { .unsupported } else if isWhole { .ready } else { .needsLoading }
    var decisions = approvalDecisions(item?["options"])
    if line["codeCellApproval"] is Wire {
        let oneCall = ["accept", "decline", "cancel"]
        decisions = decisions.filter(oneCall.contains)
        if decisions.isEmpty { decisions = oneCall }
    }
    return FfiInboxOpenRequest(
        requestId: id, kind: kind, texts: texts,
        facts: FfiInboxRequestFacts(kind: kind, approvalDecisions: decisions, hasOptions: hasOptions, secretKind: words(secret?["kind"])),
        readiness: readiness, openedJson: json(line), itemJson: item.map(json)
    )
}
#endif
