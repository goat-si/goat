import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Shared zero-allocation UTF-8 RFC3339 timestamp parser delegating directly to
/// `RFC3339FastParser` with a single `NSLock`-guarded fallback formatter for exotic ISO8601 inputs.
enum ThreadRFC3339Parser {
    private final class LockedFallbackFormatters: @unchecked Sendable {
        private let lock = NSLock()
        private let fractional = ISO8601DateFormatter()
        private let plain = ISO8601DateFormatter()
        init() {
            fractional.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
            plain.formatOptions = [.withInternetDateTime]
        }
        func parseMs(_ value: String) -> Int64? {
            lock.withLock {
                (fractional.date(from: value) ?? plain.date(from: value)).map { Int64(($0.timeIntervalSince1970 * 1000.0).rounded()) }
            }
        }
    }

    private static let fallback = LockedFallbackFormatters()
    private static let perfLock = NSLock()
    private nonisolated(unsafe) static var _perfFallbackCalls: Int = 0

    static var perfFallbackFormatterCalls: Int { perfLock.withLock { _perfFallbackCalls } }
    static func resetPerfCountersForTesting() { perfLock.withLock { _perfFallbackCalls = 0 } }
    static func parseDate(_ raw: String?) -> Date? { parseMs(raw).map { Date(timeIntervalSince1970: Double($0) / 1000.0) } }

    static func parseMs(_ raw: String?) -> Int64? {
        guard let raw, !raw.isEmpty else { return nil }
        if let fast = RFC3339FastParser.parseEpochMs(raw) { return fast }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        perfLock.withLock { _perfFallbackCalls &+= 1 }
        return fallback.parseMs(trimmed)
    }
}

// MARK: - Wire Feed, Thread Page (R-17C) & ReplayGap/Backfill (R-17B) DTOs

enum WireFeedRowDeliveryState: String, Sendable, Equatable { case queued, sending, sent, delivered, read, failed }
struct WireFeedReadReceiptRow: Sendable, Equatable { let id: String; let isUser: Bool; let delivery: WireFeedRowDeliveryState }

struct WireClassifiedLogLine: Sendable, Equatable {
    let seq: UInt64?; let rawType: String; let eventKind: String; let role: String?
    let isHuman: Bool; let clearsAssistantStreaming: Bool; let suppressedPlaceholder: Bool; let mirrorDedupKey: String?
}

struct WireProjectedFoldedTurn: Sendable, Equatable {
    let turnIndex: UInt32; let runID: String; let fromSeq: UInt64; let toSeq: UInt64
    let omittedItems: UInt32; let omittedBytes: UInt64; let durationMs: UInt64?
}

struct WireProjectedNativeAgent: Sendable, Equatable {
    let subagentID: String; let driverDisplayID: String; let runID: String; let status: String; let title: String?; let task: String?
}

struct WireProjectedThreadCaughtUp: Sendable, Equatable {
    let machineNodeID: String?; let threadID: String; let activeRunID: String?
    let foldedTurns: [WireProjectedFoldedTurn]; let nativeAgents: [WireProjectedNativeAgent]; let hasFold: Bool
}

struct WireReplayGap: Sendable, Equatable {
    let fromSeq: UInt64; let toSeq: UInt64; let omittedCount: UInt64; let cursorEpoch: String; let cursorSeq: UInt64
}

struct WireThreadBackfillState: Sendable, Equatable {
    let environmentID: String; let threadID: String; let cursorEpoch: String; let cursorSeq: UInt64
    let replayGap: WireReplayGap?; let inFlightReqID: String?; let lastError: String?; let hasOlder: Bool
}

struct WireHistoryBackfillCommand: Sendable, Equatable {
    let reqID: String; let threadID: String; let machineNodeID: String?; let machineName: String?
    let fromSeq: UInt64; let beforeSeq: UInt64; let limit: UInt32; let maxBytes: UInt32?; let wireJSON: String
}

struct WireHistoryBackfillApplyResult: Sendable, Equatable {
    let applied: Bool; let threadID: String; let reqID: String; let lineCount: UInt32
    let hasMore: Bool; let nextBeforeSeq: UInt64?; let replayGap: WireReplayGap?; let hasOlder: Bool
}

