import Foundation

// MARK: - Core Error & Connection Models

/// Explicit errors surfaced across the `GoatCoreClientProtocol` boundary.
public enum GoatCoreError: Error, Sendable, Equatable, LocalizedError {
    /// M1-INT UniFFI / M2-A GoatMobileKit concrete bridge has not been attached to this build.
    case coreBindingNotAttached(operation: String)
    /// Host environment is currently unreachable or disconnected.
    case environmentOffline(environmentID: String)
    /// Pairing URI or manual pairing code failed validation.
    case invalidPairingInput(reason: String)
    /// Backend/RPC failure returned from Rust core.
    case rpcFailure(message: String)

    public var errorDescription: String? {
        switch self {
        case .coreBindingNotAttached(let operation):
            return "GOAT native core bridge is not attached for \(operation). Link M1-INT UniFFI + M2-A GoatMobileKit to connect."
        case .environmentOffline(let environmentID):
            return "Machine \(environmentID) is offline."
        case .invalidPairingInput(let reason):
            return reason
        case .rpcFailure(let message):
            return message
        }
    }
}

public enum MachineConnectionStatus: String, Sendable, Equatable, Codable {
    case online
    case connecting
    case degraded
    case offline
}

public struct MachineSummary: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let name: String
    public let transportLabel: String
    public let status: MachineConnectionStatus
    public let activeThreadCount: Int

    public init(
        id: String,
        name: String,
        transportLabel: String,
        status: MachineConnectionStatus,
        activeThreadCount: Int
    ) {
        self.id = id
        self.name = name
        self.transportLabel = transportLabel
        self.status = status
        self.activeThreadCount = activeThreadCount
    }
}

// MARK: - Domain View Snapshots (Presentation-only DTOs)

public enum BotActivityState: String, Sendable, Equatable, Codable {
    case working
    case needsAttention
    case idle
    case offline
}

public struct BotRosterItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let name: String
    public let roleSummary: String
    public let machineName: String
    public let activityState: BotActivityState
    public let needsYou: Bool
    public let unreadCount: Int
    public let activeThreadID: String?

    public init(
        id: String,
        name: String,
        roleSummary: String,
        machineName: String,
        activityState: BotActivityState,
        needsYou: Bool,
        unreadCount: Int,
        activeThreadID: String?
    ) {
        self.id = id
        self.name = name
        self.roleSummary = roleSummary
        self.machineName = machineName
        self.activityState = activityState
        self.needsYou = needsYou
        self.unreadCount = unreadCount
        self.activeThreadID = activeThreadID
    }
}

public enum ThreadRunState: String, Sendable, Equatable, Codable {
    case running
    case needsApproval
    case idle
    case failed
}

public struct ThreadSummary: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let title: String
    public let projectName: String
    public let machineName: String
    public let previewText: String
    public let updatedRelativeLabel: String
    public let runState: ThreadRunState
    public let unreadCount: Int
    public let isPinned: Bool

    public init(
        id: String,
        title: String,
        projectName: String,
        machineName: String,
        previewText: String,
        updatedRelativeLabel: String,
        runState: ThreadRunState,
        unreadCount: Int,
        isPinned: Bool
    ) {
        self.id = id
        self.title = title
        self.projectName = projectName
        self.machineName = machineName
        self.previewText = previewText
        self.updatedRelativeLabel = updatedRelativeLabel
        self.runState = runState
        self.unreadCount = unreadCount
        self.isPinned = isPinned
    }
}

public enum InboxDecisionKind: String, Sendable, Equatable, Codable {
    case approval
    case question
    case pullRequestReview
}

public struct InboxDecisionItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let threadID: String
    public let kind: InboxDecisionKind
    public let title: String
    public let summary: String
    public let sourceLabel: String
    public let ageLabel: String
    public let requiresBiometricApproval: Bool

    public init(
        id: String,
        threadID: String,
        kind: InboxDecisionKind,
        title: String,
        summary: String,
        sourceLabel: String,
        ageLabel: String,
        requiresBiometricApproval: Bool
    ) {
        self.id = id
        self.threadID = threadID
        self.kind = kind
        self.title = title
        self.summary = summary
        self.sourceLabel = sourceLabel
        self.ageLabel = ageLabel
        self.requiresBiometricApproval = requiresBiometricApproval
    }
}

public enum InboxDecisionAction: String, Sendable, Equatable {
    case approve
    case deny
}

