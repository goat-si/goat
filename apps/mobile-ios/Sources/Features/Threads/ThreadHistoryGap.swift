import Foundation

/// Lines a thread still holds above a hole, after a refresh landed too far ahead to touch them. The hole closes once the lines between have
/// arrived. Until then these are shown too: what the reader loaded does not leave the screen.
struct ThreadLinesBehind {
    /// Oldest first, each without a hole in itself.
    let stretches: [[[String: Any]]]
    let oldestSeq: UInt64?
    let hasMore: Bool
    let inheritedSegments: [[String: Any]]
}

extension ThreadParsedPage {
    /// Where the thread on screen starts. oldestSeq is the start of the newest lines without a hole.
    var shownOldestSeq: UInt64? { behind == nil ? oldestSeq : behind?.oldestSeq }
    var shownHasMore: Bool { behind?.hasMore ?? hasMore }
    var shownInheritedSegments: [[String: Any]] { behind?.inheritedSegments ?? inheritedSegments }

    /// The lines to draw. The missing ones may have settled what was open above them, so nothing up there asks, waits or runs.
    /// currentRunID is the run that is active now. waitsForAnswer is true while the machine says that the thread has an open request.
    func shownLines(currentRunID: String?, waitsForAnswer: Bool) -> [[String: Any]] {
        guard let behind else { return lines }
        let facts = ThreadGapFacts(lines: behind.stretches.flatMap { $0 } + lines, currentRunID: currentRunID, waitsForAnswer: waitsForAnswer)
        var shown: [[String: Any]] = []
        for stretch in behind.stretches {
            shown += stretch.compactMap(facts.readable)
            if let last = stretch.last(where: { LiveGoatCoreClientProjections.uint64Value($0["seq"]) != nil }) { shown.append(Self.marker(after: last)) }
        }
        return shown + lines
    }

    /// Says that messages are missing here. It takes the number of the first missing line, so it sorts into the hole.
    private static func marker(after line: [String: Any]) -> [String: Any] {
        let seq = (LiveGoatCoreClientProjections.uint64Value(line["seq"]) ?? 0) + 1
        var marker: [String: Any] = ["v": 1, "seq": seq, "type": "item.completed", "item": [
            "id": "history-gap-\(seq)", "type": "system_notice", "severity": "warning",
            "message": GoatL10n.isKoreanLocale(GoatL10n.activeLocale) ? "이 사이의 메시지를 불러오는 중입니다." : "Loading the messages in between.",
        ]]
        marker["at"] = line["at"]
        marker["runId"] = line["runId"]
        return marker
    }
}

/// What the lines on both sides of a hole say about each other.
private struct ThreadGapFacts {
    private static let requestItems: Set<String> = ["approval_request", "user_input_request", "secret_request", "human_handoff"]
    private static let resolved: Set<String> = ["request.resolved", "request_resolved"]
    private static let opened: Set<String> = ["request.opened", "request_opened"]

    private let currentRunID: String?
    private let waitsForAnswer: Bool
    private var settledRequests: Set<String> = []
    private var settledItems: Set<String> = []
    private var finishedRuns: Set<String> = []

    init(lines: [[String: Any]], currentRunID: String?, waitsForAnswer: Bool) {
        self.currentRunID = currentRunID
        self.waitsForAnswer = waitsForAnswer
        for line in lines {
            let type = Self.type(line)
            if Self.resolved.contains(type), let id = Self.text(line["requestId"]) { settledRequests.insert(id) }
            if type == "run.finished", let id = Self.text(line["runId"]) { finishedRuns.insert(id) }
        }
        for line in lines where Self.opened.contains(Self.type(line)) {
            guard let id = Self.text(line["requestId"]), settledRequests.contains(id),
                  let item = Self.text(line["itemId"]) ?? Self.text((line["item"] as? [String: Any])?["id"]) else { continue }
            settledItems.insert(item)
        }
    }

    /// The line as it can stand above a hole, or nil when it cannot.
    func readable(_ line: [String: Any]) -> [String: Any]? {
        let type = Self.type(line)
        if Self.opened.contains(type) {
            // A usage limit is over as soon as the thread went on.
            let waits = waitsForAnswer && Self.text(line["kind"])?.lowercased() != "usage_limit"
            return waits || Self.text(line["requestId"]).map(settledRequests.contains) == true ? line : nil
        }
        if type == "run.started" {
            guard let run = Self.text(line["runId"]) else { return nil }
            return finishedRuns.contains(run) || run == currentRunID ? line : nil
        }
        var line = line
        // The state of the machine at that time: open requests, a workspace that is being set up.
        line["fold"] = nil
        line["workspace"] = nil
        guard var item = line["item"] as? [String: Any], let kind = Self.text(item["type"])?.lowercased() else { return line }
        if Self.requestItems.contains(kind), !waitsForAnswer {
            let ids = [Self.text(item["requestId"]), Self.text(item["id"])].compactMap { $0 }
            guard ids.contains(where: { settledRequests.contains($0) || settledItems.contains($0) }) else { return nil }
        }
        if kind == "proposed_plan" {
            // The answer to the plan may be missing. As text it is still there to read, and cannot be approved twice.
            item["type"] = "assistant_message"
            item["text"] = item["markdown"]
            line["item"] = item
        }
        return line
    }

    private static func type(_ line: [String: Any]) -> String { (line["type"] as? String ?? "").lowercased() }

    private static func text(_ value: Any?) -> String? {
        guard let text = (value as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else { return nil }
        return text
    }
}