/// Thin Swift facade over Rust `R-17C` (`wire_project_thread_page_json`), `LANE-RS-9`
/// (`wire_classify_log_line`, `wire_project_thread_caught_up_json`), and `LANE-RS-8` feed rules.
enum MobileWireFeedBridge {
    static func isNoReplySuppressed(_ raw: String, bot: Bool = false) -> Bool {
        #if canImport(GoatClientCore)
        let text = raw
        #else
        let text = bot ? InlineMarkScanner.strip(ThreadLeafDirectives.strip(raw, streaming: false)) : raw
        #endif
        // A coding thread may be asked to print a literal heartbeat.
        if text.localizedCaseInsensitiveContains("HEARTBEAT_OK") {
            let bare = text.trimmingCharacters(in: CharacterSet(charactersIn: "`\"'()*[]<>_.-—–!…。~“”‘’ \t\r\n"))
            if bare.uppercased() == "HEARTBEAT_OK" { return bot }
        }
        #if canImport(GoatClientCore)
        return GoatClientCore.isNoReplySuppressed(text: text)
        #else
        let stripped = stripMarkerWrappers(text.trimmingCharacters(in: .whitespacesAndNewlines))
        guard !stripped.isEmpty else { return false }
        let upper = stripped.uppercased()
        return ThreadAssistantReplyFallback.isWholePlaceholder(text, bot: bot) || upper == "[SILENT]"
            || upper.hasPrefix("[SILENT]") || stripped == "No response." || stripped == "(응답 없음)"
        #endif
    }

    static func couldBeNoReplySuppressedPrefix(_ text: String) -> Bool {
        #if canImport(GoatClientCore)
        return GoatClientCore.couldBeNoReplySuppressedPrefix(text: text)
        #else
        if isNoReplySuppressed(text, bot: true) { return true }
        let stripped = stripMarkerWrappers(text.trimmingCharacters(in: .whitespacesAndNewlines)).uppercased()
            .trimmingCharacters(in: CharacterSet(charactersIn: "*~>`\"'“”‘’ "))
        guard !stripped.isEmpty, stripped.utf8.count <= 64 else { return false }
        return ["NO_REPLY", "HEARTBEAT_OK", "NO_REPORT", "[SILENT]", "NOTHING_TO_DO", "NO RESPONSE.", "(응답 없음)"].contains { $0.hasPrefix(stripped) }
        #endif
    }

    static func resolveLatestReadUserRowID(rows: [WireFeedReadReceiptRow]) -> String? {
        #if canImport(GoatClientCore)
        let ffiRows = rows.map { row in
            let delivery: FfiFeedRowDeliveryState = switch row.delivery {
            case .queued: .queued; case .sending: .sending; case .sent: .sent
            case .delivered: .delivered; case .read: .read; case .failed: .failed
            }
            return FfiFeedReadReceiptRow(id: row.id, isUser: row.isUser, delivery: delivery)
        }
        return GoatClientCore.resolveLatestReadUserRowId(rows: ffiRows)
        #else
        return rows.last(where: { $0.isUser && $0.delivery == .read && !$0.id.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty })?.id
        #endif
    }

