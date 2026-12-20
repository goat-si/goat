import Foundation

// MARK: - PAR-12 Secondary Settings Models & Protocol

/// Decoded `ScheduledTaskWebhookDelivery` (`crates/goat2-contracts/src/scheduled_task.rs`).
public struct WebhookDeliveryRecord: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let taskID: String
    public let receivedAt: String
    public let method: String
    public let contentType: String?
    public let bodyBytes: UInt64
    public let outcome: String
    public let signatureVerified: Bool
    public let pendingWindow: Bool?
    public let firingAccepted: Bool?
    public let missingFields: [String]
    public let error: String?
    public let query: String?
    public let headers: [String: String]?
    public let body: String?
    public let bodyTruncated: Bool?
    public let renderedPrompt: String?

    public init(
        id: String,
        taskID: String,
        receivedAt: String,
        method: String,
        contentType: String? = nil,
        bodyBytes: UInt64 = 0,
        outcome: String,
        signatureVerified: Bool = false,
        pendingWindow: Bool? = nil,
        firingAccepted: Bool? = nil,
        missingFields: [String] = [],
        error: String? = nil,
        query: String? = nil,
        headers: [String: String]? = nil,
        body: String? = nil,
        bodyTruncated: Bool? = nil,
        renderedPrompt: String? = nil
    ) {
        self.id = id
        self.taskID = taskID
        self.receivedAt = receivedAt
        self.method = method
        self.contentType = contentType
        self.bodyBytes = bodyBytes
        self.outcome = outcome
        self.signatureVerified = signatureVerified
        self.pendingWindow = pendingWindow
        self.firingAccepted = firingAccepted
        self.missingFields = missingFields
        self.error = error
        self.query = query
        self.headers = headers
        self.body = body
        self.bodyTruncated = bodyTruncated
        self.renderedPrompt = renderedPrompt
    }
}

/// Decoded answer for `replay_webhook_delivery` and `test_webhook_task`.
public struct WebhookDeliveryActionResult: Sendable, Equatable, Hashable {
    public let deliveryID: String

    public init(deliveryID: String) {
        self.deliveryID = deliveryID
    }
}

/// Decoded `AppEventCatalogItem` (`crates/goat2-contracts/src/app_event.rs`).
public struct AppEventCatalogRecord: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { "\(provider)::\(connectionID)" }
    public let provider: String
    public let connectionID: String
    public let accountID: String?
    public let label: String
    public let eventTypes: [String]
    public let transport: String
    public let available: Bool
    public let unavailableReason: String?

    public init(
        provider: String,
        connectionID: String,
        accountID: String? = nil,
        label: String,
        eventTypes: [String],
        transport: String,
        available: Bool,
        unavailableReason: String? = nil
    ) {
        self.provider = provider
        self.connectionID = connectionID
        self.accountID = accountID
        self.label = label
        self.eventTypes = eventTypes
        self.transport = transport
        self.available = available
        self.unavailableReason = unavailableReason
    }
}

/// Decoded `AppEventAttemptView` (`crates/goat2-contracts/src/app_event.rs`).
public struct AppEventAttemptRecord: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let taskID: String
    public let provider: String
    public let eventType: String
    public let receivedAt: String
    public let outcome: String
    public let reason: String?
    public let firingID: String?
    public let summary: String?

    public init(
        id: String,
        taskID: String,
        provider: String,
        eventType: String,
        receivedAt: String,
        outcome: String,
        reason: String? = nil,
        firingID: String? = nil,
        summary: String? = nil
    ) {
        self.id = id
        self.taskID = taskID
        self.provider = provider
        self.eventType = eventType
        self.receivedAt = receivedAt
        self.outcome = outcome
        self.reason = reason
        self.firingID = firingID
        self.summary = summary
    }
}

/// Decoded `ComputerUseApps` (`crates/goat2-contracts/src/computer_use_permissions.rs`).
public struct ComputerUseAppsSnapshot: Sendable, Equatable, Hashable {
    public let threadID: String
    public let apps: [String]

    public init(threadID: String, apps: [String]) {
        self.threadID = threadID
        self.apps = apps
    }
}

/// Decoded `ComputerUseControlState` returned by `resume_computer_use`
/// (`crates/goat2-contracts/src/computer_use_permissions.rs:532-545`).
public struct ComputerUseControlSnapshot: Sendable, Equatable, Hashable {
    public let emergencyStopped: Bool
    public let reason: String?
    public let stoppedAtMs: UInt64?

    public var stopped: Bool { emergencyStopped }

    public init(emergencyStopped: Bool, reason: String? = nil, stoppedAtMs: UInt64? = nil) {
        self.emergencyStopped = emergencyStopped
        self.reason = reason
        self.stoppedAtMs = stoppedAtMs
    }
}

