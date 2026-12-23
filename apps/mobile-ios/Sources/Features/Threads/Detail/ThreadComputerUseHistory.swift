import Foundation
import Observation

/// One thing the agent did on the computer or in a browser. Typed text never leaves the host, so none is here.
struct ThreadComputerUseHistoryEntry: Identifiable, Sendable, Equatable {
    enum Verdict: Sendable, Equatable { case sent, refused, unknown }

    let id: String
    let recordedAt: Date?
    /// The app or site it acted on.
    let target: String?
    let method: String
    let label: String?
    let verdict: Verdict
    /// Why the host or the app refused it.
    let refusal: String?
}

struct ThreadComputerUseHistoryPage: Sendable, Equatable {
    var entries: [ThreadComputerUseHistoryEntry] = []
    /// Where the next page starts, nil at the beginning of the thread.
    var nextBefore: UInt64?
}

/// Builds the history from the thread's own log, newest first (`client-runtime/src/goat2/computerUseHistoryMethod.ts`).
enum ThreadComputerUseHistoryReader {
    typealias LogPage = (lines: [[String: Any]], hasMore: Bool)

    static let entriesPerPage = 30
    static let linesPerRead = 200
    /// A long stretch without computer use ends the search here; "Load more" goes on from there.
    static let readsPerPage = 5
    private static let toolPattern = #"(?:^|[.:/_-])(?:screen[._]run|cua[._-]|computer[._-]?use|preview[._-]|browser[._-])"#

    static func page(before start: UInt64, read: (_ before: UInt64) async throws -> LogPage) async throws -> ThreadComputerUseHistoryPage {
        var page = ThreadComputerUseHistoryPage()
        var before = start
        for _ in 0..<readsPerPage {
            let log = try await read(before)
            let lines = log.lines
                .compactMap { line in LiveGoatCoreClientProjections.uint64Value(line["seq"]).map { (seq: $0, line: line) } }
                .filter { $0.seq < before }
                .sorted { $0.seq > $1.seq }
            guard let oldest = lines.last?.seq else {
                page.nextBefore = nil
                return page
            }
            for (seq, line) in lines {
                // A line is never split, so the next page starts cleanly before it.
                page.entries += entries(in: line, seq: seq)
                if page.entries.count >= entriesPerPage {
                    page.nextBefore = (seq > oldest || log.hasMore) && seq > 1 ? seq : nil
                    return page
                }
            }
            page.nextBefore = log.hasMore && oldest > 1 ? oldest : nil
            guard let next = page.nextBefore else { return page }
            before = next
        }
        return page
    }

    static func entries(in line: [String: Any], seq: UInt64) -> [ThreadComputerUseHistoryEntry] {
        guard line["type"] as? String == "item.completed", var item = line["item"] as? [String: Any] else { return [] }
        if let body = item["body"] as? [String: Any] { item.merge(body) { _, inner in inner } }
        let date = LiveGoatCoreClientProjections.parseSingleDate(item, keys: ["completedAt", "updatedAt"])
            ?? LiveGoatCoreClientProjections.parseSingleDate(line, keys: ["at"])
        func entry(
            _ slot: Int, target: String?, method: String?, label: String?, status: String?, refusal: String?
        ) -> ThreadComputerUseHistoryEntry {
            let verdict = verdict(status)
            return ThreadComputerUseHistoryEntry(
                id: "\(seq):\(slot)", recordedAt: date, target: target, method: method ?? "screen_run",
                label: label == target ? nil : label, verdict: verdict, refusal: verdict == .sent ? nil : refusal
            )
        }

        switch item["type"] as? String {
        case "screen_cell":
            let status = text(item["cellStatus"])
            return [entry(0, target: text(item["title"]), method: text(item["action"]), label: nil, status: status, refusal: status)]
        case "dynamic_tool":
            if let run = screenRun(in: item) {
                let targets = (run["targets"] as? [[String: Any]]) ?? []
                let calls = (run["calls"] as? [[String: Any]]) ?? []
                let title = text(run["title"])
                guard !calls.isEmpty else {
                    let status = text(run["status"]) ?? "completed"
                    return [entry(
                        0, target: text(targets.first?["label"]),
                        method: text(run["action"]) ?? text((run["steps"] as? [Any])?.first), label: title,
                        status: status, refusal: text(run["errorCode"]) ?? status
                    )]
                }
                return calls.enumerated().reversed().map { slot, call in
                    entry(
                        slot, target: text((call["subject"] as? [String: Any])?["label"]) ?? text(targets.first?["label"]),
                        method: text(call["method"]) ?? text(call["verb"]), label: text(call["shortcut"]) ?? title,
                        status: text(call["outcome"]), refusal: text(call["errorCode"]) ?? text(run["errorCode"])
                    )
                }
            }
            guard let tool = text(item["toolName"]),
                  tool.range(of: toolPattern, options: [.regularExpression, .caseInsensitive]) != nil else { return [] }
            let input = (item["input"] as? [String: Any]) ?? [:]
            let target = ["appName", "name", "bundleId", "appId", "host"].lazy.compactMap { text(input[$0]) }.first
            let status = text(item["status"])
            return [entry(0, target: target, method: tool, label: text(item["title"]), status: toolStatus(status), refusal: status)]
        default:
            return []
        }
    }

