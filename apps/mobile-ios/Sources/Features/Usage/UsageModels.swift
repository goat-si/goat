import Foundation

/// `usageProviders.ts:4-31`.
public enum UsageProviderKind: String, Codable, Sendable, Equatable, Hashable, CaseIterable, Identifiable {
    case codex, claude, grok, cursor, opencode, antigravity, pi, omo, muse

    public var id: String { rawValue }

    public static let displayOrder: [UsageProviderKind] = [
        .codex, .claude, .grok, .cursor, .opencode, .antigravity, .pi, .omo, .muse,
    ]

    public var label: String {
        switch self {
        case .claude: return "Claude Code"
        case .codex: return "Codex"
        case .grok: return "Grok Build"
        case .cursor: return "Cursor"
        case .opencode: return "OpenCode"
        case .antigravity: return "Antigravity"
        case .pi: return "Pi"
        case .omo: return "OmO"
        case .muse: return "Muse Code"
        }
    }
}

public struct UsageProviderAmount: Codable, Sendable, Equatable, Identifiable {
    public var provider: UsageProviderKind
    public var totalTokens: Int
    public var costUsd: Double
    public var id: String { provider.rawValue }

    public init(provider: UsageProviderKind, totalTokens: Int, costUsd: Double) {
        self.provider = provider
        self.totalTokens = totalTokens
        self.costUsd = costUsd
    }
}

public struct UsageBucket: Codable, Sendable, Equatable, Identifiable {
    public var key: String
    public var totalTokens: Int
    public var costUsd: Double
    public var sessions: Int
    public var byProvider: [UsageProviderAmount]
    public var id: String { key }

    public init(key: String, totalTokens: Int, costUsd: Double, sessions: Int = 0, byProvider: [UsageProviderAmount] = []) {
        self.key = key
        self.totalTokens = totalTokens
        self.costUsd = costUsd
        self.sessions = sessions
        self.byProvider = byProvider
    }
}

public struct UsageCategoryCost: Sendable, Equatable {
    public var input: Double, cacheRead: Double, cacheWrite: Double, output: Double, unsplit: Double
    public init(input: Double = 0, cacheRead: Double = 0, cacheWrite: Double = 0, output: Double = 0, unsplit: Double = 0) {
        self.input = input
        self.cacheRead = cacheRead
        self.cacheWrite = cacheWrite
        self.output = output
        self.unsplit = unsplit
    }
}

public struct UsageSpeedCost: Sendable, Equatable {
    public var standard: Double, fast: Double, ultrafast: Double, premium: Double
    public init(standard: Double = 0, fast: Double = 0, ultrafast: Double = 0, premium: Double = 0) {
        self.standard = standard
        self.fast = fast
        self.ultrafast = ultrafast
        self.premium = premium
    }
}

/// Totals section. `UsageRouteSections.tsx:422-486`.
public struct UsageTotals: Codable, Sendable, Equatable {
    /// The names of the shared core, which has no cost by type or speed.
    private enum CodingKeys: String, CodingKey {
        case totalTokens, costUsd, sessions, cachedInputTokens, uncachedInputTokens, cacheCreationTokens
        case outputTokens, reasoningTokens, cacheSavingsUsd, unpricedShare, records
    }

    public var totalTokens: Int
    public var costUsd: Double
    public var sessions: Int
    public var cachedInputTokens: Int
    public var uncachedInputTokens: Int
    public var cacheCreationTokens: Int
    public var outputTokens: Int
    public var reasoningTokens: Int
    public var cacheSavingsUsd: Double
    public var unpricedShare: Double
    public var records: Int
    public var categoryCost: UsageCategoryCost?
    public var speedCost: UsageSpeedCost?