public struct LibrarySectionSummary: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let title: String
    public let subtitle: String
    public let sfSymbol: String
    public let itemCount: Int

    public init(
        id: String,
        title: String,
        subtitle: String,
        sfSymbol: String,
        itemCount: Int
    ) {
        self.id = id
        self.title = title
        self.subtitle = subtitle
        self.sfSymbol = sfSymbol
        self.itemCount = itemCount
    }
}

public enum ThreadMessageRole: String, Sendable, Equatable, Codable {
    case user
    case assistant
    case tool
}

public struct ThreadMessageItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let role: ThreadMessageRole
    public let authorLabel: String
    public let body: String
    public let timestampLabel: String
    public let isStreaming: Bool

    public init(
        id: String,
        role: ThreadMessageRole,
        authorLabel: String,
        body: String,
        timestampLabel: String,
        isStreaming: Bool
    ) {
        self.id = id
        self.role = role
        self.authorLabel = authorLabel
        self.body = body
        self.timestampLabel = timestampLabel
        self.isStreaming = isStreaming
    }
}

public struct ThreadDetailSnapshot: Sendable, Equatable {
    public let summary: ThreadSummary
    public let messages: [ThreadMessageItem]
    public let activeModelLabel: String

    public init(
        summary: ThreadSummary,
        messages: [ThreadMessageItem],
        activeModelLabel: String
    ) {
        self.summary = summary
        self.messages = messages
        self.activeModelLabel = activeModelLabel
    }
}

public struct WorkspaceSnapshot: Sendable, Equatable {
    public let accountInitials: String
    public let activeMachine: MachineSummary?
    public let machines: [MachineSummary]
    public let bots: [BotRosterItem]
    public let threads: [ThreadSummary]
    public let inboxItems: [InboxDecisionItem]
    public let librarySections: [LibrarySectionSummary]

    public var needsYouCount: Int {
        inboxItems.count
    }

    public init(
        accountInitials: String,
        activeMachine: MachineSummary?,
        machines: [MachineSummary],
        bots: [BotRosterItem],
        threads: [ThreadSummary],
        inboxItems: [InboxDecisionItem],
        librarySections: [LibrarySectionSummary]
    ) {
        self.accountInitials = accountInitials
        self.activeMachine = activeMachine
        self.machines = machines
        self.bots = bots
        self.threads = threads
        self.inboxItems = inboxItems
        self.librarySections = librarySections
    }
}

public enum PairingMethodInput: Sendable, Equatable {
    case pairingURI(String)
    case manualCode(String)
}

/// Render contract metadata for M2-A `GoatThreadFeedCore` (`UICollectionView` streaming cells).
public struct ThreadFeedRenderContract: Sendable, Equatable {
    /// Streaming cell updates in `UICollectionView` MUST use `reconfigureItems(at:)` (never `reloadItems(at:)`).
    public let prefersReconfigureItems: Bool
    /// Coalesce streaming deltas via `CADisplayLink` frame batching aligned with 120Hz ProMotion.
    public let usesDisplayLinkFrameBatching: Bool
    /// Bottom-anchored scroll without inverted `scaleY: -1` transforms.
    public let usesBottomAnchorWithoutScaleInversion: Bool

    public static let nativeDefault = ThreadFeedRenderContract(
        prefersReconfigureItems: true,
        usesDisplayLinkFrameBatching: true,
        usesBottomAnchorWithoutScaleInversion: true
    )
}

// MARK: - Core Client Protocol Boundary

/// Strictly typed async protocol seam decoupling SwiftUI views/ViewModels from `M1-INT` UniFFI bindings
/// (`WorkspaceStoreHandle`, `ConnectionSupervisorHandle`, `ThreadSessionHandle`, `ComposerOutboxHandle`)
/// and `M2-A` `GoatMobileKit`.
public protocol GoatCoreClientProtocol: Sendable {
    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot
    func selectMachine(id: String) async throws -> WorkspaceSnapshot
    func loadThreadDetail(threadID: String) async throws -> ThreadDetailSnapshot
    func sendMessage(threadID: String, text: String) async throws -> ThreadMessageItem
    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws
    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary
}

/// Honest production default used before `M1-INT` UniFFI + `M2-A` `GoatMobileKit` are linked into the app target.
/// Never fakes success: every operation throws `GoatCoreError.coreBindingNotAttached`.
public struct UnconfiguredGoatCoreClient: GoatCoreClientProtocol {
    public init() {}

