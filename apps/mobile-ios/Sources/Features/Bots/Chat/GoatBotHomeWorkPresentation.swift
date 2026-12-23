import Foundation

/// The compact facts a Bot Home work row exposes without relying on color or a status dot.
public struct GoatBotHomeWorkRowPresentation: Sendable, Equatable {
    public let kindLabel: String?
    public let statusLabel: String
    public let timeLabel: String
    public let isFailed: Bool
    public let accessibilityLabel: String
    /// Status, time and the computer that does the work.
    public let detail: String

    public init(
        _ thread: ThreadSummary,
        clock: GoatBotClock = GoatBotClock(),
        locale: Locale = GoatL10n.activeLocale
    ) {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        kindLabel = Self.kindLabel(for: thread.botWorkKind, locale: effectiveLocale)
        isFailed = thread.status == .failed || thread.status == .limited || thread.runState == .failed
        statusLabel = Self.statusLabel(for: thread.status, locale: effectiveLocale)
        if let updatedAt = thread.updatedAt {
            timeLabel = clock.time(updatedAt)
        } else {
            timeLabel = BotL10n.unknownTime(effectiveLocale)
        }
        let machine = thread.machineName.trimmingCharacters(in: .whitespacesAndNewlines)
        detail = [statusLabel, timeLabel, machine].filter { !$0.isEmpty }.joined(separator: " · ")
        accessibilityLabel = [statusLabel, timeLabel, kindLabel ?? "", machine].filter { !$0.isEmpty }.joined(separator: ", ")
    }

    public static func kindLabel(for raw: String?, locale: Locale = GoatL10n.activeLocale) -> String? {
        switch raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "coding": return GoatBotHomeL10n.workKindCoding(locale: locale)
        case "general", "chore": return GoatBotHomeL10n.workKindChore(locale: locale)
        default: return nil
        }
    }

    public static func statusLabel(for status: ThreadListStatus, locale: Locale = GoatL10n.activeLocale) -> String {
        switch status {
        case .approval, .input, .request: return GoatBotHomeL10n.workStatusNeedsYou(locale: locale)
        case .working, .waiting: return GoatBotHomeL10n.workStatusWorking(locale: locale)
        case .failed, .limited: return GoatBotHomeL10n.workStatusFailed(locale: locale)
        case .ready: return GoatBotHomeL10n.workStatusDone(locale: locale)
        }
    }
}

public enum GoatBotAttachmentAdmission: Equatable, Sendable {
    case allowed
    case imageRequiresResize
    case imageTooLarge
    case fileTooLarge

    public static let imageLimitBytes = 10 * 1024 * 1024
    public static let fileLimitBytes = 50 * 1024 * 1024

    public static func validate(byteCount: Int, mimeType: String, maxUploadBytes: Int? = nil) -> Self {
        if mimeType.lowercased().hasPrefix("image/") {
            return byteCount > imageLimitBytes ? .imageRequiresResize : .allowed
        }
        let limit = min(maxUploadBytes ?? fileLimitBytes, fileLimitBytes)
        return byteCount > limit ? .fileTooLarge : .allowed
    }

    public static func validatePrepared(byteCount: Int, mimeType: String, maxUploadBytes: Int? = nil) -> Self {
        if mimeType.lowercased().hasPrefix("image/") {
            return byteCount > imageLimitBytes ? .imageTooLarge : .allowed
        }
        let limit = min(maxUploadBytes ?? fileLimitBytes, fileLimitBytes)
        return byteCount > limit ? .fileTooLarge : .allowed
    }
}

public enum GoatBotChatTabRenameValidation: Equatable, Sendable {
    case valid
    case empty
    case tooLong
}

public enum GoatBotChatTabRename {
    public static let maxTitleCharacters = 200

    public static func normalizedTitle(_ title: String) -> String {
        title.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    public static func validation(for title: String) -> GoatBotChatTabRenameValidation {
        let clean = normalizedTitle(title)
        if clean.isEmpty { return .empty }
        if clean.count > maxTitleCharacters { return .tooLong }
        return .valid
    }

    public static func rpcParameters(threadID: String, title: String) -> [String: String] {
        ["threadId": threadID, "title": normalizedTitle(title)]
    }
}