    public init(
        totalTokens: Int = 0,
        costUsd: Double = 0,
        sessions: Int = 0,
        cachedInputTokens: Int = 0,
        uncachedInputTokens: Int = 0,
        cacheCreationTokens: Int = 0,
        outputTokens: Int = 0,
        reasoningTokens: Int = 0,
        cacheSavingsUsd: Double = 0,
        unpricedShare: Double = 0,
        records: Int = 0,
        categoryCost: UsageCategoryCost? = nil,
        speedCost: UsageSpeedCost? = nil
    ) {
        self.totalTokens = totalTokens
        self.costUsd = costUsd
        self.sessions = sessions
        self.cachedInputTokens = cachedInputTokens
        self.uncachedInputTokens = uncachedInputTokens
        self.cacheCreationTokens = cacheCreationTokens
        self.outputTokens = outputTokens
        self.reasoningTokens = reasoningTokens
        self.cacheSavingsUsd = cacheSavingsUsd
        self.unpricedShare = unpricedShare
        self.records = records
        self.categoryCost = categoryCost
        self.speedCost = speedCost
    }

    public static let zero = UsageTotals()
}

public struct UsageModelRow: Codable, Sendable, Equatable, Identifiable {
    public var id: String
    public var provider: UsageProviderKind
    public var model: String
    public var totalTokens: Int
    public var costUsd: Double?

    public init(id: String, provider: UsageProviderKind, model: String, totalTokens: Int, costUsd: Double?) {
        self.id = id
        self.provider = provider
        self.model = model
        self.totalTokens = totalTokens
        self.costUsd = costUsd
    }
}

/// Model-filter and bucket identities from a usage summary.
public struct UsageModelIdentity: Sendable, Equatable {
    public var provider: UsageProviderKind?
    public var model: String
    public init(provider: UsageProviderKind? = nil, model: String) {
        self.provider = provider
        self.model = model
    }
}

public struct UsageModelChartData: Sendable, Equatable {
    public var filter: [UsageModelIdentity]?
    public var buckets: [UsageModelIdentity]
    public var periodModels: [UsageModelIdentity]
    public init(filter: [UsageModelIdentity]? = nil, buckets: [UsageModelIdentity] = [], periodModels: [UsageModelIdentity] = []) {
        self.filter = filter
        self.buckets = buckets
        self.periodModels = periodModels
    }
}

public struct UsageLimitWindow: Sendable, Equatable, Identifiable {
    public var id: String
    public var label: String
    public var usedPercent: Double
    public var resetsAt: Date?
    public var windowDurationMins: Double?
    public var kind: String?
    public var restoresPercent: Double?
    public var observedAt: Date?
    public var exhausted: Bool?

    public init(id: String, label: String, usedPercent: Double, resetsAt: Date? = nil, windowDurationMins: Double? = nil, kind: String? = nil, restoresPercent: Double? = nil, observedAt: Date? = nil, exhausted: Bool? = nil) {
        self.id = id
        self.label = label
        self.usedPercent = usedPercent
        self.resetsAt = resetsAt
        self.windowDurationMins = windowDurationMins
        self.kind = kind
        self.restoresPercent = restoresPercent
        self.observedAt = observedAt
        self.exhausted = exhausted
    }

    /// `packages/shared/src/usageLimits.ts:640-655`, routed through Rust `usageCalculateResetCountdown`.
    public func evenPaceRemaining(now: Date) -> Int? {
        guard let resetsAt, let minutes = windowDurationMins, minutes.isFinite, minutes > 0 else { return nil }
        return UsageRustBridge.resetCountdown(
            resetsAtEpochMs: Int64(saturating: (resetsAt.timeIntervalSince1970 * 1000).rounded()),
            nowEpochMs: Int64((now.timeIntervalSince1970 * 1000).rounded()),
            observedAtEpochMs: observedAt.map { Int64(saturating: ($0.timeIntervalSince1970 * 1000).rounded()) },
            windowDurationMins: Int32(clamping: Int(saturating: minutes.rounded()))
        )?.evenPaceRemainingPct
    }
}

/// `UsageLimitsPooled.tsx:56-67`.
public enum UsageLimitStatus: String, Sendable, Equatable {
    case ready, blocked, unknown, paused, reauth

    public var label: String {
        switch self {
        case .ready: return GoatL10n.sourceText("Ready")
        case .blocked: return GoatL10n.sourceText("Blocked")
        case .unknown: return GoatL10n.sourceText("No reading")
        case .paused: return GoatL10n.sourceText("Paused")
        case .reauth: return GoatL10n.sourceText("Sign in again")
        }
    }
}

