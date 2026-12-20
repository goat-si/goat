import Foundation

/// Pure wire JSON & Rust FFI projection helpers for `LiveGoatCoreClient`.
/// Aligned 1:1 with `crates/goat2-contracts` (`BotProfile`, `FfiShellCard`, `FfiActivityItem`, `InputMode`).
enum LiveGoatCoreClientProjections {
    static let maxSafeWireInteger: Int64 = 9_007_199_254_740_991

    static func encodeJSON(_ object: [String: Any]) -> String {
        guard JSONSerialization.isValidJSONObject(object),
              let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]),
              let text = String(data: data, encoding: .utf8) else {
            return "{}"
        }
        return text
    }

    static func parseJSONObject(_ raw: String?) -> [String: Any]? {
        guard let raw, !raw.isEmpty, let data = raw.data(using: .utf8) else { return nil }
        return (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
    }

    static func parseJSONArray(_ raw: String?) -> [[String: Any]] {
        guard let raw, !raw.isEmpty, let data = raw.data(using: .utf8),
              let arr = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]] else {
            return []
        }
        return arr
    }

    static func projectThreadSummary(
        from card: NativeShellCardRecord,
        machineNameLookup: (String) -> String
    ) -> ThreadSummary {
        let scopedID = HostScopedThreadID.format(environmentID: card.environmentID, threadID: card.threadID)
        let status = resolveShellCardStatus(card)
        let cleanedProject = UUID(uuidString: card.projectName) == nil ? card.projectName : ""
        let updatedAt: Date? = card.updatedAtMs > 0
            ? Date(timeIntervalSince1970: Double(card.updatedAtMs) / 1000.0)
            : nil
        return ThreadSummary(
            id: scopedID,
            title: card.title.isEmpty ? "Untitled thread" : card.title,
            projectName: cleanedProject,
            machineName: machineNameLookup(card.environmentID),
            previewText: "",
            runState: status.runState,
            unreadCount: max(0, card.unreadCount),
            isPinned: card.pinned,
            isArchived: card.archived,
            isOwnedAgent: card.ownedAgent,
            machineID: card.environmentID,
            status: status,
            projectID: "",
            projectTitle: cleanedProject.isEmpty ? nil : cleanedProject,
            projectWorkspaceRoot: nil,
            updatedAt: updatedAt
        )
    }

    private static func resolveShellCardStatus(_ card: NativeShellCardRecord) -> ThreadListStatus {
        let lower = card.status.lowercased()
        switch lower {
        case "approval", "needs_approval": return .approval
        case "input", "question": return .input
        case "request", "decision", "handoff", "secret": return .request
        case "working", "running": return .working
        case "waiting", "queued": return .waiting
        case "failed", "error": return .failed
        case "limited", "usage_limit": return .limited
        case "needs_you": return .approval
        default:
            if card.needsYou { return .approval }
            if card.running { return .working }
            return .ready
        }
    }

    /// Projects `list_bots` (`BotProfile` in `crates/goat2-contracts/src/bot.rs:348-371`):
    /// - Filters out archived bots (`archivedAt != nil`).
    /// - Reads `botId`/`id`, `name`, `purpose`, `sessionThreadId`, and binds `machineID` (`#6664`).
    /// - Derives live `activityState`, `needsYou`, `unreadCount`, `ownedAskCount`, `workingStartedAt`,
    ///   and `latestAnswerExcerpt` from the bot's session thread card and live Inbox items.
    static func projectBots(
        json: String?,
        environmentID: String,
        threadsByRawID: [String: ThreadSummary] = [:],
        metadataByRawID: [String: LiveThreadCardMetadata] = [:],
        inboxItems: [InboxDecisionItem] = []
    ) -> [BotRosterItem] {
        guard let root = parseJSONObject(json) else { return [] }
        let items = (root["bots"] as? [[String: Any]])
            ?? (root["items"] as? [[String: Any]])
            ?? []
        return items.compactMap { dict in
            if let archived = dict["archivedAt"] as? String,
               !archived.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                return nil
            }
            guard let id = ((dict["botId"] as? String) ?? (dict["id"] as? String))?
                .trimmingCharacters(in: .whitespacesAndNewlines),
                  !id.isEmpty else {
                return nil
            }
            let name = ((dict["name"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines))
                .flatMap { $0.isEmpty ? nil : $0 } ?? id
            let roleSummary = ((dict["purpose"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines))
                .flatMap { $0.isEmpty ? nil : $0 }
                ?? ((dict["role"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines))
                    .flatMap { $0.isEmpty ? nil : $0 }
                ?? ((dict["description"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines))
                    .flatMap { $0.isEmpty ? nil : $0 }
                ?? ""
            let sessionThreadRaw = ((dict["sessionThreadId"] as? String) ?? (dict["activeThreadId"] as? String))?
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let sessionThreadID: String?
            if let raw = sessionThreadRaw, !raw.isEmpty {
                sessionThreadID = environmentID.isEmpty
                    ? raw
                    : HostScopedThreadID.format(environmentID: environmentID, threadID: raw)
            } else {
                sessionThreadID = nil
            }

            let sessionCard = sessionThreadRaw.flatMap { threadsByRawID[$0] }
            let sessionMeta = sessionThreadRaw.flatMap { metadataByRawID[$0] }
            let state: BotActivityState
            let needsYou: Bool
            let unreadCount: Int
            if let card = sessionCard {
                switch card.status {
                case .approval, .input, .request, .limited:
                    state = .needsAttention
                    needsYou = true
                case .working, .waiting:
                    state = .working
                    needsYou = false
                case .failed:
                    state = .needsAttention
                    needsYou = true
                case .ready:
                    state = .idle
                    needsYou = false
                }
                unreadCount = card.unreadCount
            } else {
                let stateStr = (dict["status"] as? String ?? "idle").lowercased()
                switch stateStr {
                case "working", "running": state = .working
                case "needs_attention", "needs_you", "waiting": state = .needsAttention
                case "offline": state = .offline
                default: state = .idle
                }
                needsYou = (state == .needsAttention)
                unreadCount = (dict["unreadCount"] as? Int) ?? 0
            }

            // RN `countBotOwnedAsks` (`botOwnedAsks.ts:15-24`): excludes parent-routed asks and attributes
            // both direct session-thread asks and child-thread asks whose lineage parent is the bot's session thread.
            let ownedAskCount: Int
            if let raw = sessionThreadRaw, !raw.isEmpty, let scopedID = sessionThreadID {
                ownedAskCount = inboxItems.filter { ask in
                    guard !ask.routedToParent, ask.machineID == environmentID else { return false }
                    if ask.threadID == scopedID { return true }
                    let askRaw = HostScopedThreadID.rawThreadID(from: ask.threadID)
                    return threadsByRawID[askRaw]?.lineageParentThreadID == raw
                }.count
            } else {
                ownedAskCount = 0
            }
            let workingStartedAt: Date? = state == .working
                ? (sessionMeta?.activeRunStartedAt ?? sessionCard?.updatedAt)
                : nil
            let latestAnswerExcerpt: String? = sessionMeta?.latestAnswerExcerpt ?? sessionCard.flatMap { card in
                let trimmed = card.previewText.trimmingCharacters(in: .whitespacesAndNewlines)
                return trimmed.isEmpty ? nil : trimmed
            }

            return BotRosterItem(
                id: id,
                name: name,
                roleSummary: roleSummary,
                machineID: environmentID,
                activityState: state,
                needsYou: needsYou,
                unreadCount: unreadCount,
                activeThreadID: sessionThreadID,
                isOwnedAgent: (dict["owned"] as? Bool) ?? true,
                ownedAskCount: ownedAskCount,
                workingStartedAt: workingStartedAt,
                latestAnswerExcerpt: latestAnswerExcerpt
            )
        }
    }

    /// Projects only thread message outbox entries (filtering out `offlineApproval` records).
    static func projectOutboxEntries(_ records: [NativeOutboxEntryRecord]) -> [OutboxMessageEntry] {
        records.compactMap { rec in
            guard rec.kind == .threadMessage else { return nil }
            let payload = parseJSONObject(rec.payloadJSON)
            let text = (payload?["text"] as? String) ?? ""
            let status: OutboxEntryStatus
            switch rec.status.lowercased() {
            case "sending", "in_flight":
                status = .sending
            case "failed", "failed_permanent":
                status = .failed(rec.lastError ?? "Delivery failed")
            case "delivered":
                return nil
            default:
                status = .queued
            }
            let createdAt = rec.createdAtMs > 0
                ? Date(timeIntervalSince1970: Double(rec.createdAtMs) / 1000.0)
                : Date()
            return OutboxMessageEntry(
                id: rec.entryID,
                threadID: HostScopedThreadID.format(environmentID: rec.environmentID, threadID: rec.scopeID),
                text: text,
                attachments: decodeOutboxAttachments(payload?["attachments"]),
                createdAt: createdAt,
                waitReason: rec.waitReason,
                status: status
            )
        }
    }

    /// Decodes wire `ChatAttachment` JSON entries using `ThreadMessageAttachment`'s `Codable` conformance,
    /// skipping any single malformed entry without dropping valid sibling attachments.
    static func decodeMessageAttachments(_ raw: Any?) -> [ThreadMessageAttachment] {
        guard let list = raw as? [[String: Any]], !list.isEmpty else { return [] }
        let decoder = JSONDecoder()
        return list.compactMap { entry in
            guard JSONSerialization.isValidJSONObject(entry),
                  let data = try? JSONSerialization.data(withJSONObject: entry) else {
                return nil
            }
            return try? decoder.decode(ThreadMessageAttachment.self, from: data)
        }
    }

    /// Decodes outbox payload `attachments` into `ComposerAttachmentItem`, accepting both wire
    /// `ChatAttachment` (`ThreadMessageAttachment`) objects and local composer attachment dictionaries.
    static func decodeOutboxAttachments(_ raw: Any?) -> [ComposerAttachmentItem] {
        guard let list = raw as? [[String: Any]], !list.isEmpty else { return [] }
        let decoder = JSONDecoder()
        return list.compactMap { entry in
            if JSONSerialization.isValidJSONObject(entry),
               let data = try? JSONSerialization.data(withJSONObject: entry),
               let wire = try? decoder.decode(ThreadMessageAttachment.self, from: data) {
                let sizeLabel = wire.sizeBytes > 0
                    ? ByteCountFormatter.string(fromByteCount: Int64(wire.sizeBytes), countStyle: .file)
                    : ""
                return ComposerAttachmentItem(
                    id: wire.id,
                    fileName: wire.name,
                    mimeType: wire.mimeType,
                    sizeLabel: sizeLabel,
                    localURI: (entry["localURI"] as? String) ?? ""
                )
            }
            guard let id = (entry["id"] as? String), !id.isEmpty,
                  let fileName = (entry["fileName"] as? String) ?? (entry["name"] as? String),
                  !fileName.isEmpty else {
                return nil
            }
            return ComposerAttachmentItem(
                id: id,
                fileName: fileName,
                mimeType: (entry["mimeType"] as? String) ?? "application/octet-stream",
                sizeLabel: (entry["sizeLabel"] as? String) ?? "",
                localURI: (entry["localURI"] as? String) ?? ""
            )
        }
    }

    /// Converts UI snooze duration label (`15m`, `1h`, `4h`, `Tomorrow`, etc.) into a strict RFC 3339 UTC timestamp.
    static func snoozedUntilRFC3339(durationLabel: String, now: Date = Date()) -> String {
        let lower = durationLabel.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let seconds: TimeInterval
        if lower.contains("15") {
            seconds = 15 * 60
        } else if lower.contains("30") {
            seconds = 30 * 60
        } else if lower.contains("4h") || lower.contains("4 hour") {
            seconds = 4 * 3600
        } else if lower.contains("tomorrow") || lower.contains("24h") || lower.contains("1d") {
            seconds = 24 * 3600
        } else {
            seconds = 3600
        }
        let target = now.addingTimeInterval(seconds)
        let formatter = ISO8601DateFormatter()
        formatter.timeZone = TimeZone(secondsFromGMT: 0)
        formatter.formatOptions = [.withInternetDateTime]
        return formatter.string(from: target)
    }

    /// Maps trunk `ComposerConfiguration` (`interactionMode` / `runtimeMode`) + explicit `ComposerDispatchMode`
    /// onto `goat2-contracts` `InputMode` (`steer|followup|collect|interrupt`) (`L9-01`).
    static func wireInputMode(
        for config: ComposerConfiguration?,
        dispatchMode: ComposerDispatchMode = .auto
    ) -> String {
        switch dispatchMode {
        case .steer: return "steer"
        case .queue: return "followup"
        case .auto:
            guard let config else { return "followup" }
            switch config.interactionMode {
            case .plan: return "collect"
            case .build: return "followup"
            }
        }
    }

    static func defaultLibrarySections(threadCount: Int, machineCount: Int) -> [LibrarySectionSummary] {
        [
            LibrarySectionSummary(
                id: "files",
                title: "Files",
                subtitle: "Workspace files across paired machines",
                sfSymbol: "folder",
                itemCount: threadCount
            ),
            LibrarySectionSummary(
                id: "machines",
                title: "Machines",
                subtitle: "\(machineCount) paired host\(machineCount == 1 ? "" : "s")",
                sfSymbol: "desktopcomputer",
                itemCount: machineCount
            ),
        ]
    }

    /// Extracts the host-assigned `inputId` returned by `send_input` (`CommandValue.input_id`).
    static func extractInputID(from rpcJSON: String?) -> String? {
        guard let root = parseJSONObject(rpcJSON) else { return nil }
        if let direct = (root["inputId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !direct.isEmpty {
            return direct
        }
        if let value = root["value"] as? [String: Any],
           let nested = (value["inputId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !nested.isEmpty {
            return nested
        }
        return nil
    }

    static func uint64Value(_ value: Any?) -> UInt64? {
        if let num = value as? NSNumber {
            guard CFGetTypeID(num) != CFBooleanGetTypeID() else { return nil }
            let val = num.int64Value
            return val >= 0 ? UInt64(val) : nil
        }
        if let str = value as? String {
            return UInt64(str)
        }
        return nil
    }

    static func relativeTimestampLabel(epochMs: Int64, now: Date = Date()) -> String {
        guard epochMs > 0 else { return "Now" }
        let delta = max(0, Int(now.timeIntervalSince1970 - Double(epochMs) / 1000.0))
        if delta < 60 { return "Now" }
        if delta < 3600 { return "\(delta / 60)m" }
        if delta < 86400 { return "\(delta / 3600)h" }
        return "\(delta / 86400)d"
    }
}
