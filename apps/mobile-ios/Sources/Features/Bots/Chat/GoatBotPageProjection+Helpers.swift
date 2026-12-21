import Foundation

extension GoatBotPageProjection {
    static let placeholderReplies: Set<String> = [
        "no_reply",
        "no response",
        "no response.",
        "(no response)",
        "[silent]",
    ]

    /// Rust `InputSource::is_human()` (`crates/goat2-contracts/src/log/input_events.rs:84-94`).
    static let humanSourceKinds: Set<String> = [
        "", "user", "slack", "discord", "telegram", "sidecar",
    ]
    static let sentenceEndCharacters: Set<Character> = [
        ".", "!", "?", "…", "。", "！", "？",
    ]

    struct UserNotifiedEntry {
        let seq: UInt64
        let runID: String?
        let kind: String
        let source: String?
        let text: String
        let createdAt: Date
    }

    struct RunWatermarks {
        var inputs: [String] = []
        var answered: Set<String> = []
        var results: Set<String> = []
    }

    static func selectUserNotifiedIndices(
        entries: [(index: Int, entry: UserNotifiedEntry)],
        completedAssistantTextsByRun: [String: [String]],
        activeRunID: String?,
        activeStreamingTexts: [String]
    ) -> Set<Int> {
        guard !entries.isEmpty else { return [] }
        var remainingByRun = completedAssistantTextsByRun
        var remainingStreaming = activeStreamingTexts
        var selected: Set<Int> = []
        for pair in entries {
            let entry = pair.entry
            if entry.kind == "result", isPlaceholder(entry.text) { continue }
            if let rid = entry.runID, entry.source == "session" {
                if var completed = remainingByRun[rid], !completed.isEmpty {
                    let allowSuffix = entry.kind == "result"
                    if let idx = completed.firstIndex(where: { allowSuffix ? isFinalTextMirror(assistantText: $0, notifiedText: entry.text) : $0 == entry.text }) {
                        completed.remove(at: idx)
                        remainingByRun[rid] = completed
                        continue
                    }
                }
                if rid == activeRunID, let sIdx = remainingStreaming.firstIndex(of: entry.text) {
                    remainingStreaming.remove(at: sIdx)
                    continue
                }
            }
            selected.insert(pair.index)
        }
        return selected
    }

    static func isFinalTextMirror(assistantText: String, notifiedText: String) -> Bool {
        if assistantText == notifiedText { return true }
        guard assistantText.count > notifiedText.count, assistantText.hasSuffix(notifiedText) else { return false }
        let prefixRaw = assistantText[..<assistantText.index(assistantText.endIndex, offsetBy: -notifiedText.count)]
        guard let lastChar = prefixRaw.last, lastChar.isWhitespace else { return false }
        guard let endChar = prefixRaw.trimmingCharacters(in: .whitespacesAndNewlines).last else { return false }
        return sentenceEndCharacters.contains(endChar)
    }

    static func isPersonInput(_ entry: [String: Any]) -> Bool {
        let createdBy = ((entry["createdBy"] as? String) ?? "").lowercased()
        if createdBy == "agent" || createdBy == "system" || createdBy == "t3code" || createdBy == "automation" {
            return false
        }
        if ((entry["creationSource"] as? String) ?? "").lowercased() == "mcp" { return false }
        if let from = entry["from"] as? [String: Any] {
            let kind = ((from["kind"] as? String) ?? "").lowercased()
            if !humanSourceKinds.contains(kind) { return false }
        }
        return nonEmpty(entry["senderThreadId"]) == nil
    }

    static func isBotInternalNoticeText(_ text: String) -> Bool {
        guard !text.isEmpty else { return false }
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if t.hasPrefix("[GOAT:") || t.hasPrefix("[GOAT watchdog:") || t.hasPrefix("[GOAT work ledger:")
            || t.hasPrefix("[GOAT work queue]") || t.hasPrefix("[GOAT runtime note:")
            || t.hasPrefix("<remote_reports>") || t.hasPrefix("<remote_reports ")
            || t.hasPrefix("<goat_skill") || t.hasPrefix("Decision answered:")
            || t.hasPrefix("Decision expired:") || t.hasPrefix("Decision withdrawn:")
            || ThreadBoardWakeParser.isBoardWakeText(t) {
            return true
        }
        return ThreadPrWatchParser.parse(t) != nil
    }

    static func decodeArtifactRef(_ entry: [String: Any], defaultMachineID: String?) -> GoatBotArtifactRef? {
        let obj = (entry["artifact"] as? [String: Any]) ?? entry
        guard let artifactID = nonEmpty(obj["artifactId"]) ?? nonEmpty(obj["id"]) else { return nil }
        let title = nonEmpty(obj["title"]) ?? nonEmpty(obj["name"]) ?? artifactID
        let version: Int? = (obj["version"] as? Int) ?? (obj["version"] as? NSNumber)?.intValue
        let machineID = nonEmpty(obj["environmentId"]) ?? nonEmpty(obj["machineId"]) ?? defaultMachineID
        let machineLabel = nonEmpty(obj["machineLabel"]) ?? nonEmpty(obj["environmentLabel"]) ?? machineID ?? ""
        return GoatBotArtifactRef(artifactID: artifactID, title: title, version: version, machineLabel: machineLabel, machineID: machineID)
    }

    static func attachmentFallbackText(_ attachments: [ThreadMessageAttachment]) -> String {
        guard !attachments.isEmpty else { return "" }
        let names = attachments.map { $0.name.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        if !names.isEmpty { return names.joined(separator: ", ") }
        return attachments.count == 1 ? "1 attachment" : "\(attachments.count) attachments"
    }

    static func isPlaceholder(_ text: String) -> Bool {
        placeholderReplies.contains(text.trimmingCharacters(in: .whitespacesAndNewlines).lowercased())
    }

    static func nonEmpty(_ raw: Any?) -> String? {
        guard let str = raw as? String else { return nil }
        let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
}
