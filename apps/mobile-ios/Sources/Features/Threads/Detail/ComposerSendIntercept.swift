import Foundation

// MARK: - Typed Slash Command Intercept Contract (RN `composerSendIntercept.ts:4-23`)

public enum ComposerSendInterceptKind: String, Sendable, Equatable {
    case status
    case board
    case usageLimits = "usage-limits"
    case fork
    case clear
}

public struct ComposerSendInterceptInput: Sendable, Equatable {
    public var text: String
    public var attachmentCount: Int
    public var usageLimitsOffered: Bool
    public var inThread: Bool
    public var boardOffered: Bool

    public init(
        text: String,
        attachmentCount: Int = 0,
        usageLimitsOffered: Bool = false,
        inThread: Bool = true,
        boardOffered: Bool = false
    ) {
        self.text = text
        self.attachmentCount = attachmentCount
        self.usageLimitsOffered = usageLimitsOffered
        self.inThread = inThread
        self.boardOffered = boardOffered
    }
}

public enum ComposerSendIntercept {
    public static func isUsageLimitsCommand(_ text: String) -> Bool {
        let lower = text.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return lower == "/usage" || lower == "/usage-limits"
    }

    public static func resolve(_ input: ComposerSendInterceptInput) -> ComposerSendInterceptKind? {
        let trimmedLower = input.text.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if trimmedLower == "/status" { return .status }
        if input.boardOffered && trimmedLower == "/board" && input.attachmentCount == 0 { return .board }
        if input.usageLimitsOffered && isUsageLimitsCommand(trimmedLower) && input.attachmentCount == 0 {
            return .usageLimits
        }
        // Attachments stay in the draft for the next message (RN `composerSendIntercept.ts:19-20`).
        if input.inThread && trimmedLower == "/fork" { return .fork }
        if input.inThread && trimmedLower == "/clear" && input.attachmentCount == 0 { return .clear }
        return nil
    }
}

@MainActor
public struct ComposerSlashInterceptHandlers {
    public var boardOffered: Bool
    public var usageLimitsOffered: Bool
    public var onOpenStatus: (() -> Void)?
    public var onOpenBoard: (() -> Void)?
    public var onOpenUsageLimits: (() -> Bool)?

    public init(
        boardOffered: Bool = false,
        usageLimitsOffered: Bool = false,
        onOpenStatus: (() -> Void)? = nil,
        onOpenBoard: (() -> Void)? = nil,
        onOpenUsageLimits: (() -> Bool)? = nil
    ) {
        self.boardOffered = boardOffered
        self.usageLimitsOffered = usageLimitsOffered
        self.onOpenStatus = onOpenStatus
        self.onOpenBoard = onOpenBoard
        self.onOpenUsageLimits = onOpenUsageLimits
    }
}

@MainActor
final class ThreadSlashInterceptRegistry {
    static let shared = ThreadSlashInterceptRegistry()

    private struct Entry {
        weak var owner: ThreadDetailViewModel?
        var handlers: ComposerSlashInterceptHandlers
    }

    private var entries: [ObjectIdentifier: Entry] = [:]

    func set(_ handlers: ComposerSlashInterceptHandlers, for viewModel: ThreadDetailViewModel) {
        prune()
        entries[ObjectIdentifier(viewModel)] = Entry(owner: viewModel, handlers: handlers)
    }

    func remove(for viewModel: ThreadDetailViewModel) {
        remove(forID: ObjectIdentifier(viewModel))
    }

    func remove(forID key: ObjectIdentifier) {
        entries.removeValue(forKey: key)
        prune()
    }

    func handlers(for viewModel: ThreadDetailViewModel) -> ComposerSlashInterceptHandlers {
        prune()
        guard let entry = entries[ObjectIdentifier(viewModel)], entry.owner === viewModel else {
            return ComposerSlashInterceptHandlers()
        }
        return entry.handlers
    }

    private func prune() {
        entries = entries.filter { $0.value.owner != nil }
    }
}