/// Decoded `GlobalSkillEntry` (`crates/goat2-contracts/src/skills_mcp.rs`).
public struct GlobalSkillRecord: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { "\(scope)::\(name)::\(path)" }
    public let name: String
    public let path: String
    public let scope: String
    public let enabled: Bool
    public let displayName: String?
    public let description: String?
    public let slug: String?
    public let pluginName: String?

    public init(
        name: String,
        path: String,
        scope: String,
        enabled: Bool,
        displayName: String? = nil,
        description: String? = nil,
        slug: String? = nil,
        pluginName: String? = nil
    ) {
        self.name = name
        self.path = path
        self.scope = scope
        self.enabled = enabled
        self.displayName = displayName
        self.description = description
        self.slug = slug
        self.pluginName = pluginName
    }
}

/// Decoded `GlobalSkillsInventory` returned by `rescan_global_skills`.
public struct GlobalSkillsInventorySnapshot: Sendable, Equatable, Hashable {
    public let globalSkillsDir: String
    public let skills: [GlobalSkillRecord]

    public init(globalSkillsDir: String, skills: [GlobalSkillRecord]) {
        self.globalSkillsDir = globalSkillsDir
        self.skills = skills
    }
}

/// Decoded `ChannelBotNote` (`crates/goat2-contracts/src/bot.rs`).
public struct BotNoteEntry: Identifiable, Sendable, Equatable, Hashable {
    public var id: Int { index }
    public let index: Int
    public let date: String?
    public let text: String
    public let replaces: String?
    public let replacedBy: Int?

    public init(
        index: Int,
        date: String? = nil,
        text: String,
        replaces: String? = nil,
        replacedBy: Int? = nil
    ) {
        self.index = index
        self.date = date
        self.text = text
        self.replaces = replaces
        self.replacedBy = replacedBy
    }
}

/// Decoded `ChannelListBotNotesResult` returned by `list_bot_notes` and `write_bot_notes`.
public struct BotNotesSnapshot: Sendable, Equatable, Hashable {
    public let revision: String?
    public let notes: [BotNoteEntry]
    public let truncated: Bool

    public init(revision: String?, notes: [BotNoteEntry], truncated: Bool = false) {
        self.revision = revision
        self.notes = notes
        self.truncated = truncated
    }
}

/// Decoded `FleetUpdateCheckResult` (`crates/goat2-contracts/src/fleet_update.rs`).
public struct FleetUpdateCheckSnapshot: Sendable, Equatable, Hashable {
    public let checkedAt: String
    public let checkingMore: Bool
    public let timedOutHosts: [String]
    public let hostErrorCount: Int
    public let serverUpdateCount: Int
    public let runtimeUpdateCount: Int

    public init(
        checkedAt: String,
        checkingMore: Bool,
        timedOutHosts: [String] = [],
        hostErrorCount: Int = 0,
        serverUpdateCount: Int = 0,
        runtimeUpdateCount: Int = 0
    ) {
        self.checkedAt = checkedAt
        self.checkingMore = checkingMore
        self.timedOutHosts = timedOutHosts
        self.hostErrorCount = hostErrorCount
        self.serverUpdateCount = serverUpdateCount
        self.runtimeUpdateCount = runtimeUpdateCount
    }
}

/// Closed-schema PAR-12 secondary settings RPC protocol.
public protocol GoatSecondarySettingsClientProtocol: Sendable {
    func rotateWebhookToken(
        environmentID: String,
        scheduledTaskID: String
    ) async throws -> GoatScheduledTaskWebhookRotationResult
    func listWebhookDeliveries(
        environmentID: String,
        scheduledTaskID: String,
        deliveryID: String?
    ) async throws -> [WebhookDeliveryRecord]
    func replayWebhookDelivery(
        environmentID: String,
        scheduledTaskID: String,
        deliveryID: String
    ) async throws -> WebhookDeliveryActionResult
    func testWebhookTask(
        environmentID: String,
        scheduledTaskID: String,
        body: String?
    ) async throws -> WebhookDeliveryActionResult
    func listAppEventCatalog(environmentID: String) async throws -> [AppEventCatalogRecord]
    func listAppEventAttempts(
        environmentID: String,
        scheduledTaskID: String
    ) async throws -> [AppEventAttemptRecord]
    func testAppEventTask(
        environmentID: String,
        scheduledTaskID: String,
        text: String?
    ) async throws -> AppEventAttemptRecord
    func listComputerUseApps(threadID: String) async throws -> ComputerUseAppsSnapshot
    func resumeComputerUse(environmentID: String) async throws -> ComputerUseControlSnapshot
    func revokeComputerUseApp(threadID: String, app: String) async throws -> ComputerUseAppsSnapshot
    func rescanGlobalSkills(
        environmentID: String,
        threadID: String?,
        cwd: String?,
        includeBuiltIn: Bool?
    ) async throws -> GlobalSkillsInventorySnapshot
    func listBotNotes(environmentID: String, botID: String) async throws -> BotNotesSnapshot
    func writeBotNotes(
        environmentID: String,
        botID: String,
        text: String,
        expectedRevision: String?
    ) async throws -> BotNotesSnapshot
    func fleetUpdateCheck(
        environmentID: String,
        includeRuntimes: Bool?,
        force: Bool?,
        hosts: [String]?
    ) async throws -> FleetUpdateCheckSnapshot
}