    static func joinAssistantTurnSegments(_ segments: [String]) -> String {
        #if canImport(GoatClientCore)
        return GoatClientCore.joinAssistantTurnSegments(segments: segments)
        #else
        return segments.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty && !isNoReplySuppressed($0) }.joined(separator: "\n\n")
        #endif
    }

    /// Projects raw `HostFrame::Page` JSON through canonical Rust `R-17C` `wire_project_thread_page_json`.
    static func projectThreadPageJSON(
        rawPageJSON: String, activeMarkdownOverride: String? = nil,
        includeWorkItems: Bool = false, order: String = "chronological", suppressPlaceholders: Bool = true
    ) throws -> String? {
        #if canImport(GoatClientCore)
        var opts: [String: Any] = ["includeWorkItems": includeWorkItems, "order": order, "suppressPlaceholders": suppressPlaceholders]
        if let activeMarkdownOverride { opts["activeMarkdownOverride"] = activeMarkdownOverride }
        return try GoatClientCore.wireProjectThreadPageJson(rawPageJson: rawPageJSON, optionsJson: LiveGoatCoreClientProjections.encodeJSON(opts))
        #else
        _ = (rawPageJSON, activeMarkdownOverride, includeWorkItems, order, suppressPlaceholders)
        return nil
        #endif
    }

    static func classifyLogLine(lineJSON: String, inheritedInputRolesJSON: String? = nil) throws -> WireClassifiedLogLine {
        #if canImport(GoatClientCore)
        let p = try GoatClientCore.wireClassifyLogLine(lineJson: lineJSON, inheritedInputRolesJson: inheritedInputRolesJSON)
        return WireClassifiedLogLine(
            seq: p.seq, rawType: p.rawType, eventKind: p.eventKind, role: p.role,
            isHuman: p.isHuman, clearsAssistantStreaming: p.clearsAssistantStreaming,
            suppressedPlaceholder: p.suppressedPlaceholder, mirrorDedupKey: p.mirrorDedupKey
        )
        #else
        guard let obj = LiveGoatCoreClientProjections.parseJSONObject(lineJSON) else {
            throw GoatCoreError.rpcFailure(message: "Invalid log line JSON.")
        }
        return classifyLogLineFallback(obj, inheritedInputRoles: inheritedInputRolesJSON.flatMap(LiveGoatCoreClientProjections.parseJSONObject))
        #endif
    }

    static func classifyLogLine(entry: [String: Any], inheritedInputRolesJSON: String? = nil) -> WireClassifiedLogLine {
        #if canImport(GoatClientCore)
        if let projected = try? classifyLogLine(lineJSON: LiveGoatCoreClientProjections.encodeJSON(entry), inheritedInputRolesJSON: inheritedInputRolesJSON) {
            return projected
        }
        return WireClassifiedLogLine(
            seq: LiveGoatCoreClientProjections.uint64Value(entry["seq"]),
            rawType: ((entry["type"] as? String) ?? (entry["role"] as? String) ?? "").lowercased(),
            eventKind: "other", role: nil, isHuman: false,
            clearsAssistantStreaming: false, suppressedPlaceholder: false, mirrorDedupKey: nil
        )
        #else
        return classifyLogLineFallback(entry, inheritedInputRoles: inheritedInputRolesJSON.flatMap(LiveGoatCoreClientProjections.parseJSONObject))
        #endif
    }

    static func projectThreadCaughtUp(rawJSON: String) -> WireProjectedThreadCaughtUp? {
        guard let rawOrig = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else { return nil }
        let fold = rawOrig["fold"] as? [String: Any], card = rawOrig["card"] as? [String: Any]
        let activeRunID = (fold?["activeRunId"] as? String)?.wireTrimmedNonEmpty ?? (card?["activeRunId"] as? String)?.wireTrimmedNonEmpty
        let rawAgents = decodeNativeAgents((rawOrig["nativeAgents"] as? [[String: Any]]) ?? (fold?["nativeAgents"] as? [[String: Any]]) ?? [])

        #if canImport(GoatClientCore)
        if let projectedJSON = try? GoatClientCore.wireProjectThreadCaughtUpJson(json: rawJSON),
           let root = LiveGoatCoreClientProjections.parseJSONObject(projectedJSON),
           let threadID = (root["threadId"] as? String)?.wireTrimmedNonEmpty {
            let rawByID = Dictionary(rawAgents.map { ($0.subagentID, $0) }, uniquingKeysWith: { first, _ in first })
            let rustAgents = decodeNativeAgents((root["nativeAgents"] as? [[String: Any]]) ?? [], fallbackByID: rawByID)
            return WireProjectedThreadCaughtUp(
                machineNodeID: ((root["machine"] as? [String: Any])?["nodeId"] as? String)?.wireTrimmedNonEmpty,
                threadID: threadID, activeRunID: activeRunID,
                foldedTurns: decodeFoldedTurns(root["foldedTurns"] as? [[String: Any]]),
                nativeAgents: rustAgents.isEmpty ? rawAgents : rustAgents,
                hasFold: (root["hasFold"] as? Bool) ?? (fold != nil)
            )
        }
        #endif
        guard let threadID = (rawOrig["threadId"] as? String)?.wireTrimmedNonEmpty else { return nil }
        return WireProjectedThreadCaughtUp(
            machineNodeID: ((rawOrig["machine"] as? [String: Any])?["nodeId"] as? String)?.wireTrimmedNonEmpty,
            threadID: threadID, activeRunID: activeRunID,
            foldedTurns: decodeFoldedTurns(rawOrig["foldedTurns"] as? [[String: Any]]),
            nativeAgents: rawAgents, hasFold: fold != nil
        )
    }

    private static func decodeFoldedTurns(_ rawList: [[String: Any]]?) -> [WireProjectedFoldedTurn] {
        (rawList ?? []).compactMap { obj in
            guard let runID = obj["runId"] as? String else { return nil }
            return WireProjectedFoldedTurn(
                turnIndex: UInt32(LiveGoatCoreClientProjections.uint64Value(obj["turnIndex"]) ?? 0), runID: runID,
                fromSeq: LiveGoatCoreClientProjections.uint64Value(obj["fromSeq"]) ?? 0,
                toSeq: LiveGoatCoreClientProjections.uint64Value(obj["toSeq"]) ?? 0,
                omittedItems: UInt32(LiveGoatCoreClientProjections.uint64Value(obj["omittedItems"]) ?? 0),
                omittedBytes: LiveGoatCoreClientProjections.uint64Value(obj["omittedBytes"]) ?? 0,
                durationMs: LiveGoatCoreClientProjections.uint64Value(obj["durationMs"])
            )
        }
    }

    private static func decodeNativeAgents(_ rawAgents: [[String: Any]], fallbackByID: [String: WireProjectedNativeAgent] = [:]) -> [WireProjectedNativeAgent] {
        rawAgents.compactMap { obj in
            guard let subID = obj["subagentId"] as? String, !subID.isEmpty else { return nil }
            let driver: String? = (obj["driver"] as? [String: Any]).flatMap {
                ($0["acpAgentId"] as? String)?.wireTrimmedNonEmpty ?? ($0["displayId"] as? String)?.wireTrimmedNonEmpty
                    ?? ($0["driverKind"] as? String)?.wireTrimmedNonEmpty ?? LiveThreadRuntimeStore.parseDriverString($0)
            } ?? LiveThreadRuntimeStore.parseDriverString(obj["driver"]) ?? fallbackByID[subID]?.driverDisplayID
            guard let driver else { return nil }
            let fb = fallbackByID[subID]
            return WireProjectedNativeAgent(
                subagentID: subID, driverDisplayID: driver,
                runID: (obj["runId"] as? String) ?? fb?.runID ?? "", status: (obj["status"] as? String) ?? fb?.status ?? "running",
                title: (obj["title"] as? String)?.wireTrimmedNonEmpty ?? (obj["prompt"] as? String)?.wireTrimmedNonEmpty ?? fb?.title,
                task: (obj["task"] as? String)?.wireTrimmedNonEmpty ?? (obj["progress"] as? String)?.wireTrimmedNonEmpty
                    ?? (obj["result"] as? String)?.wireTrimmedNonEmpty ?? (obj["prompt"] as? String)?.wireTrimmedNonEmpty ?? fb?.task
            )
        }
    }

    #if !canImport(GoatClientCore)
    private static func stripMarkerWrappers(_ value: String) -> String {
        var s = value
        while s.count >= 2, (s.hasPrefix("`") && s.hasSuffix("`")) || (s.hasPrefix("\"") && s.hasSuffix("\"")) || (s.hasPrefix("'") && s.hasSuffix("'")) {
            s = String(s.dropFirst().dropLast()).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        return s
    }

    private static func classifyLogLineFallback(_ entry: [String: Any], inheritedInputRoles: [String: Any]?) -> WireClassifiedLogLine {
        let seq = LiveGoatCoreClientProjections.uint64Value(entry["seq"])
        let rawType = ((entry["type"] as? String) ?? (entry["role"] as? String) ?? "").lowercased()
        func line(_ kind: String, _ role: String?, human: Bool = false, clears: Bool = false, suppressed: Bool = false) -> WireClassifiedLogLine {
            WireClassifiedLogLine(seq: seq, rawType: rawType, eventKind: kind, role: role, isHuman: human, clearsAssistantStreaming: clears, suppressedPlaceholder: suppressed, mirrorDedupKey: nil)
        }
        switch rawType {
        case "user.notified":
            let k = ((entry["kind"] as? String) ?? "").lowercased(), s = ((entry["source"] as? String) ?? "").lowercased()
            let notice = k == "notice" || s == "watchdog" || s == "routine" || (entry["stall"] as? [String: Any]) != nil
            return line("user_notified", notice ? "system" : "assistant", suppressed: isNoReplySuppressed((entry["text"] as? String) ?? ""))
        case "input.accepted":
            let nonHuman = LiveGoatCoreClientProjections.isNonHumanInput(entry)
            return line("input_accepted", nonHuman ? "system" : "human", human: !nonHuman, clears: !nonHuman)
        case "item.completed":
            let item = (entry["item"] as? [String: Any]) ?? [:], body = ((item["type"] as? String) ?? "").lowercased()
            if body == "user_message" {
                let id = (item["messageId"] as? String) ?? (item["id"] as? String) ?? ""
                let nonHuman = ((inheritedInputRoles?[id] as? [String: Any]).map { ($0["isHuman"] as? Bool) == false } ?? false) || LiveGoatCoreClientProjections.isNonHumanInput(item)
                return line("item_completed:user_message", nonHuman ? "system" : "human", human: !nonHuman, clears: !nonHuman)
            }
            if body == "assistant_message" {
                return line("item_completed:assistant_message", "assistant", suppressed: isNoReplySuppressed((item["text"] as? String) ?? ""))
            }
            let role = body == "dynamic_tool" ? "tool" : (["error", "system_notice", "workspace_preparation"].contains(body) ? "system" : "assistant")
            return line("item_completed:\(body)", role)
        case "request.opened", "request_opened": return line("request_opened", "system")
        case "request.resolved", "request_resolved": return line("request_resolved", "system")
        case "run.started", "run.finished": return line("run_lifecycle", "system")
        default: return line("other", nil)
        }
    }
    #endif
}