public struct UsageResetCreditOption: Identifiable, Sendable, Equatable {
    public var id: String { creditID }
    public var creditID: String
    public var label: String { didSet { usesDefaultLabel = false } }
    public var availableCount: Int
    public var expiresAt: Date?
    public var confirmDescription: String { didSet { usesDefaultDescription = false } }
    var usesDefaultLabel = false
    private var usesDefaultDescription = false

    func displayLabel(locale: Locale) -> String {
        usesDefaultLabel ? GoatL10n.sourceText("Reset window", locale: locale) : label
    }

    func displayDescription(locale: Locale) -> String {
        usesDefaultDescription
            ? GoatL10n.sourceText("Redeeming a reset credit clears your current rate-limit window.", locale: locale)
            : confirmDescription
    }

    public init(
        creditID: String,
        label: String,
        availableCount: Int,
        expiresAt: Date? = nil,
        confirmDescription: String? = nil
    ) {
        self.creditID = creditID
        self.label = label
        self.availableCount = availableCount
        self.expiresAt = expiresAt
        self.usesDefaultDescription = confirmDescription == nil
        self.confirmDescription = confirmDescription
            ?? GoatL10n.sourceText("Redeeming a reset credit clears your current rate-limit window.")
    }
}

public struct UsageResetCreditResult: Sendable, Equatable {
    public var outcome: UsageResetCreditOutcome
    public var warning: String?

    public init(outcome: UsageResetCreditOutcome, warning: String? = nil) {
        self.outcome = outcome
        self.warning = warning
    }
}

public struct UsageResetCredits: Sendable, Equatable {
    public var availableCount: Int
    public var expiresIn: String?
    public var canManage: Bool
    public var nextCreditID: String?
    public var nextExpiresAt: Date?
    public var options: [UsageResetCreditOption]
    public var environmentID: String?
    public var providerInstanceID: String?

    /// RN UsageLimitsSection.tsx:280-303.
    public var showsAction: Bool { availableCount > 0 }
    public func actionDisabled(busy: Bool) -> Bool { busy || !canManage }

    public init(
        availableCount: Int,
        expiresIn: String? = nil,
        canManage: Bool = false,
        nextCreditID: String? = nil,
        nextExpiresAt: Date? = nil,
        options: [UsageResetCreditOption] = [],
        environmentID: String? = nil,
        providerInstanceID: String? = nil
    ) {
        self.availableCount = availableCount
        self.expiresIn = expiresIn
        self.canManage = canManage
        self.nextCreditID = nextCreditID
        self.nextExpiresAt = nextExpiresAt
        self.options = options
        self.environmentID = environmentID
        self.providerInstanceID = providerInstanceID
    }
}

public struct UsageLimitAccount: Sendable, Equatable, Identifiable {
    public var id: String
    public var provider: UsageProviderKind
    public var name: String
    public var email: String?
    public var plan: String?
    public var status: UsageLimitStatus
    public var releaseAt: Date?
    public var note: String?
    public var alsoVia: [String]
    public var windows: [UsageLimitWindow]
    public var resetCredits: UsageResetCredits?
    public var signedInLabels: [String]
    public var sourceLabel: String?
    public var zeroSpendCap: Bool?
    public var checkedAt: Date?
    /// Why the host has no limits for this account, when it said so.
    public var unreadableReason: String?

    public init(
        id: String,
        provider: UsageProviderKind,
        name: String,
        email: String? = nil,
        plan: String? = nil,
        status: UsageLimitStatus = .unknown,
        releaseAt: Date? = nil,
        note: String? = nil,
        alsoVia: [String] = [],
        windows: [UsageLimitWindow] = [],
        resetCredits: UsageResetCredits? = nil,
        signedInLabels: [String] = [],
        sourceLabel: String? = nil,
        zeroSpendCap: Bool? = nil,
        checkedAt: Date? = nil,
        unreadableReason: String? = nil
    ) {
        self.id = id
        self.provider = provider
        self.name = name
        self.email = email
        self.plan = plan
        self.status = status
        self.releaseAt = releaseAt
        self.note = note
        self.alsoVia = alsoVia
        self.windows = windows
        self.resetCredits = resetCredits
        self.signedInLabels = signedInLabels
        self.sourceLabel = sourceLabel
        self.zeroSpendCap = zeroSpendCap
        self.checkedAt = checkedAt
        self.unreadableReason = unreadableReason
    }
}