    /// The host clears a screen call's own output and keeps what may be shown in `outputMeta`.
    static func screenRun(in item: [String: Any]) -> [String: Any]? {
        let output = item["output"] as? [String: Any]
        return (output?["screenRun"] as? [String: Any])
            ?? ((output?["structuredContent"] as? [String: Any])?["screenRun"] as? [String: Any])
            ?? ((item["outputMeta"] as? [String: Any])?["screenRun"] as? [String: Any])
    }

    private static func toolStatus(_ status: String?) -> String {
        switch status {
        case "completed": "ok"
        case "failed", "cancelled": "refused"
        default: "unknown"
        }
    }

    private static func verdict(_ status: String?) -> ThreadComputerUseHistoryEntry.Verdict {
        switch status?.lowercased() {
        case "ok", "sent", "completed": .sent
        case "unknown", "unknown_outcome", "timed_out": .unknown
        default: .refused
        }
    }

    private static func text(_ value: Any?) -> String? {
        let trimmed = (value as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return trimmed.isEmpty ? nil : trimmed
    }
}

extension LiveGoatCoreClient {
    /// One page of a thread's computer use history, read from the computer that owns the thread.
    func computerUseHistory(threadID: String, before: UInt64?) async throws -> ThreadComputerUseHistoryPage {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        return try await ThreadComputerUseHistoryReader.page(
            before: before ?? UInt64(LiveGoatCoreClientProjections.maxSafeWireInteger)
        ) { before in
            let raw = try await performCanonicalRPC(
                environmentID: target.transportEnvironmentID, method: "read_page",
                paramsJSON: buildReadPageParamsJSON(target: target, before: before, limit: ThreadComputerUseHistoryReader.linesPerRead)
            )
            guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else {
                throw GoatCoreError.rpcFailure(message: "The computer sent no history.")
            }
            let page = (root["page"] as? [String: Any]) ?? root
            return ((page["lines"] as? [[String: Any]]) ?? [], (page["hasMore"] as? Bool) ?? false)
        }
    }
}

/// The Computer use history sheet's pages.
@Observable
@MainActor
final class ThreadComputerUseHistoryModel: Identifiable {
    private(set) var entries: [ThreadComputerUseHistoryEntry] = []
    private(set) var isLoading = false
    private(set) var hasLoaded = false
    private(set) var failed = false
    private var nextBefore: UInt64?
    @ObservationIgnored private let load: (UInt64?) async throws -> ThreadComputerUseHistoryPage

    var canLoadMore: Bool { hasLoaded && nextBefore != nil }

    init(load: @escaping (UInt64?) async throws -> ThreadComputerUseHistoryPage) { self.load = load }

    convenience init(threadID: String, client: any GoatCoreClientProtocol) {
        self.init { before in
            try await mobileLiveClient(client).computerUseHistory(threadID: threadID, before: before)
        }
    }

    /// Reads the first page, or the one after the oldest entry shown. After a failure it asks for the same page again.
    func loadNext() async {
        guard !isLoading, !hasLoaded || nextBefore != nil else { return }
        isLoading = true
        failed = false
        defer { isLoading = false }
        do {
            let page = try await load(nextBefore)
            entries += page.entries
            nextBefore = page.nextBefore
            hasLoaded = true
        } catch {
            failed = !(error is CancellationError)
        }
    }
}
