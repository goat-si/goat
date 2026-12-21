import Foundation

/// How a composer send asks the host to dispatch the message.
/// RN `use-thread-composer-state.ts:815-867` + `threadOutboxDelivery.ts:416-446` (65516bca12):
/// idle sends omit `dispatchMode` (auto), a running follow-up is `steer` or `queue`.
public enum ComposerDispatchMode: String, Sendable, Equatable, Hashable, Codable {
    case auto
    case steer
    case queue
}

/// Run lifecycle as the composer needs it (RN `threadExecution.ts`, `use-thread-composer-state.ts:477-542`).
public enum ComposerRunPhase: String, Sendable, Equatable, Hashable, Codable {
    case idle
    case preparing
    case starting
    case running
}

/// Host-reported run state behind Stop, Resume and the Steer/Queue send presentation.
public struct ComposerRunState: Sendable, Equatable, Hashable {
    public var phase: ComposerRunPhase
    /// A running turn accepts a steer (RN `canSteer`).
    public var canSteer: Bool
    /// There is an interruptible run (RN `useComposerStopGuard.showStop`).
    public var canStop: Bool
    /// A held queue or a resumable interrupted run exists (RN `canResume`, `threadExecution.ts:381-429`).
    public var canResume: Bool
    /// Messages queued after the active turn (RN `queueCount`).
    public var queueCount: Int

    public init(
        phase: ComposerRunPhase,
        canSteer: Bool = false,
        canStop: Bool = false,
        canResume: Bool = false,
        queueCount: Int = 0
    ) {
        self.phase = phase
        self.canSteer = canSteer
        self.canStop = canStop
        self.canResume = canResume
        self.queueCount = max(0, queueCount)
    }

    public static let idle = ComposerRunState(phase: .idle)

    /// A live, steerable, stoppable turn: what a snapshot that only says "streaming" implies.
    public static let running = ComposerRunState(phase: .running, canSteer: true, canStop: true)
}

/// Connection phase of the thread's machine (RN `ComposerConnectionNotice.tsx:46-72`).
public enum ComposerConnectionPhase: String, Sendable, Equatable, Hashable, Codable {
    case connected
    case connecting
    case reconnecting
    case offline
    case refused
}

public struct ComposerConnectionState: Sendable, Equatable, Hashable {
    public var phase: ComposerConnectionPhase
    public var machineLabel: String?
    /// Capture time of the snapshot shown while not connected (RN `offlineSnapshotAge`).
    public var snapshotCapturedAt: Date?

    public init(phase: ComposerConnectionPhase, machineLabel: String? = nil, snapshotCapturedAt: Date? = nil) {
        self.phase = phase
        self.machineLabel = machineLabel
        self.snapshotCapturedAt = snapshotCapturedAt
    }

    public static let connected = ComposerConnectionState(phase: .connected)
}

/// Result of a dispatched composer message: the appended user message and the host's run state after it.
public struct ComposerDispatchResult: Sendable, Equatable {
    public let message: ThreadMessageItem
    public let runState: ComposerRunState

    public init(message: ThreadMessageItem, runState: ComposerRunState) {
        self.message = message
        self.runState = runState
    }
}


/// What the host accepts as composer attachments (RN `serverConfig.environment.capabilities.fileAttachments`,
/// `attachmentUploads.maxUploadBytes`).
public struct ComposerAttachmentCapabilities: Sendable, Equatable, Hashable {
    public var fileAttachments: Bool
    public var attachmentUploads: Bool
    public var maxUploadBytes: Int?

    public init(fileAttachments: Bool = true, attachmentUploads: Bool = true, maxUploadBytes: Int? = nil) {
        self.fileAttachments = fileAttachments
        self.attachmentUploads = attachmentUploads
        self.maxUploadBytes = maxUploadBytes
    }
}

/// A provider slash command for the thread's cwd, in host order (RN `slashCommands`).
public struct ComposerProviderSlashCommand: Sendable, Equatable, Hashable {
    public let name: String
    public let description: String

    public init(name: String, description: String) {
        self.name = name
        self.description = description
    }
}

extension ThreadDetailSnapshot {
    /// The same snapshot with the composer-owned parts replaced; every other field (run state, connection,
    /// capabilities, slash commands, side chat eligibility, feed) carries over.
    public func replacing(
        messages: [ThreadMessageItem],
        activeModelLabel: String,
        composerConfig: ComposerConfiguration,
        outboxEntries: [OutboxMessageEntry],
        isStreamingActive: Bool,
        runState: ComposerRunState?
    ) -> ThreadDetailSnapshot {
        ThreadDetailSnapshot(
            summary: summary,
            messages: messages,
            activeModelLabel: activeModelLabel,
            composerConfig: composerConfig,
            availableModels: availableModels,
            autocompleteItems: autocompleteItems,
            outboxEntries: outboxEntries,
            isStreamingActive: isStreamingActive,
            isMachineOffline: isMachineOffline,
            runState: runState,
            connection: connection,
            pendingApprovalSupportsFeedback: pendingApprovalSupportsFeedback,
            attachmentCapabilities: attachmentCapabilities,
            providerSlashCommands: providerSlashCommands,
            sideChatAllowed: sideChatAllowed,
            feed: feed,
            workspaceRoot: workspaceRoot,
            hasMoreHistory: hasMoreHistory,
            oldestHistorySeq: oldestHistorySeq,
            hostQueuedInputs: hostQueuedInputs,
            hostQueueRevision: hostQueueRevision,
            heldNativeTurnID: heldNativeTurnID,
            openResendRequests: openResendRequests
        )
    }
}