public enum UsageContractMismatch: Sendable, Equatable {
    case serverBehind, clientBehind
}

/// One paired environment's usage. The screen filters this; it does not fetch per range.
public struct UsageEnvironmentRecord: Sendable, Equatable, Identifiable {
    public var id: String
    public var label: String
    public var enabled: Bool
    public var connected: Bool
    public var hubEnabled: Bool
    public var canReadDiagnostics: Bool
    public var error: String?
    public var isSnapshot: Bool
    public var contractMismatch: UsageContractMismatch?
    public var hasSummary: Bool
    public var daily: [UsageBucket]
    public var hourly: [UsageBucket]
    public var totals: UsageTotals
    public var providers: [UsageProviderAmount]
    public var models: [UsageModelRow]
    public var limits: [UsageLimitAccount]
    public var chatGPTUsageAccounts: [String]
    public var modelChartData: UsageModelChartData?

    public init(
        id: String,
        label: String,
        enabled: Bool,
        connected: Bool,
        hubEnabled: Bool = false,
        canReadDiagnostics: Bool = true,
        error: String? = nil,
        isSnapshot: Bool = false,
        contractMismatch: UsageContractMismatch? = nil,
        hasSummary: Bool = false,
        daily: [UsageBucket] = [],
        hourly: [UsageBucket] = [],
        totals: UsageTotals = .zero,
        providers: [UsageProviderAmount] = [],
        models: [UsageModelRow] = [],
        limits: [UsageLimitAccount] = [],
        chatGPTUsageAccounts: [String] = [],
        modelChartData: UsageModelChartData? = nil
    ) {
        self.id = id
        self.label = label
        self.enabled = enabled
        self.connected = connected
        self.hubEnabled = hubEnabled
        self.canReadDiagnostics = canReadDiagnostics
        self.error = error
        self.isSnapshot = isSnapshot
        self.contractMismatch = contractMismatch
        self.hasSummary = hasSummary
        self.daily = daily
        self.hourly = hourly
        self.totals = totals
        self.providers = providers
        self.models = models
        self.limits = limits
        self.chatGPTUsageAccounts = chatGPTUsageAccounts
        self.modelChartData = modelChartData
    }

    public var fleetEnvironment: FleetTabEnvironment {
        FleetTabEnvironment(enabled: enabled, connected: connected, hubEnabled: hubEnabled)
    }

    public var hasSavedTotals: Bool {
        hasSummary || totals.totalTokens > 0 || totals.costUsd > 0 || !daily.isEmpty
    }
}

public struct UsagePeer: Sendable, Equatable, Identifiable {
    public var id: String
    public var name: String
    public var viaEnvironmentID: String
    public var online: Bool

    public init(id: String, name: String, viaEnvironmentID: String, online: Bool) {
        self.id = id
        self.name = name
        self.viaEnvironmentID = viaEnvironmentID
        self.online = online
    }
}

public struct UsageFleetMachine: Sendable, Equatable, Identifiable {
    public var id: String
    public var name: String
    public var online: Bool
    public var runningCount: Int
    public var needsAttention: Int
    public var statusLabel: String

    public init(id: String, name: String, online: Bool, runningCount: Int = 0, needsAttention: Int = 0, statusLabel: String) {
        self.id = id
        self.name = name
        self.online = online
        self.runningCount = runningCount
        self.needsAttention = needsAttention
        self.statusLabel = statusLabel
    }
}

