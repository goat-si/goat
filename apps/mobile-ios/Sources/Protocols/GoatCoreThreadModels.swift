import Foundation

public enum ThreadMessageRole: String, Sendable, Equatable, Codable {
    case user
    case assistant
    case tool
    case system
}

public enum ToolCallStatus: String, Sendable, Equatable, Codable {
    case running
    case succeeded
    case failed
}

public struct ThreadToolCallCard: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let toolName: String
    public let status: ToolCallStatus
    public let durationLabel: String
    public let argumentsPreview: String
    public let outputPreview: String

    public init(
        id: String,
        toolName: String,
        status: ToolCallStatus,
        durationLabel: String,
        argumentsPreview: String,
        outputPreview: String
    ) {
        self.id = id
        self.toolName = toolName
        self.status = status
        self.durationLabel = durationLabel
        self.argumentsPreview = argumentsPreview
        self.outputPreview = outputPreview
    }
}

public struct ThreadDiffPreview: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let filePath: String
    public let additions: Int
    public let deletions: Int
    public let unifiedDiff: String

    public init(
        id: String,
        filePath: String,
        additions: Int,
        deletions: Int,
        unifiedDiff: String
    ) {
        self.id = id
        self.filePath = filePath
        self.additions = additions
        self.deletions = deletions
        self.unifiedDiff = unifiedDiff
    }
}

public struct ThreadInlineApprovalCard: Sendable, Equatable, Hashable {
    public let decisionID: String
    public let title: String
    public let summary: String
    public let requiresBiometricApproval: Bool
    public let resolutionLabel: String?

    public init(
        decisionID: String,
        title: String,
        summary: String,
        requiresBiometricApproval: Bool,
        resolutionLabel: String? = nil
    ) {
        self.decisionID = decisionID
        self.title = title
        self.summary = summary
        self.requiresBiometricApproval = requiresBiometricApproval
        self.resolutionLabel = resolutionLabel
    }
}

public struct ThreadAskRequestCard: Sendable, Equatable, Hashable {
    public let decisionID: String
    public let question: String
    public let options: [String]
    public let allowCustomAnswer: Bool
    public let answeredText: String?

    public init(
        decisionID: String,
        question: String,
        options: [String],
        allowCustomAnswer: Bool = true,
        answeredText: String? = nil
    ) {
        self.decisionID = decisionID
        self.question = question
        self.options = options
        self.allowCustomAnswer = allowCustomAnswer
        self.answeredText = answeredText
    }
}

public struct ThreadMessageItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let role: ThreadMessageRole
    public let authorLabel: String
    public let body: String
    public let timestampLabel: String
    public let isStreaming: Bool
    public let toolCalls: [ThreadToolCallCard]
    public let diffPreview: ThreadDiffPreview?
    public let inlineApproval: ThreadInlineApprovalCard?
    public let askRequest: ThreadAskRequestCard?

    public init(
        id: String,
        role: ThreadMessageRole,
        authorLabel: String,
        body: String,
        timestampLabel: String,
        isStreaming: Bool,
        toolCalls: [ThreadToolCallCard] = [],
        diffPreview: ThreadDiffPreview? = nil,
        inlineApproval: ThreadInlineApprovalCard? = nil,
        askRequest: ThreadAskRequestCard? = nil
    ) {
        self.id = id
        self.role = role
        self.authorLabel = authorLabel
        self.body = body
        self.timestampLabel = timestampLabel
        self.isStreaming = isStreaming
        self.toolCalls = toolCalls
        self.diffPreview = diffPreview
        self.inlineApproval = inlineApproval
        self.askRequest = askRequest
    }
}

public enum ReasoningEffortLevel: String, CaseIterable, Identifiable, Sendable, Equatable, Codable {
    case low = "Low"
    case medium = "Medium"
    case high = "High"
    case max = "Max"

    public var id: String { rawValue }
}

public enum AgentExecutionMode: String, CaseIterable, Identifiable, Sendable, Equatable, Codable {
    case auto = "Auto"
    case plan = "Plan"
    case ask = "Ask"

    public var id: String { rawValue }

    public var subtitle: String {
        switch self {
        case .auto:
            return "Run approved tools directly"
        case .plan:
            return "Draft plan before editing files"
        case .ask:
            return "Confirm each edit and command"
        }
    }
}

public struct ComposerModelOption: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let displayName: String
    public let providerLabel: String
    public let supportsReasoningEffort: Bool

    public init(
        id: String,
        displayName: String,
        providerLabel: String,
        supportsReasoningEffort: Bool = true
    ) {
        self.id = id
        self.displayName = displayName
        self.providerLabel = providerLabel
        self.supportsReasoningEffort = supportsReasoningEffort
    }
}