/// Thin Swift facade over Rust `R-17B` `ThreadSessionHandle` latest-first `replayGap` & bounded
/// `history_backfill` state machine (`#6886`).
final class WireThreadBackfillCoordinator: @unchecked Sendable {
    private static let tableLock = NSLock()
    private nonisolated(unsafe) static let byClient = NSMapTable<AnyObject, WireThreadBackfillCoordinator>.weakToStrongObjects()

    static func forClient(_ client: AnyObject) -> WireThreadBackfillCoordinator {
        tableLock.withLock {
            if let existing = byClient.object(forKey: client) { return existing }
            let created = WireThreadBackfillCoordinator(); byClient.setObject(created, forKey: client); return created
        }
    }

    #if canImport(GoatClientCore)
    private let handle = ThreadSessionHandle()
    private static func mapGap(_ g: FfiReplayGap) -> WireReplayGap {
        WireReplayGap(fromSeq: g.fromSeq, toSeq: g.toSeq, omittedCount: g.omittedCount, cursorEpoch: g.cursorEpoch, cursorSeq: g.cursorSeq)
    }
    private static func mapState(_ s: FfiThreadBackfillState) -> WireThreadBackfillState {
        WireThreadBackfillState(environmentID: s.environmentId, threadID: s.threadId, cursorEpoch: s.cursorEpoch, cursorSeq: s.cursorSeq, replayGap: s.replayGap.map(mapGap), inFlightReqID: s.inFlightReqId, lastError: s.lastError, hasOlder: s.hasOlder)
    }
    #else
    private struct Key: Hashable { let env: String; let thread: String }
    private struct Session { var epoch: String; var seq: UInt64; var gap: WireReplayGap?; var inFlight: String?; var machine: String?; var lastError: String?; var hasOlder: Bool }
    private let lock = NSLock()
    private var sessions: [Key: Session] = [:]
    private static func snapshot(_ k: Key, _ s: Session) -> WireThreadBackfillState {
        WireThreadBackfillState(environmentID: k.env, threadID: k.thread, cursorEpoch: s.epoch, cursorSeq: s.seq, replayGap: s.gap, inFlightReqID: s.inFlight, lastError: s.lastError, hasOlder: s.hasOlder)
    }
    private static func advanceGap(_ gap: WireReplayGap?, seqs: [UInt64], hasMore: Bool, nextBefore: UInt64?) -> WireReplayGap? {
        guard let gap, hasMore, let upper = nextBefore ?? seqs.min(), upper > 0 else { return nil }
        let newTo = upper - 1
        guard newTo >= gap.fromSeq, newTo < gap.toSeq else { return nil }
        return WireReplayGap(fromSeq: gap.fromSeq, toSeq: newTo, omittedCount: newTo - gap.fromSeq + 1, cursorEpoch: gap.cursorEpoch, cursorSeq: newTo)
    }
    #endif

