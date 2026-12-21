import Foundation

/// Lifecycle status of a bot proposal matching Rust `BotProposalStatus` (`crates/goat2-contracts/src/bot.rs:231`)
/// and RN `BotProposalCard.status` (`packages/contracts/src/botProfile.ts:96`).
public enum GoatBotProposalStatus: String, Sendable, Equatable, Hashable {
    case pending
    case accepted
    case dismissed
    case expired
    /// Unrecognized future status from a newer host (Rust `BotProposalStatus` is `open_enum!`): non-actionable.
    case unknown

    public init(wireValue: String?) {
        switch wireValue?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "pending": self = .pending
        case "accepted": self = .accepted
        case "dismissed": self = .dismissed
        case "expired": self = .expired
        default: self = .unknown
        }
    }
}

/// Actionable member-bot proposal shown in Bot Chat (inline feed row or pending proposal card).
/// Supports both GOAT 2 Rust `BotProposal` wire objects and RN v1 `BotProposalCard` (`fields`) objects.
public struct GoatBotProposal: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { proposalID }
    public let proposalID: String
    public let name: String
    public let purpose: String
    public let instructions: String?
    public let reason: String
    public let expiresAt: Date?
    public let status: GoatBotProposalStatus
    public let face: BotFaceDescriptor?
    public let avatarEmoji: String?
    public let botID: String?

    public init(
        proposalID: String,
        name: String,
        purpose: String,
        instructions: String? = nil,
        reason: String,
        expiresAt: Date? = nil,
        status: GoatBotProposalStatus = .pending,
        face: BotFaceDescriptor? = nil,
        avatarEmoji: String? = nil,
        botID: String? = nil
    ) {
        self.proposalID = proposalID
        self.name = name
        self.purpose = purpose
        self.instructions = instructions
        self.reason = reason
        self.expiresAt = expiresAt
        self.status = status
        self.face = face
        self.avatarEmoji = avatarEmoji
        self.botID = botID
    }

    public func isExpired(at now: Date) -> Bool {
        if status == .expired { return true }
        guard let expiresAt else { return false }
        return expiresAt.timeIntervalSince1970 <= now.timeIntervalSince1970
    }
}

/// Resolution outcome returned by `resolve_bot_proposal`.
public struct GoatBotProposalResolution: Sendable, Equatable, Hashable {
    public let proposalID: String
    public let status: GoatBotProposalStatus
    public let createdBotID: String?

    public init(proposalID: String, status: GoatBotProposalStatus, createdBotID: String? = nil) {
        self.proposalID = proposalID
        self.status = status
        self.createdBotID = createdBotID
    }
}

/// Wire parser for Rust `BotProposal` and RN `BotProposalCard` payloads.
public enum GoatBotProposalProjection {
    public static func parse(_ raw: [String: Any]) -> GoatBotProposal? {
        guard let proposalID = nonEmpty(raw["proposalId"]) ?? nonEmpty(raw["id"]) else {
            return nil
        }
        let fields = raw["fields"] as? [String: Any]
        guard let name = nonEmpty(raw["name"]) ?? nonEmpty(fields?["name"]) else {
            return nil
        }
        let purpose = ((raw["purpose"] as? String) ?? (fields?["purpose"] as? String) ?? "")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let instructions = nonEmpty(raw["instructions"]) ?? nonEmpty(fields?["instructions"])
        let reason = nonEmpty(raw["reason"]) ?? nonEmpty(fields?["why"]) ?? nonEmpty(fields?["reason"]) ?? ""
        let expiresAt = nonEmpty(raw["expiresAt"]).flatMap(parseDate)
        let status = GoatBotProposalStatus(wireValue: raw["status"] as? String)
        let face = (raw["face"] as? [String: Any]).flatMap { BotFaceDescriptor.decode(from: $0, isMain: false) }
        let avatarEmoji = nonEmpty(fields?["avatar"]) ?? nonEmpty(raw["avatar"])
        let botID = nonEmpty(raw["botId"])
        return GoatBotProposal(
            proposalID: proposalID,
            name: name,
            purpose: purpose,
            instructions: instructions,
            reason: reason,
            expiresAt: expiresAt,
            status: status,
            face: face,
            avatarEmoji: avatarEmoji,
            botID: botID
        )
    }

    public static func parseList(fromRoot root: [String: Any]) -> [GoatBotProposal] {
        let array = (root["botProposals"] as? [[String: Any]])
            ?? (root["proposals"] as? [[String: Any]])
            ?? (root["items"] as? [[String: Any]])
            ?? []
        return array.compactMap(parse)
    }

    private static func nonEmpty(_ raw: Any?) -> String? {
        guard let str = raw as? String else { return nil }
        let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    private static func parseDate(_ raw: String) -> Date? {
        if let fast = RFC3339FastParser.parseDate(raw) { return fast }
        return (try? Date(raw, strategy: Date.ISO8601FormatStyle(includingFractionalSeconds: true)))
            ?? (try? Date(raw, strategy: .iso8601))
    }
}

/// EN/KO copy matching RN `GoatBotProposalCard.tsx` and `GoatBotNativeFeed.tsx`.
public enum GoatBotProposalCopy {
    private static func isKorean(_ locale: Locale) -> Bool {
        GoatSupportedLocale.resolve(from: locale) == .ko
    }

    public static func badge(locale: Locale) -> String {
        isKorean(locale) ? "새 봇 제안" : "Bot proposal"
    }

    public static func instructionsTitle(locale: Locale) -> String {
        isKorean(locale) ? "지침" : "Instructions"
    }

    public static func showDetails(locale: Locale) -> String {
        isKorean(locale) ? "지침 보기" : "Show instructions"
    }

    public static func hideDetails(locale: Locale) -> String {
        isKorean(locale) ? "지침 숨기기" : "Hide instructions"
    }

    public static func accept(locale: Locale) -> String {
        isKorean(locale) ? "수락" : "Accept"
    }

    public static func dismiss(locale: Locale) -> String {
        isKorean(locale) ? "거절" : "Dismiss"
    }

    public static func deferAction(locale: Locale) -> String {
        isKorean(locale) ? "나중에" : "Later"
    }

    public static func deferredLabel(name: String, locale: Locale) -> String {
        isKorean(locale) ? "\(name) 제안 보류됨" : "\(name) proposal deferred"
    }

    public static func showDeferred(locale: Locale) -> String {
        isKorean(locale) ? "다시 보기" : "Show"
    }

    public static func statusLabel(status: GoatBotProposalStatus, expired: Bool, canResolve: Bool, locale: Locale) -> String {
        let ko = isKorean(locale)
        switch status {
        case .accepted: return ko ? "수락됨" : "Accepted"
        case .dismissed: return ko ? "거절됨" : "Dismissed"
        case .expired: return ko ? "만료됨" : "Expired"
        case .unknown: return ko ? "처리됨" : "Resolved"
        case .pending:
            if expired { return ko ? "만료됨" : "Expired" }
            return canResolve ? (ko ? "검토 대기 중" : "Awaiting review") : (ko ? "검토 대기 중" : "Awaiting review")
        }
    }

    public static func resolveFailedTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "제안을 처리하지 못했습니다" : "Couldn't resolve proposal"
    }
}