    public func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadWorkspaceSnapshot")
    }

    public func selectMachine(id: String) async throws -> WorkspaceSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "selectMachine(\(id))")
    }

    public func loadThreadDetail(threadID: String) async throws -> ThreadDetailSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadThreadDetail(\(threadID))")
    }

    public func sendMessage(threadID: String, text: String) async throws -> ThreadMessageItem {
        throw GoatCoreError.coreBindingNotAttached(operation: "sendMessage(\(threadID))")
    }

    public func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "resolveDecision(\(decisionID), \(action.rawValue))")
    }

    public func pairMachine(input: PairingMethodInput) async throws -> MachineSummary {
        throw GoatCoreError.coreBindingNotAttached(operation: "pairMachine")
    }
}

#if DEBUG
/// Strictly `#if DEBUG` fixture client for SwiftUI Previews and unit tests. Never compiled into Release builds.
public final class PreviewGoatCoreClient: GoatCoreClientProtocol, @unchecked Sendable {
    private let lock = NSLock()
    private var snapshot: WorkspaceSnapshot
    private var messagesByThreadID: [String: [ThreadMessageItem]]
    public var forcedError: GoatCoreError?

    public init(snapshot: WorkspaceSnapshot = PreviewGoatCoreClient.sampleSnapshot) {
        self.snapshot = snapshot
        self.messagesByThreadID = [
            "thr-ios-scaffold": [
                ThreadMessageItem(
                    id: "msg-1",
                    role: .user,
                    authorLabel: "You",
                    body: "Verify 0xdead10cc quiesce and ProMotion 120Hz feed anchor.",
                    timestampLabel: "12:41",
                    isStreaming: false
                ),
                ThreadMessageItem(
                    id: "msg-2",
                    role: .assistant,
                    authorLabel: "Build Bot",
                    body: "SQLite WAL quiesce verified across 50 background/foreground cycles with zero open handles.",
                    timestampLabel: "12:42",
                    isStreaming: false
                ),
            ],
        ]
    }

    public static var sampleSnapshot: WorkspaceSnapshot {
        let primaryMachine = MachineSummary(
            id: "mac-studio",
            name: "mac-studio",
            transportLabel: "Direct LAN",
            status: .online,
            activeThreadCount: 3
        )
        let secondaryMachine = MachineSummary(
            id: "cc-linux-01",
            name: "cc-linux-01",
            transportLabel: "Pen Relay",
            status: .online,
            activeThreadCount: 1
        )
        return WorkspaceSnapshot(
            accountInitials: "J",
            activeMachine: primaryMachine,
            machines: [primaryMachine, secondaryMachine],
            bots: [
                BotRosterItem(
                    id: "bot-main",
                    name: "GOAT",
                    roleSummary: "Coordinating native iOS M2-B scaffold",
                    machineName: "mac-studio",
                    activityState: .working,
                    needsYou: true,
                    unreadCount: 1,
                    activeThreadID: "thr-ios-scaffold"
                ),
                BotRosterItem(
                    id: "bot-review",
                    name: "Reviewer",
                    roleSummary: "Ready for M2-B audit",
                    machineName: "cc-linux-01",
                    activityState: .idle,
                    needsYou: false,
                    unreadCount: 0,
                    activeThreadID: nil
                ),
            ],
            threads: [
                ThreadSummary(
                    id: "thr-ios-scaffold",
                    title: "M2-B SwiftUI Preview App Scaffold",
                    projectName: "goat",
                    machineName: "mac-studio",
                    previewText: "SQLite WAL quiesce verified across 50 cycles.",
                    updatedRelativeLabel: "2m",
                    runState: .running,
                    unreadCount: 1,
                    isPinned: true
                ),
                ThreadSummary(
                    id: "thr-keychain",
                    title: "Keychain Cutover Contract",
                    projectName: "goat",
                    machineName: "mac-studio",
                    previewText: "Protected data gate ready for iOS 18.",
                    updatedRelativeLabel: "18m",
                    runState: .needsApproval,
                    unreadCount: 0,
                    isPinned: false
                ),
            ],
            inboxItems: [
                InboxDecisionItem(
                    id: "dec-1",
                    threadID: "thr-keychain",
                    kind: .approval,
                    title: "Approve production signing verification",
                    summary: "Confirm U9ATA49N28 Keychain access group configuration.",
                    sourceLabel: "mac-studio",
                    ageLabel: "4m",
                    requiresBiometricApproval: true
                ),
            ],
            librarySections: [
                LibrarySectionSummary(id: "notes", title: "Notes", subtitle: "Workspace markdown notes", sfSymbol: "doc.text", itemCount: 12),
                LibrarySectionSummary(id: "artifacts", title: "Artifacts", subtitle: "Generated specs and visuals", sfSymbol: "square.stack.3d.up", itemCount: 8),
                LibrarySectionSummary(id: "pull-requests", title: "Pull Requests", subtitle: "Open reviews and CI checks", sfSymbol: "arrow.triangle.pull", itemCount: 4),
                LibrarySectionSummary(id: "media-studio", title: "Media Studio", subtitle: "Generated assets and previews", sfSymbol: "photo.on.rectangle.angled", itemCount: 6),
                LibrarySectionSummary(id: "usage", title: "Usage", subtitle: "Token and quota telemetry", sfSymbol: "chart.bar", itemCount: 2),
                LibrarySectionSummary(id: "archive", title: "Archive", subtitle: "Completed threads", sfSymbol: "archivebox", itemCount: 19),
            ]
        )
    }