    @discardableResult
    func applyThreadCaughtUpJSON(environmentID: String, caughtUpJSON: String) throws -> WireThreadBackfillState {
        #if canImport(GoatClientCore)
        return Self.mapState(try handle.applyThreadCaughtUpJson(environmentId: environmentID, caughtUpJson: caughtUpJSON))
        #else
        let env = environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !env.isEmpty, let root = LiveGoatCoreClientProjections.parseJSONObject(caughtUpJSON),
              let tid = (root["threadId"] as? String)?.wireTrimmedNonEmpty else {
            throw GoatCoreError.rpcFailure(message: "Invalid thread_caught_up payload.")
        }
        let c = root["cursor"] as? [String: Any], epoch = (c?["epoch"] as? String) ?? "", seq = LiveGoatCoreClientProjections.uint64Value(c?["seq"]) ?? 0
        let incGap: WireReplayGap? = (root["replayGap"] as? [String: Any]).flatMap { g in
            guard let f = LiveGoatCoreClientProjections.uint64Value(g["fromSeq"]),
                  let t = LiveGoatCoreClientProjections.uint64Value(g["toSeq"]),
                  let omitted = LiveGoatCoreClientProjections.uint64Value(g["omittedCount"]),
                  let gc = g["cursor"] as? [String: Any],
                  let ge = (gc["epoch"] as? String)?.wireTrimmedNonEmpty,
                  let gseq = LiveGoatCoreClientProjections.uint64Value(gc["seq"]),
                  f >= 1, t >= f, omitted >= 1, omitted <= (t - f + 1), gseq == t,
                  epoch.isEmpty || ge == epoch else { return nil }
            return WireReplayGap(fromSeq: f, toSeq: t, omittedCount: omitted, cursorEpoch: ge, cursorSeq: gseq)
        }
        let k = Key(env: env, thread: tid)
        return lock.withLock {
            var s = sessions[k] ?? Session(epoch: epoch, seq: seq, gap: nil, inFlight: nil, machine: nil, lastError: nil, hasOlder: false)
            if !s.epoch.isEmpty && !epoch.isEmpty && s.epoch != epoch { s.gap = nil; s.hasOlder = false }
            s.inFlight = nil; s.machine = nil; s.lastError = nil; s.epoch = epoch; s.seq = seq
            if let inc = incGap {
                if let cur = s.gap, cur.cursorEpoch == inc.cursorEpoch {
                    let f = min(cur.fromSeq, inc.fromSeq), t = max(cur.toSeq, inc.toSeq)
                    s.gap = WireReplayGap(fromSeq: f, toSeq: t, omittedCount: t - f + 1, cursorEpoch: inc.cursorEpoch, cursorSeq: max(cur.cursorSeq, inc.cursorSeq))
                } else { s.gap = inc }
            }
            s.hasOlder = s.hasOlder || s.gap != nil; sessions[k] = s
            return Self.snapshot(k, s)
        }
        #endif
    }