/// What `UsageServiceProtocol` returns. Production passes no service, so this stays empty.
public struct UsageSnapshot: Sendable, Equatable {
    public var environments: [UsageEnvironmentRecord]
    public var peers: [UsagePeer]
    public var fleetMachines: [UsageFleetMachine]
    public var duplicateSources: [String]
    public var sourceMessages: [String]
    public var readsThreads: Bool
    public var fleetLedgerStatus: UsageFleetLedgerStatus?
    public var fleetLedgerHost: String?
    public var fleetLedgerMachines: [UsageMachineLedgerRow]
    /// Number of fleet machines omitted by the host scope cap (`crates/goat2-contracts/src/usage.rs:871`).
    public var fleetOmittedMachines: Int
    /// Ledger for "All machines". Nil until a client can read other machines.
    public var fleetTotals: UsageTotals?
    public var fleetProviders: [UsageProviderAmount]
    public var fleetDaily: [UsageBucket]
    public var fleetHourly: [UsageBucket]
    /// Scoped machine ledgers, keyed by machine ID (RN ledger/UsageLedgerScope.tsx:180-210).
    public var peerLedgers: [String: UsageEnvironmentRecord]
    /// Fleet readings have no local account actions (RN UsagePeerLimits.tsx:13-15).
    public var peerLimits: [String: [UsageLimitAccount]]

    public init(
        environments: [UsageEnvironmentRecord] = [],
        peers: [UsagePeer] = [],
        fleetMachines: [UsageFleetMachine] = [],
        duplicateSources: [String] = [],
        sourceMessages: [String] = [],
        readsThreads: Bool = false,
        fleetLedgerStatus: UsageFleetLedgerStatus? = nil,
        fleetLedgerHost: String? = nil,
        fleetLedgerMachines: [UsageMachineLedgerRow] = [],
        fleetOmittedMachines: Int = 0,
        fleetTotals: UsageTotals? = nil,
        fleetProviders: [UsageProviderAmount] = [],
        fleetDaily: [UsageBucket] = [],
        fleetHourly: [UsageBucket] = [],
        peerLedgers: [String: UsageEnvironmentRecord] = [:],
        peerLimits: [String: [UsageLimitAccount]] = [:]
    ) {
        self.environments = environments
        self.peers = peers
        self.fleetMachines = fleetMachines
        self.duplicateSources = duplicateSources
        self.sourceMessages = sourceMessages
        self.readsThreads = readsThreads
        self.fleetLedgerStatus = fleetLedgerStatus
        self.fleetLedgerHost = fleetLedgerHost
        self.fleetLedgerMachines = fleetLedgerMachines
        self.fleetOmittedMachines = max(0, fleetOmittedMachines)
        self.fleetTotals = fleetTotals
        self.fleetProviders = fleetProviders
        self.fleetDaily = fleetDaily
        self.fleetHourly = fleetHourly
        self.peerLedgers = peerLedgers
        self.peerLimits = peerLimits
    }

    public static let noEnvironments = UsageSnapshot()
}

public enum UsageTokensPhase: Sendable, Equatable {
    case loading(String)
    case message(String)
    case diagnostics([String])
    case content
}

/// `UsageRouteScreen.tsx:809-827`, without the live progress atom the client does not expose.
public func usageEnvironmentSubtitle(_ environment: UsageEnvironmentRecord, refreshing: Bool = false) -> String {
    switch environment.contractMismatch {
    case .serverBehind:
        return GoatL10n.sourceText("\(environment.label) runs an older server version and is excluded from totals.")
    case .clientBehind:
        return GoatL10n.sourceText("This client is older than the server on \(environment.label); its usage is excluded from totals.")
    case nil: break
    }
    if let error = environment.error?.trimmingCharacters(in: .whitespacesAndNewlines), !error.isEmpty {
        return environment.hasSavedTotals ? GoatL10n.sourceText("\(error) Showing saved totals.") : error
    }
    if !environment.connected {
        return environment.hasSavedTotals ? GoatL10n.sourceText("Disconnected · showing saved usage") : GoatL10n.sourceText("Waiting for connection…")
    }
    if refreshing {
        return environment.hasSavedTotals ? GoatL10n.sourceText("Updating usage…") : GoatL10n.sourceText("Loading usage…")
    }
    return GoatL10n.sourceText("Usage up to date")
}
