import Foundation

/// Pre-parsed, immutable `BotProfile` projection cached across workspace snapshots so 19+ machines ×
/// rapid `card_changed` frames never re-run `JSONSerialization` for unchanged bot JSON.
struct ParsedBotProfile: Sendable, Equatable {
    let id: String
    let name: String
    let roleSummary: String
    let isMain: Bool
    let sessionThreadRaw: String?
    let openRawThreadIDs: [String]
    /// Its chat tabs that were closed. The host stops listing them after a while.
    var closedRawThreadIDs: [String] = []
    let fallbackState: BotActivityState
    let fallbackUnreadCount: Int
    let isOwnedAgent: Bool
    let face: BotFaceDescriptor?
}

/// Pure wire JSON & Rust FFI projection helpers for `LiveGoatCoreClient`.
/// Aligned 1:1 with `crates/goat2-contracts` (`BotProfile`, `FfiShellCard`, `FfiActivityItem`, `InputMode`).
enum LiveGoatCoreClientProjections {
    static let maxSafeWireInteger: Int64 = 9_007_199_254_740_991

    private static let perfMetricsLock = NSLock()
    nonisolated(unsafe) private static var _botJSONParseCount: Int = 0

    static var botJSONParseCount: Int {
        perfMetricsLock.withLock { _botJSONParseCount }
    }

    static func resetBotJSONParseCountForTesting() {
        perfMetricsLock.withLock { _botJSONParseCount = 0 }
    }

    private static func recordBotJSONParse() {
        perfMetricsLock.withLock { _botJSONParseCount &+= 1 }
    }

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

    struct ShellCardLineage: Sendable, Equatable {
        let botSession: Bool?
        let botID: String?
        let botWorkKind: String?
        let launchedBy: String?
        let launchedByVia: String?
        let launchedByEnvironmentID: String?
        let lineageParentThreadID: String?
        let lineageRelationship: String?
        let sideChatOfThreadID: String?
    }