    func replayGapState(environmentID: String, threadID: String) throws -> WireThreadBackfillState? {
        #if canImport(GoatClientCore)
        return try handle.replayGapState(environmentId: environmentID, threadId: threadID).map(Self.mapState)
        #else
        let k = Key(env: environmentID, thread: threadID)
        return lock.withLock { sessions[k].map { Self.snapshot(k, $0) } }
        #endif
    }

    func beginHistoryBackfill(environmentID: String, threadID: String, reqID: String, machine: (nodeID: String, name: String)? = nil, limit: UInt32 = 100, maxBytes: UInt32? = nil) throws -> WireHistoryBackfillCommand {
        #if canImport(GoatClientCore)
        let cmd = try handle.beginHistoryBackfill(environmentId: environmentID, threadId: threadID, reqId: reqID, machine: machine.map { FfiBackfillMachineRef(nodeId: $0.nodeID, name: $0.name) }, limit: limit, maxBytes: maxBytes)
        return WireHistoryBackfillCommand(reqID: cmd.reqId, threadID: cmd.threadId, machineNodeID: cmd.machine?.nodeId, machineName: cmd.machine?.name, fromSeq: cmd.fromSeq, beforeSeq: cmd.beforeSeq, limit: cmd.limit, maxBytes: cmd.maxBytes, wireJSON: cmd.wireJson)
        #else
        let k = Key(env: environmentID, thread: threadID)
        return try lock.withLock {
            guard var s = sessions[k], let gap = s.gap else { throw GoatCoreError.rpcFailure(message: "No active replay gap for thread '\(threadID)'.") }
            if let existing = s.inFlight { throw GoatCoreError.rpcFailure(message: "History backfill '\(existing)' already in flight.") }
            let clamped = limit == 0 ? 100 : min(limit, 500), before = gap.toSeq + 1
            var wire: [String: Any] = ["type": "history_backfill", "reqId": reqID, "threadId": threadID, "fromSeq": gap.fromSeq, "beforeSeq": before, "limit": clamped]
            if let m = machine { wire["machine"] = ["nodeId": m.nodeID, "name": m.name] }
            if let mb = maxBytes, mb > 0 { wire["maxBytes"] = mb }
            s.inFlight = reqID; s.machine = machine?.nodeID; s.lastError = nil; sessions[k] = s
            return WireHistoryBackfillCommand(reqID: reqID, threadID: threadID, machineNodeID: machine?.nodeID, machineName: machine?.name, fromSeq: gap.fromSeq, beforeSeq: before, limit: clamped, maxBytes: maxBytes.flatMap { $0 > 0 ? $0 : nil }, wireJSON: LiveGoatCoreClientProjections.encodeJSON(wire))
        }
        #endif
    }

