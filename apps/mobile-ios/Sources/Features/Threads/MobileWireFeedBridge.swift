import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Shared zero-allocation UTF-8 RFC3339 timestamp parser delegating directly to
/// `RFC3339FastParser` with a single `NSLock`-guarded fallback formatter for exotic ISO8601 inputs.
enum ThreadRFC3339Parser {
    private final class LockedFallbackFormatters: @unchecked Sendable {
        private let lock = NSLock()
        private let fractional: ISO8601DateFormatter
        private let plain: ISO8601DateFormatter

        init() {
            let frac = ISO8601DateFormatter()
            frac.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
            self.fractional = frac
            let std = ISO8601DateFormatter()
            std.formatOptions = [.withInternetDateTime]
            self.plain = std
        }

        func parseMs(_ value: String) -> Int64? {
            lock.withLock {
                guard let d = fractional.date(from: value) ?? plain.date(from: value) else { return nil }
                return Int64((d.timeIntervalSince1970 * 1000.0).rounded())
            }
        }
    }

    private static let fallback = LockedFallbackFormatters()
    private static let perfLock = NSLock()
    private nonisolated(unsafe) static var _perfFallbackCalls: Int = 0

    static var perfFallbackFormatterCalls: Int { perfLock.withLock { _perfFallbackCalls } }
    static func resetPerfCountersForTesting() { perfLock.withLock { _perfFallbackCalls = 0 } }

    static func parseDate(_ raw: String?) -> Date? {
        parseMs(raw).map { Date(timeIntervalSince1970: Double($0) / 1000.0) }
    }

    static func parseMs(_ raw: String?) -> Int64? {
        guard let raw, !raw.isEmpty else { return nil }
        if let fast = RFC3339FastParser.parseEpochMs(raw) { return fast }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        perfLock.withLock { _perfFallbackCalls &+= 1 }
        return fallback.parseMs(trimmed)
    }
}

// MARK: - RS-9 `mobile_wire_ffi` Feed / CaughtUp Bridge & RS-8 Feed Rules

enum WireFeedRowDeliveryState: String, Sendable, Equatable {
    case queued, sending, sent, delivered, read, failed
}

struct WireFeedReadReceiptRow: Sendable, Equatable {
    let id: String
    let isUser: Bool
    let delivery: WireFeedRowDeliveryState
}

struct WireClassifiedLogLine: Sendable, Equatable {
    let seq: UInt64?
    let rawType: String
    let eventKind: String
    let role: String?
    let isHuman: Bool
    let clearsAssistantStreaming: Bool
    let suppressedPlaceholder: Bool
    let mirrorDedupKey: String?
}

struct WireProjectedFoldedTurn: Sendable, Equatable {
    let turnIndex: UInt32
    let runID: String
    let fromSeq: UInt64
    let toSeq: UInt64
    let omittedItems: UInt32
    let omittedBytes: UInt64
    let durationMs: UInt64?
}

struct WireProjectedNativeAgent: Sendable, Equatable {
    let subagentID: String
    let driverDisplayID: String
    let runID: String
    let status: String
    let title: String?
    let task: String?
}

struct WireProjectedThreadCaughtUp: Sendable, Equatable {
    let machineNodeID: String?
    let threadID: String
    let activeRunID: String?
    let foldedTurns: [WireProjectedFoldedTurn]
    let nativeAgents: [WireProjectedNativeAgent]
    let hasFold: Bool
}