public struct ComposerConfiguration: Sendable, Equatable, Hashable {
    public var modelID: String
    public var modelLabel: String
    public var effort: ReasoningEffortLevel
    public var mode: AgentExecutionMode

    public init(
        modelID: String = "default",
        modelLabel: String = "Default",
        effort: ReasoningEffortLevel = .high,
        mode: AgentExecutionMode = .auto
    ) {
        self.modelID = modelID
        self.modelLabel = modelLabel
        self.effort = effort
        self.mode = mode
    }
}

public struct ComposerAttachmentItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let fileName: String
    public let mimeType: String
    public let sizeLabel: String
    public let localURI: String

    public init(
        id: String,
        fileName: String,
        mimeType: String,
        sizeLabel: String,
        localURI: String
    ) {
        self.id = id
        self.fileName = fileName
        self.mimeType = mimeType
        self.sizeLabel = sizeLabel
        self.localURI = localURI
    }
}

public enum ComposerAutocompleteTrigger: String, Sendable, Equatable, Hashable {
    case mention = "@"
    case slash = "/"
}

public struct ComposerAutocompleteItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let trigger: ComposerAutocompleteTrigger
    public let insertText: String
    public let title: String
    public let subtitle: String
    public let sfSymbol: String

    public init(
        id: String,
        trigger: ComposerAutocompleteTrigger,
        insertText: String,
        title: String,
        subtitle: String,
        sfSymbol: String
    ) {
        self.id = id
        self.trigger = trigger
        self.insertText = insertText
        self.title = title
        self.subtitle = subtitle
        self.sfSymbol = sfSymbol
    }
}

public enum OutboxEntryStatus: Sendable, Equatable, Hashable {
    case queued
    case sending
    case failed(String)
}

public struct OutboxMessageEntry: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let threadID: String
    public let text: String
    public let attachments: [ComposerAttachmentItem]
    public let createdLabel: String
    public let status: OutboxEntryStatus

    public init(
        id: String,
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem] = [],
        createdLabel: String = "Queued",
        status: OutboxEntryStatus = .queued
    ) {
        self.id = id
        self.threadID = threadID
        self.text = text
        self.attachments = attachments
        self.createdLabel = createdLabel
        self.status = status
    }
}

public struct ThreadSearchQuery: Sendable, Equatable {
    public let query: String
    public let machineID: String?
    public let runState: ThreadRunState?
    public let runStates: Set<ThreadRunState>?
    public let ownedAgentsOnly: Bool
    public let includeArchived: Bool
    public let cursor: String?
    public let limit: Int

    public init(
        query: String = "",
        machineID: String? = nil,
        runState: ThreadRunState? = nil,
        runStates: Set<ThreadRunState>? = nil,
        ownedAgentsOnly: Bool = false,
        includeArchived: Bool = false,
        cursor: String? = nil,
        limit: Int = 20
    ) {
        self.query = query
        self.machineID = machineID
        self.runState = runState
        self.runStates = runStates
        self.ownedAgentsOnly = ownedAgentsOnly
        self.includeArchived = includeArchived
        self.cursor = cursor
        self.limit = limit
    }
}

public struct ThreadPageResult: Sendable, Equatable {
    public let items: [ThreadSummary]
    public let nextCursor: String?
    public let hasMore: Bool
    public let totalCount: Int

    public init(
        items: [ThreadSummary],
        nextCursor: String?,
        hasMore: Bool,
        totalCount: Int
    ) {
        self.items = items
        self.nextCursor = nextCursor
        self.hasMore = hasMore
        self.totalCount = totalCount
    }
}

public struct ThreadDetailSnapshot: Sendable, Equatable {
    public let summary: ThreadSummary
    public let messages: [ThreadMessageItem]
    public let activeModelLabel: String
    public let composerConfig: ComposerConfiguration
    public let availableModels: [ComposerModelOption]
    public let autocompleteItems: [ComposerAutocompleteItem]
    public let outboxEntries: [OutboxMessageEntry]
    public let isStreamingActive: Bool
    public let isMachineOffline: Bool

    public init(
        summary: ThreadSummary,
        messages: [ThreadMessageItem],
        activeModelLabel: String,
        composerConfig: ComposerConfiguration? = nil,
        availableModels: [ComposerModelOption] = [],
        autocompleteItems: [ComposerAutocompleteItem] = [],
        outboxEntries: [OutboxMessageEntry] = [],
        isStreamingActive: Bool = false,
        isMachineOffline: Bool = false
    ) {
        self.summary = summary
        self.messages = messages
        self.activeModelLabel = activeModelLabel
        self.composerConfig = composerConfig ?? ComposerConfiguration(modelLabel: activeModelLabel)
        self.availableModels = availableModels
        self.autocompleteItems = autocompleteItems
        self.outboxEntries = outboxEntries
        self.isStreamingActive = isStreamingActive
        self.isMachineOffline = isMachineOffline
    }
}