    static func extractShellCardLineage(from blob: [String: Any]?, cardKind: String? = nil) -> ShellCardLineage {
        func nonEmptyString(_ raw: Any?) -> String? {
            guard let text = (raw as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !text.isEmpty else {
                return nil
            }
            return text
        }
        let parentObj = blob?["parent"] as? [String: Any]
        let forkedFromObj = blob?["forkedFrom"] as? [String: Any]
        let launchedByObj = blob?["launchedBy"] as? [String: Any]
        let kindStr = (nonEmptyString(blob?["kind"]) ?? nonEmptyString(cardKind) ?? "").lowercased()
        // Matches `shellProjection.ts:393`, `card.rs:793`, and `LiveGoatCoreClientFrames.swift:515`: only `kind == "bot"` marks a bot session.
        let botSession: Bool? = (kindStr == "bot") ? true : nil
        let botWorkKind = nonEmptyString(blob?["botWorkKind"])
        let launchedBy = nonEmptyString(launchedByObj?["kind"])
            ?? nonEmptyString(launchedByObj?["threadId"])
            ?? nonEmptyString(blob?["launchedBy"])
        let launchedByVia = nonEmptyString(launchedByObj?["via"])
            ?? nonEmptyString(blob?["launchedByVia"])
        let launchedByEnvironmentID = nonEmptyString(launchedByObj?["environmentId"])
            ?? nonEmptyString(blob?["launchedByEnvironmentId"])
        let parentThreadID = nonEmptyString(parentObj?["threadId"])
        let forkedFromThreadID = nonEmptyString(forkedFromObj?["threadId"])
        let lineageParentThreadID = parentThreadID
            ?? forkedFromThreadID
            ?? nonEmptyString(blob?["parentThreadId"])
            ?? nonEmptyString(launchedByObj?["threadId"])
        let lineageRelationship = nonEmptyString(parentObj?["relationship"])
            ?? nonEmptyString(parentObj?["kind"])
            ?? nonEmptyString(blob?["lineageRelationship"])
            ?? (parentThreadID != nil ? "subagent" : nil)
            ?? (forkedFromThreadID != nil ? "fork" : nil)
            ?? nonEmptyString(launchedByObj?["kind"])
        let sideChatOfThreadID = nonEmptyString(blob?["sideChatOf"])
            ?? nonEmptyString(blob?["sideChatOfThreadId"])
        return ShellCardLineage(
            botSession: botSession,
            botID: botSession == true ? nonEmptyString(blob?["botId"]) : nil,
            botWorkKind: botWorkKind,
            launchedBy: launchedBy,
            launchedByVia: launchedByVia,
            launchedByEnvironmentID: launchedByEnvironmentID,
            lineageParentThreadID: lineageParentThreadID,
            lineageRelationship: lineageRelationship,
            sideChatOfThreadID: sideChatOfThreadID
        )
    }

    static func projectThreadSummary(
        from card: NativeShellCardRecord,
        machineNameLookup: (String) -> String,
        environmentID: (_ nodeID: String) -> String = { $0 }
    ) -> ThreadSummary {
        let scopedID = HostScopedThreadID.format(environmentID: card.environmentID, threadID: card.threadID)
        let status = resolveShellCardStatus(card)
        let cleanedProject = UUID(uuidString: card.projectName) == nil ? card.projectName : ""
        let updatedAt: Date? = card.updatedAtMs > 0
            ? Date(timeIntervalSince1970: Double(card.updatedAtMs) / 1000.0)
            : nil
        var summary = ThreadSummary(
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
            updatedAt: updatedAt,
            botSession: card.botSession,
            botID: card.botID,
            botWorkKind: card.botWorkKind,
            launchedBy: card.launchedBy,
            launchedByVia: card.launchedByVia,
            launchedByEnvironmentID: card.launchedByEnvironmentID,
            lineageParentThreadID: card.lineageParentThreadID,
            lineageRelationship: card.lineageRelationship,
            sideChatOfThreadID: card.sideChatOfThreadID,
            parentThreadID: card.fold?.parentThreadID,
            launchOrigin: card.fold?.launchOrigin.map {
                ThreadLaunchOrigin(kind: $0.kind, threadID: $0.threadID, environmentID: $0.environmentID.map(environmentID), via: $0.via, workKind: $0.workKind)
            },
            organizedParent: card.fold?.organizedParent ?? .unspecified,
            childCounts: card.fold?.childCounts ?? .zero,
            externalJob: card.externalJobID.map { ExternalJobRef(environmentID: card.environmentID, jobID: $0) }
        )
        summary.place = card.place
        return summary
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

    /// Projects `BotProfile` payloads (from live `subscribe_cards` `bot_changed` frames or remote
    /// Pool Hub `list_bots`, `crates/goat2-contracts/src/bot.rs:415-520`):
    /// - Filters out archived bots (`archivedAt != nil`).
    /// - Sorts main bot (`role == "main"` or `"bot-main"`/`"goat"`/`"main"`) FIRST, then members by
    ///   name ascending.
    /// - Reads `botId`/`id`, `name`, `purpose`, `sessionThreadId`, open `chatTabs` (uncapped), and binds `machineID`.
    /// - Derives live `activityState`, `needsYou`, `unreadCount`, `ownedAskCount`, `workingStartedAt`,
    ///   and `latestAnswerExcerpt` from the bot's session thread + open chat tabs and live Inbox items.
    /// Parses a single `BotProfile` JSON string into a reusable `ParsedBotProfile`, recording a parse hit.
    static func parseBotProfile(json: String?) -> ParsedBotProfile? {
        guard let json, !json.isEmpty else { return nil }
        recordBotJSONParse()
        guard let dict = parseJSONObject(json) else { return nil }
        return parseBotProfile(from: dict)
    }

    /// Parses a `list_bots` JSON envelope (`{ "bots": [...] }` or `{ "items": [...] }`) once into
    /// pre-sorted `ParsedBotProfile` values.
    static func parseBotProfiles(json: String?) -> [ParsedBotProfile] {
        guard let json, !json.isEmpty else { return [] }
        recordBotJSONParse()
        guard let root = parseJSONObject(json) else { return [] }
        let items = (root["bots"] as? [[String: Any]])
            ?? (root["items"] as? [[String: Any]])
            ?? []
        return sortParsedBotProfiles(items.compactMap(parseBotProfile(from:)))
    }

    static func sortParsedBotProfiles(_ profiles: [ParsedBotProfile]) -> [ParsedBotProfile] {
        profiles.sorted { lhs, rhs in
            if lhs.isMain != rhs.isMain { return lhs.isMain }
            let cmp = lhs.name.localizedCaseInsensitiveCompare(rhs.name)
            if cmp != .orderedSame { return cmp == .orderedAscending }
            return lhs.id < rhs.id
        }
    }

    static func parseBotProfile(from dict: [String: Any]) -> ParsedBotProfile? {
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
        let sessionThreadRaw: String? = (
            ((dict["sessionThreadId"] as? String) ?? (dict["activeThreadId"] as? String))?
                .trimmingCharacters(in: .whitespacesAndNewlines)
        ).flatMap { $0.isEmpty ? nil : $0 }
        var openRawThreadIDs: [String] = []
        var closedRawThreadIDs: [String] = []
        if let raw = sessionThreadRaw {
            openRawThreadIDs.append(raw)
        }
        if let chatTabs = dict["chatTabs"] as? [[String: Any]] {
            for tab in chatTabs {
                let tabThread = (tab["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                if let closedAt = tab["closedAt"] as? String,
                   !closedAt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    if !tabThread.isEmpty { closedRawThreadIDs.append(tabThread) }
                    continue
                }
                if !tabThread.isEmpty, !openRawThreadIDs.contains(tabThread) {
                    openRawThreadIDs.append(tabThread)
                }
            }
        }
        let stateStr = (dict["status"] as? String ?? "idle").lowercased()
        let fallbackState: BotActivityState
        switch stateStr {
        case "working", "running": fallbackState = .working
        case "needs_attention", "needs_you", "waiting": fallbackState = .needsAttention
        case "offline": fallbackState = .offline
        default: fallbackState = .idle
        }
        let fallbackUnreadCount = (dict["unreadCount"] as? Int) ?? 0
        let isMain = isMainBotProfile(dict)
        let face = BotFaceDescriptor.decode(
            from: dict["face"] as? [String: Any],
            isMain: isMain
        )
        return ParsedBotProfile(
            id: id,
            name: name,
            roleSummary: roleSummary,
            isMain: isMain,
            sessionThreadRaw: sessionThreadRaw,
            openRawThreadIDs: openRawThreadIDs,
            closedRawThreadIDs: closedRawThreadIDs,
            fallbackState: fallbackState,
            fallbackUnreadCount: fallbackUnreadCount,
            isOwnedAgent: (dict["owned"] as? Bool) ?? true,
            face: face
        )
    }

    static func projectBots(
        json: String?,
        environmentID: String,
        threadsByRawID: [String: ThreadSummary] = [:],
        metadataByRawID: [String: LiveThreadCardMetadata] = [:],
        inboxItems: [InboxDecisionItem] = []
    ) -> [BotRosterItem] {
        let parsed = parseBotProfiles(json: json)
        return projectBots(
            parsed: parsed,
            environmentID: environmentID,
            threadsByRawID: threadsByRawID,
            metadataByRawID: metadataByRawID,
            inboxItems: inboxItems
        )
    }

    static func projectBots(
        profiles items: [[String: Any]],
        environmentID: String,
        threadsByRawID: [String: ThreadSummary] = [:],
        metadataByRawID: [String: LiveThreadCardMetadata] = [:],
        inboxItems: [InboxDecisionItem] = []
    ) -> [BotRosterItem] {
        let parsed = sortParsedBotProfiles(items.compactMap(parseBotProfile(from:)))
        return projectBots(
            parsed: parsed,
            environmentID: environmentID,
            threadsByRawID: threadsByRawID,
            metadataByRawID: metadataByRawID,
            inboxItems: inboxItems
        )
    }

    /// Bot roster projection from cached `ParsedBotProfile` values, so the JSON of a bot is parsed only once.
    static func projectBots(
        parsed profiles: [ParsedBotProfile],
        environmentID: String,
        threadsByRawID: [String: ThreadSummary] = [:],
        metadataByRawID: [String: LiveThreadCardMetadata] = [:],
        facesByRawID: [String: BotFaceFacts.Conversation] = [:],
        workersByRawID: [String: [BotFaceFacts.Conversation]] = [:],
        inboxItems: [InboxDecisionItem] = []
    ) -> [BotRosterItem] {
        guard !profiles.isEmpty else { return [] }
        // Pre-filter inbox asks for this environment once (O(I)) instead of scanning all asks per bot.
        let envAsks: [InboxDecisionItem] = inboxItems.filter { !$0.routedToParent && $0.machineID == environmentID }
        let activities = BotChatActivity.byBot(profiles, threads: threadsByRawID, metadata: metadataByRawID, faces: facesByRawID)
        return profiles.map { profile in
            let sessionThreadID: String?
            if let raw = profile.sessionThreadRaw {
                sessionThreadID = (environmentID.isEmpty || HostScopedThreadID.parse(raw) != nil)
                    ? raw
                    : HostScopedThreadID.format(environmentID: environmentID, threadID: raw)
            } else {
                sessionThreadID = nil
            }
            let sessionCard = profile.sessionThreadRaw.flatMap { threadsByRawID[$0] }
            let sessionMeta = profile.sessionThreadRaw.flatMap { metadataByRawID[$0] }
            let openCards = profile.openRawThreadIDs.compactMap { threadsByRawID[$0] }
            let activity = activities[profile.id]
            let state = activity?.state ?? profile.fallbackState

            let ownedAskCount: Int
            if !profile.openRawThreadIDs.isEmpty && !envAsks.isEmpty {
                let openRawSet = Set(profile.openRawThreadIDs)
                let openScopedSet = Set(profile.openRawThreadIDs.map { raw in
                    (environmentID.isEmpty || HostScopedThreadID.parse(raw) != nil)
                        ? raw
                        : HostScopedThreadID.format(environmentID: environmentID, threadID: raw)
                })
                ownedAskCount = envAsks.reduce(0) { acc, ask in
                    if openScopedSet.contains(ask.threadID) { return acc + 1 }
                    let askRaw = HostScopedThreadID.rawThreadID(from: ask.threadID)
                    if openRawSet.contains(askRaw) { return acc + 1 }
                    if let parent = threadsByRawID[askRaw]?.lineageParentThreadID, openRawSet.contains(parent) {
                        return acc + 1
                    }
                    return acc
                }
            } else {
                ownedAskCount = 0
            }
            let workingStartedAt: Date? = state == .working
                ? (activity?.startedAt
                    ?? sessionCard?.updatedAt
                    ?? openCards.first(where: { $0.status == .working || $0.status == .waiting })?.updatedAt)
                : nil
            let rawExcerpt: String? = sessionMeta?.latestAnswerExcerpt ?? sessionCard.flatMap { card in
                let trimmed = card.previewText.trimmingCharacters(in: .whitespacesAndNewlines)
                return trimmed.isEmpty ? nil : trimmed
            }
            let latestAnswerExcerpt = BotStatusLine.sanitizedRosterExcerpt(rawExcerpt)

            var item = BotRosterItem(
                id: profile.id,
                name: profile.name,
                roleSummary: profile.roleSummary,
                machineID: environmentID,
                activityState: state,
                needsYou: state == .needsAttention,
                unreadCount: activity?.unreadCount ?? profile.fallbackUnreadCount,
                activeThreadID: sessionThreadID,
                isOwnedAgent: profile.isOwnedAgent,
                ownedAskCount: ownedAskCount,
                workingStartedAt: workingStartedAt,
                latestAnswerExcerpt: latestAnswerExcerpt,
                face: profile.face,
                faceFacts: profile.sessionThreadRaw.flatMap { raw in
                    facesByRawID[raw].map { BotFaceFacts(conversation: $0, work: BotFaceFacts.Work(workersByRawID[raw] ?? [])) }
                }
            )
            item.isMain = profile.isMain
            item.lastActivityAt = activity?.lastActivityAt
            item.chatThreadIDs = profile.openRawThreadIDs
            item.closedChatThreadIDs = profile.closedRawThreadIDs
            return item
        }
    }

    static func isMainBotProfile(_ dict: [String: Any]) -> Bool {
        if (dict["role"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "main" {
            return true
        }
        let rawID = ((dict["botId"] as? String) ?? (dict["id"] as? String) ?? "")
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
        return rawID == "bot-main" || rawID == "goat" || rawID == "main"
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
                status = .failed(rec.lastError.map { GoatCoreErrorText.shown($0) } ?? GoatL10n.sourceText("Delivery failed"))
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
                status: status,
                quote: GoatQuotedMessage(wire: payload?["quotedMessage"])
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
        return RFC3339FastParser.formatUTC(now.addingTimeInterval(seconds))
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
            // No more than a number can be above, so that callers can turn it into an Int.
            return UInt64(str).flatMap { $0 <= UInt64(Int64.max) ? $0 : nil }
        }
        return nil
    }

}