/// Thin Swift facade over Rust `LANE-RS-9` (`wire_classify_log_line`, `wire_project_thread_caught_up_json`)
/// and `LANE-RS-8` (`is_no_reply_suppressed`, `could_be_no_reply_suppressed_prefix`,
/// `resolve_latest_read_user_row_id`, `join_assistant_turn_segments`).
enum MobileWireFeedBridge {
    static func isNoReplySuppressed(_ text: String) -> Bool {
        #if canImport(GoatClientCore)
        return GoatClientCore.isNoReplySuppressed(text: text)
        #else
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return false }
        let stripped = stripMarkerWrappers(trimmed)
        let upper = stripped.uppercased()
        if upper == "NO_REPLY" || upper == "NOTHING_TO_DO" || upper == "[SILENT]"
            || stripped == "No response." || stripped == "(응답 없음)" {
            return true
        }
        if upper.hasPrefix("[SILENT]") { return true }
        return false
        #endif
    }

    static func couldBeNoReplySuppressedPrefix(_ text: String) -> Bool {
        #if canImport(GoatClientCore)
        return GoatClientCore.couldBeNoReplySuppressedPrefix(text: text)
        #else
        if isNoReplySuppressed(text) { return true }
        let stripped = stripMarkerWrappers(text.trimmingCharacters(in: .whitespacesAndNewlines)).uppercased()
        guard !stripped.isEmpty, stripped.utf8.count <= 64 else { return false }
        return ["NO_REPLY", "[SILENT]", "NOTHING_TO_DO", "NO RESPONSE.", "(응답 없음)"].contains { $0.hasPrefix(stripped) }
        #endif
    }

    static func resolveLatestReadUserRowID(rows: [WireFeedReadReceiptRow]) -> String? {
        #if canImport(GoatClientCore)
        let ffiRows = rows.map { row in
            let delivery: FfiFeedRowDeliveryState = switch row.delivery {
            case .queued: .queued
            case .sending: .sending
            case .sent: .sent
            case .delivered: .delivered
            case .read: .read
            case .failed: .failed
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
        return segments
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty && !isNoReplySuppressed($0) }
            .joined(separator: "\n\n")
        #endif
    }

    static func classifyLogLine(
        lineJSON: String,
        inheritedInputRolesJSON: String? = nil
    ) throws -> WireClassifiedLogLine {
        #if canImport(GoatClientCore)
        let projected = try GoatClientCore.wireClassifyLogLine(
            lineJson: lineJSON,
            inheritedInputRolesJson: inheritedInputRolesJSON
        )
        return WireClassifiedLogLine(
            seq: projected.seq,
            rawType: projected.rawType,
            eventKind: projected.eventKind,
            role: projected.role,
            isHuman: projected.isHuman,
            clearsAssistantStreaming: projected.clearsAssistantStreaming,
            suppressedPlaceholder: projected.suppressedPlaceholder,
            mirrorDedupKey: projected.mirrorDedupKey
        )
        #else
        guard let obj = LiveGoatCoreClientProjections.parseJSONObject(lineJSON) else {
            throw GoatCoreError.rpcFailure(message: "Invalid log line JSON.")
        }
        let inherited = inheritedInputRolesJSON.flatMap(LiveGoatCoreClientProjections.parseJSONObject)
        return classifyLogLineDictionary(obj, inheritedInputRoles: inherited)
        #endif
    }

    static func classifyLogLine(
        entry: [String: Any],
        inheritedInputRolesJSON: String? = nil
    ) -> WireClassifiedLogLine {
        #if canImport(GoatClientCore)
        if let encoded = try? JSONSerialization.data(withJSONObject: entry),
           let json = String(data: encoded, encoding: .utf8),
           let projected = try? classifyLogLine(lineJSON: json, inheritedInputRolesJSON: inheritedInputRolesJSON) {
            return projected
        }
        #endif
        let inherited = inheritedInputRolesJSON.flatMap(LiveGoatCoreClientProjections.parseJSONObject)
        return classifyLogLineDictionary(entry, inheritedInputRoles: inherited)
    }

    static func projectThreadCaughtUp(rawJSON: String) -> WireProjectedThreadCaughtUp? {
        guard let rawOrig = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else { return nil }
        #if canImport(GoatClientCore)
        if let projectedJSON = try? GoatClientCore.wireProjectThreadCaughtUpJson(json: rawJSON),
           let root = LiveGoatCoreClientProjections.parseJSONObject(projectedJSON),
           let threadID = (root["threadId"] as? String), !threadID.isEmpty {
            return decodeProjectedThreadCaughtUp(root: root, rawOrig: rawOrig)
        }
        #endif
        return projectThreadCaughtUpDictionary(rawOrig)
    }

    private static func projectThreadCaughtUpDictionary(_ root: [String: Any]) -> WireProjectedThreadCaughtUp? {
        guard let threadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !threadID.isEmpty else {
            return nil
        }
        let fold = root["fold"] as? [String: Any]
        let card = root["card"] as? [String: Any]
        let activeRunID = (fold?["activeRunId"] as? String).flatMap { $0.isEmpty ? nil : $0 }
            ?? (card?["activeRunId"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        let machineNodeID = ((root["machine"] as? [String: Any])?["nodeId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let foldedTurns = decodeFoldedTurns(root["foldedTurns"] as? [[String: Any]])
        let rawAgents = (root["nativeAgents"] as? [[String: Any]]) ?? (fold?["nativeAgents"] as? [[String: Any]]) ?? []
        let nativeAgents = decodeRawNativeAgents(rawAgents)
        return WireProjectedThreadCaughtUp(
            machineNodeID: (machineNodeID?.isEmpty == false) ? machineNodeID : nil,
            threadID: threadID,
            activeRunID: activeRunID,
            foldedTurns: foldedTurns,
            nativeAgents: nativeAgents,
            hasFold: fold != nil
        )
    }

    private static func decodeFoldedTurns(_ rawList: [[String: Any]]?) -> [WireProjectedFoldedTurn] {
        (rawList ?? []).compactMap { obj in
            guard let runID = obj["runId"] as? String else { return nil }
            return WireProjectedFoldedTurn(
                turnIndex: UInt32(LiveGoatCoreClientProjections.uint64Value(obj["turnIndex"]) ?? 0),
                runID: runID,
                fromSeq: LiveGoatCoreClientProjections.uint64Value(obj["fromSeq"]) ?? 0,
                toSeq: LiveGoatCoreClientProjections.uint64Value(obj["toSeq"]) ?? 0,
                omittedItems: UInt32(LiveGoatCoreClientProjections.uint64Value(obj["omittedItems"]) ?? 0),
                omittedBytes: LiveGoatCoreClientProjections.uint64Value(obj["omittedBytes"]) ?? 0,
                durationMs: LiveGoatCoreClientProjections.uint64Value(obj["durationMs"])
            )
        }
    }

    private static func decodeRawNativeAgents(_ rawAgents: [[String: Any]]) -> [WireProjectedNativeAgent] {
        rawAgents.compactMap { obj in
            guard let subID = obj["subagentId"] as? String, !subID.isEmpty,
                  let driver = LiveThreadRuntimeStore.parseDriverString(obj["driver"]) else { return nil }
            let title = (obj["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                ?? (obj["prompt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            let task = (obj["task"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                ?? (obj["progress"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                ?? (obj["result"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                ?? (obj["prompt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            return WireProjectedNativeAgent(
                subagentID: subID,
                driverDisplayID: driver,
                runID: (obj["runId"] as? String) ?? "",
                status: (obj["status"] as? String) ?? "running",
                title: title,
                task: task
            )
        }
    }

    #if canImport(GoatClientCore)
    private static func decodeProjectedThreadCaughtUp(root: [String: Any], rawOrig: [String: Any]) -> WireProjectedThreadCaughtUp {
        let fold = rawOrig["fold"] as? [String: Any]
        let card = rawOrig["card"] as? [String: Any]
        let activeRunID = (fold?["activeRunId"] as? String).flatMap { $0.isEmpty ? nil : $0 }
            ?? (card?["activeRunId"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        let machineNodeID = ((root["machine"] as? [String: Any])?["nodeId"] as? String)
        let foldedTurns = decodeFoldedTurns(root["foldedTurns"] as? [[String: Any]])
        let rawFallbackAgents = decodeRawNativeAgents(
            (rawOrig["nativeAgents"] as? [[String: Any]]) ?? (fold?["nativeAgents"] as? [[String: Any]]) ?? []
        )
        let rawByID = Dictionary(rawFallbackAgents.map { ($0.subagentID, $0) }, uniquingKeysWith: { first, _ in first })
        let rustAgents: [WireProjectedNativeAgent] = ((root["nativeAgents"] as? [[String: Any]]) ?? []).compactMap { obj in
            guard let subID = obj["subagentId"] as? String, !subID.isEmpty else { return nil }
            let driverObj = obj["driver"] as? [String: Any]
            let acpID = (driverObj?["acpAgentId"] as? String).flatMap { $0.isEmpty ? nil : $0 }
            let driver = acpID ?? (driverObj?["displayId"] as? String) ?? (driverObj?["driverKind"] as? String) ?? "antigravity"
            let rawMatch = rawByID[subID]
            let title = (obj["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty ?? rawMatch?.title
            let task = (obj["task"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty ?? rawMatch?.task
            return WireProjectedNativeAgent(
                subagentID: subID,
                driverDisplayID: driver,
                runID: (obj["runId"] as? String) ?? rawMatch?.runID ?? "",
                status: (obj["status"] as? String) ?? rawMatch?.status ?? "running",
                title: title,
                task: task
            )
        }
        let mergedAgents = rustAgents.isEmpty ? rawFallbackAgents : rustAgents
        return WireProjectedThreadCaughtUp(
            machineNodeID: machineNodeID,
            threadID: (root["threadId"] as? String) ?? "",
            activeRunID: activeRunID,
            foldedTurns: foldedTurns,
            nativeAgents: mergedAgents,
            hasFold: (root["hasFold"] as? Bool) ?? (fold != nil)
        )
    }
    #endif

    private static func stripMarkerWrappers(_ value: String) -> String {
        var s = value
        while (s.hasPrefix("`") && s.hasSuffix("`") && s.count >= 2)
            || (s.hasPrefix("\"") && s.hasSuffix("\"") && s.count >= 2)
            || (s.hasPrefix("'") && s.hasSuffix("'") && s.count >= 2) {
            s = String(s.dropFirst().dropLast()).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        return s
    }

    private static func classifyLogLineDictionary(
        _ entry: [String: Any],
        inheritedInputRoles: [String: Any]?
    ) -> WireClassifiedLogLine {
        let seq = LiveGoatCoreClientProjections.uint64Value(entry["seq"])
        let rawType = ((entry["type"] as? String) ?? (entry["role"] as? String) ?? "").lowercased()
        switch rawType {
        case "user.notified":
            let kind = ((entry["kind"] as? String) ?? "").lowercased()
            let source = ((entry["source"] as? String) ?? "").lowercased()
            let hasStall = entry["stall"].map { !($0 is NSNull) } ?? false
            let isNotice = kind == "notice" || source == "watchdog" || source == "routine" || hasStall
            let text = (entry["text"] as? String) ?? ""
            return WireClassifiedLogLine(
                seq: seq, rawType: rawType, eventKind: "user_notified",
                role: isNotice ? "system" : "assistant", isHuman: false,
                clearsAssistantStreaming: false, suppressedPlaceholder: isNoReplySuppressed(text),
                mirrorDedupKey: nil
            )
        case "input.accepted":
            let nonHuman = LiveGoatCoreClientProjections.isNonHumanInput(entry)
            return WireClassifiedLogLine(
                seq: seq, rawType: rawType, eventKind: "input_accepted",
                role: nonHuman ? "system" : "human", isHuman: !nonHuman,
                clearsAssistantStreaming: !nonHuman, suppressedPlaceholder: false, mirrorDedupKey: nil
            )
        case "item.completed":
            let item = (entry["item"] as? [String: Any]) ?? [:]
            let bodyType = ((item["type"] as? String) ?? "").lowercased()
            if bodyType == "user_message" {
                let msgID = (item["messageId"] as? String) ?? (item["id"] as? String) ?? ""
                let inheritedNonHuman = (inheritedInputRoles?[msgID] as? [String: Any]).map { ($0["isHuman"] as? Bool) == false } ?? false
                let nonHuman = inheritedNonHuman || LiveGoatCoreClientProjections.isNonHumanInput(item)
                return WireClassifiedLogLine(
                    seq: seq, rawType: rawType, eventKind: "item_completed:user_message",
                    role: nonHuman ? "system" : "human", isHuman: !nonHuman,
                    clearsAssistantStreaming: !nonHuman, suppressedPlaceholder: false, mirrorDedupKey: nil
                )
            }
            if bodyType == "assistant_message" {
                let text = (item["text"] as? String) ?? ""
                return WireClassifiedLogLine(
                    seq: seq, rawType: rawType, eventKind: "item_completed:assistant_message",
                    role: "assistant", isHuman: false, clearsAssistantStreaming: false,
                    suppressedPlaceholder: isNoReplySuppressed(text), mirrorDedupKey: nil
                )
            }
            let role = bodyType == "dynamic_tool" ? "tool" : (["error", "system_notice", "workspace_preparation"].contains(bodyType) ? "system" : "assistant")
            return WireClassifiedLogLine(
                seq: seq, rawType: rawType, eventKind: "item_completed:\(bodyType)",
                role: role, isHuman: false, clearsAssistantStreaming: false, suppressedPlaceholder: false, mirrorDedupKey: nil
            )
        case "request.opened", "request_opened":
            return WireClassifiedLogLine(seq: seq, rawType: rawType, eventKind: "request_opened", role: "system", isHuman: false, clearsAssistantStreaming: false, suppressedPlaceholder: false, mirrorDedupKey: nil)
        case "request.resolved", "request_resolved":
            return WireClassifiedLogLine(seq: seq, rawType: rawType, eventKind: "request_resolved", role: "system", isHuman: false, clearsAssistantStreaming: false, suppressedPlaceholder: false, mirrorDedupKey: nil)
        case "run.started", "run.finished":
            return WireClassifiedLogLine(seq: seq, rawType: rawType, eventKind: "run_lifecycle", role: "system", isHuman: false, clearsAssistantStreaming: false, suppressedPlaceholder: false, mirrorDedupKey: nil)
        default:
            return WireClassifiedLogLine(seq: seq, rawType: rawType, eventKind: "other", role: nil, isHuman: false, clearsAssistantStreaming: false, suppressedPlaceholder: false, mirrorDedupKey: nil)
        }
    }
}


private extension String {
    var nonEmpty: String? { isEmpty ? nil : self }
}