    @discardableResult
    func applyHistoryBackfillJSON(environmentID: String, backfillJSON: String) throws -> WireHistoryBackfillApplyResult {
        #if canImport(GoatClientCore)
        let r = try handle.applyHistoryBackfillJson(environmentId: environmentID, backfillJson: backfillJSON)
        return WireHistoryBackfillApplyResult(applied: r.applied, threadID: r.threadId, reqID: r.reqId, lineCount: r.lineCount, hasMore: r.hasMore, nextBeforeSeq: r.nextBeforeSeq, replayGap: r.replayGap.map(Self.mapGap), hasOlder: r.hasOlder)
        #else
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(backfillJSON),
              (root["type"] as? String) == "history_backfill",
              let tid = (root["threadId"] as? String)?.wireTrimmedNonEmpty,
              let reqID = (root["reqId"] as? String)?.wireTrimmedNonEmpty,
              let lines = root["lines"] as? [[String: Any]],
              let hasMore = root["hasMore"] as? Bool else {
            throw GoatCoreError.rpcFailure(message: "Invalid history_backfill response JSON.")
        }
        let seqs = lines.compactMap { LiveGoatCoreClientProjections.uint64Value($0["seq"]) }
        let nextBefore = LiveGoatCoreClientProjections.uint64Value(root["nextBeforeSeq"])
        let respMachine = ((root["machine"] as? [String: Any])?["nodeId"] as? String)?.wireTrimmedNonEmpty
        let k = Key(env: environmentID, thread: tid)
        return lock.withLock {
            guard var s = sessions[k], s.inFlight == reqID, s.machine == respMachine else {
                let ex = sessions[k]
                return WireHistoryBackfillApplyResult(applied: false, threadID: tid, reqID: reqID, lineCount: UInt32(lines.count), hasMore: hasMore, nextBeforeSeq: nextBefore, replayGap: ex?.gap, hasOlder: ex?.hasOlder ?? false)
            }
            s.inFlight = nil; s.machine = nil; s.lastError = nil
            s.gap = Self.advanceGap(s.gap, seqs: seqs, hasMore: hasMore, nextBefore: nextBefore)
            s.hasOlder = s.gap != nil || hasMore; sessions[k] = s
            return WireHistoryBackfillApplyResult(applied: true, threadID: tid, reqID: reqID, lineCount: UInt32(lines.count), hasMore: hasMore, nextBeforeSeq: nextBefore, replayGap: s.gap, hasOlder: s.hasOlder)
        }
        #endif
    }