    public func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot {
        if let err = lock.withLock({ forcedError }) { throw err }
        return lock.withLock { snapshot }
    }

    public func selectMachine(id: String) async throws -> WorkspaceSnapshot {
        if let err = lock.withLock({ forcedError }) { throw err }
        return try lock.withLock {
            guard let target = snapshot.machines.first(where: { $0.id == id }) else {
                throw GoatCoreError.environmentOffline(environmentID: id)
            }
            snapshot = WorkspaceSnapshot(
                accountInitials: snapshot.accountInitials,
                activeMachine: target,
                machines: snapshot.machines,
                bots: snapshot.bots,
                threads: snapshot.threads,
                inboxItems: snapshot.inboxItems,
                librarySections: snapshot.librarySections
            )
            return snapshot
        }
    }

    public func loadThreadDetail(threadID: String) async throws -> ThreadDetailSnapshot {
        if let err = lock.withLock({ forcedError }) { throw err }
        return try lock.withLock {
            guard let summary = snapshot.threads.first(where: { $0.id == threadID }) else {
                throw GoatCoreError.rpcFailure(message: "Thread \(threadID) not found")
            }
            return ThreadDetailSnapshot(
                summary: summary,
                messages: messagesByThreadID[threadID] ?? [],
                activeModelLabel: "Default"
            )
        }
    }

    public func sendMessage(threadID: String, text: String) async throws -> ThreadMessageItem {
        if let err = lock.withLock({ forcedError }) { throw err }
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Message cannot be empty")
        }
        let message = ThreadMessageItem(
            id: "msg-\(UUID().uuidString.prefix(8))",
            role: .user,
            authorLabel: "You",
            body: trimmed,
            timestampLabel: "Now",
            isStreaming: false
        )
        lock.withLock {
            messagesByThreadID[threadID, default: []].append(message)
        }
        return message
    }

    public func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws {
        if let err = lock.withLock({ forcedError }) { throw err }
        lock.withLock {
            let remaining = snapshot.inboxItems.filter { $0.id != decisionID }
            snapshot = WorkspaceSnapshot(
                accountInitials: snapshot.accountInitials,
                activeMachine: snapshot.activeMachine,
                machines: snapshot.machines,
                bots: snapshot.bots,
                threads: snapshot.threads,
                inboxItems: remaining,
                librarySections: snapshot.librarySections
            )
        }
    }

    public func pairMachine(input: PairingMethodInput) async throws -> MachineSummary {
        if let err = lock.withLock({ forcedError }) { throw err }
        let label: String
        switch input {
        case .pairingURI(let uri):
            let trimmed = uri.trimmingCharacters(in: .whitespacesAndNewlines)
            guard trimmed.contains("://") else {
                throw GoatCoreError.invalidPairingInput(reason: "Enter a valid pairing link (e.g. goat2-native://pair/...).")
            }
            label = "Paired via Link"
        case .manualCode(let code):
            let trimmed = code.trimmingCharacters(in: .whitespacesAndNewlines)
            guard trimmed.count >= 6 else {
                throw GoatCoreError.invalidPairingInput(reason: "Pairing code must be at least 6 characters.")
            }
            label = "Paired via Code"
        }
        let machine = MachineSummary(
            id: "paired-\(UUID().uuidString.prefix(6))",
            name: label,
            transportLabel: "Pen Relay",
            status: .online,
            activeThreadCount: 0
        )
        lock.withLock {
            snapshot = WorkspaceSnapshot(
                accountInitials: snapshot.accountInitials,
                activeMachine: machine,
                machines: [machine] + snapshot.machines,
                bots: snapshot.bots,
                threads: snapshot.threads,
                inboxItems: snapshot.inboxItems,
                librarySections: snapshot.librarySections
            )
        }
        return machine
    }
}
#endif