    @discardableResult
    func failHistoryBackfill(environmentID: String, threadID: String, reqID: String, errorMessage: String) throws -> Bool {
        #if canImport(GoatClientCore)
        return try handle.failHistoryBackfill(environmentId: environmentID, threadId: threadID, reqId: reqID, errorMessage: errorMessage)
        #else
        let k = Key(env: environmentID, thread: threadID)
        return lock.withLock {
            guard var s = sessions[k], s.inFlight == reqID else { return false }
            s.inFlight = nil; s.machine = nil; s.lastError = errorMessage; sessions[k] = s; return true
        }
        #endif
    }

    @discardableResult
    func reconcilePageReadWithReplayGap(environmentID: String, threadID: String, requestedBeforeSeq: UInt64?, lineSeqs: [UInt64], hasMore: Bool, isInternal: Bool) throws -> WireThreadBackfillState? {
        #if canImport(GoatClientCore)
        return try handle.reconcilePageReadWithReplayGap(environmentId: environmentID, threadId: threadID, requestedBeforeSeq: requestedBeforeSeq, lineSeqs: lineSeqs, hasMore: hasMore, isInternal: isInternal).map(Self.mapState)
        #else
        let k = Key(env: environmentID, thread: threadID)
        return lock.withLock {
            guard var s = sessions[k] else { return nil }
            if let gap = s.gap {
                let prev = gap
                if requestedBeforeSeq == gap.toSeq + 1 { s.gap = Self.advanceGap(gap, seqs: lineSeqs, hasMore: hasMore, nextBefore: nil) }
                else if (!hasMore && !isInternal) || (lineSeqs.min().map { $0 <= gap.fromSeq } ?? false) { s.gap = nil }
                if s.gap != prev { s.inFlight = nil; s.machine = nil }
                s.hasOlder = s.gap != nil || hasMore; sessions[k] = s
            }
            return Self.snapshot(k, s)
        }
        #endif
    }

    @discardableResult
    func noteThreadWindowEvicted(environmentID: String, threadID: String, oldestRetainedSeq: UInt64) throws -> WireThreadBackfillState? {
        #if canImport(GoatClientCore)
        return try handle.noteThreadWindowEvicted(environmentId: environmentID, threadId: threadID, oldestRetainedSeq: oldestRetainedSeq).map(Self.mapState)
        #else
        let k = Key(env: environmentID, thread: threadID)
        return lock.withLock {
            guard var s = sessions[k] else { return nil }
            if let gap = s.gap, oldestRetainedSeq > gap.toSeq { s.gap = nil; s.inFlight = nil; s.machine = nil; s.hasOlder = true; sessions[k] = s }
            return Self.snapshot(k, s)
        }
        #endif
    }

    @discardableResult
    func clearReplayGap(environmentID: String, threadID: String) throws -> Bool {
        #if canImport(GoatClientCore)
        return try handle.clearReplayGap(environmentId: environmentID, threadId: threadID)
        #else
        return lock.withLock { sessions.removeValue(forKey: Key(env: environmentID, thread: threadID)) != nil }
        #endif
    }
}

private extension String {
    var wireTrimmedNonEmpty: String? { let t = trimmingCharacters(in: .whitespacesAndNewlines); return t.isEmpty ? nil : t }
}
