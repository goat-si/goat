import Foundation

/// Which of the 4 Server Controls pages is being rendered (`SettingsServerControlsRouteScreen.tsx`).
public enum ServerControlsPage: String, CaseIterable, Sendable, Hashable {
    case newThreads = "new-threads"
    case sourceControl = "source-control"
    case agentBehavior = "agent-behavior"
    case maintenance = "maintenance"

    public init?(route: SettingsRouteName) {
        switch route {
        case .settingsEnvironmentNewThreads: self = .newThreads
        case .settingsEnvironmentSourceControl: self = .sourceControl
        case .settingsEnvironmentAgentBehavior: self = .agentBehavior
        case .settingsEnvironmentMaintenance: self = .maintenance
        default: return nil
        }
    }

    public var routeName: SettingsRouteName {
        switch self {
        case .newThreads: .settingsEnvironmentNewThreads
        case .sourceControl: .settingsEnvironmentSourceControl
        case .agentBehavior: .settingsEnvironmentAgentBehavior
        case .maintenance: .settingsEnvironmentMaintenance
        }
    }
}

public enum ServerThreadEnvMode: String, CaseIterable, Sendable, Hashable, Identifiable {
    case local
    case worktree
    public var id: String { rawValue }
    public var label: String { self == .local ? GoatL10n.sourceText("Local") : GoatL10n.sourceText("New worktree") }
    public var detail: String {
        self == .local
            ? GoatL10n.sourceText("Start new threads in the existing workspace.")
            : GoatL10n.sourceText("Give each new thread a separate checkout.")
    }
}

public enum ServerWorktreeSubmodules: String, CaseIterable, Sendable, Hashable, Identifiable {
    case recursive
    case topLevel = "top-level"
    case none
    public var id: String { rawValue }
    public var label: String {
        switch self {
        case .recursive: GoatL10n.sourceText("Recursive")
        case .topLevel: GoatL10n.sourceText("Top level only")
        case .none: GoatL10n.sourceText("Skip")
        }
    }
    public var detail: String {
        switch self {
        case .recursive: GoatL10n.sourceText("Initialize nested submodules too.")
        case .topLevel: GoatL10n.sourceText("Skip submodules declared inside other submodules.")
        case .none: GoatL10n.sourceText("Leave submodules empty for a setup script.")
        }
    }
}

public enum ServerRuntimeMode: String, CaseIterable, Sendable, Hashable, Identifiable {
    case fullAccess = "full-access"
    case approvalRequired = "approval-required"
    public var id: String { rawValue }
    public var label: String { self == .fullAccess ? GoatL10n.sourceText("Full access") : GoatL10n.sourceText("Ask on risky actions") }
    public var detail: String {
        self == .fullAccess
            ? GoatL10n.sourceText("Run commands and edit files without pausing for routine approvals.")
            : GoatL10n.sourceText("Ask before shell commands, file writes, or external actions.")
    }
}

public enum ServerCodexTurnSurvival: String, CaseIterable, Sendable, Hashable, Identifiable {
    case off
    case restart
    case always
    public var id: String { rawValue }
    public var label: String {
        switch self {
        case .off: GoatL10n.sourceText("Off")
        case .restart: GoatL10n.sourceText("Restarts and updates (default)")
        case .always: GoatL10n.sourceText("Also after quitting the app")
        }
    }
}

public enum ServerCodexIsolation: String, CaseIterable, Sendable, Hashable, Identifiable {
    case thread
    case shared
    public var id: String { rawValue }
    public var label: String {
        self == .thread ? GoatL10n.sourceText("One per thread (default)") : GoatL10n.sourceText("Shared")
    }
}

public enum ServerBranchNamingMode: String, CaseIterable, Sendable, Hashable, Identifiable {
    case staticPrefix = "static"
    case semantic
    case custom
    public var id: String { rawValue }
    public var label: String {
        switch self {
        case .staticPrefix: GoatL10n.sourceText("Static prefix")
        case .semantic: GoatL10n.sourceText("Semantic prefix")
        case .custom: GoatL10n.sourceText("Custom instructions")
        }
    }
    public var detail: String {
        switch self {
        case .staticPrefix: GoatL10n.sourceText("Add your prefix to the generated branch name.")
        case .semantic: GoatL10n.sourceText("Let the model choose feat/, fix/, refactor/, or another prefix.")
        case .custom: GoatL10n.sourceText("Generate the complete name with no added prefix or suffix.")
        }
    }
}

public enum ServerResponseStreamingMode: String, CaseIterable, Sendable, Hashable, Identifiable {
    case turn
    case paragraph
    public var id: String { rawValue }
    public var label: String { self == .turn ? GoatL10n.sourceText("After the turn") : GoatL10n.sourceText("Finished paragraphs") }
    public var detail: String {
        self == .turn
            ? GoatL10n.sourceText("Show the answer when the agent finishes.")
            : GoatL10n.sourceText("Show each paragraph or code block as it completes.")
    }
}

public enum ServerAgentToolListing: String, CaseIterable, Sendable, Hashable, Identifiable {
    case core
    case full
    case coreEval = "core_eval"
    public var id: String { rawValue }
    public var label: String {
        switch self {
        case .core: GoatL10n.sourceText("Core (default)")
        case .full: GoatL10n.sourceText("All tools")
        case .coreEval: GoatL10n.sourceText("Core + goat_eval")
        }
    }
    public var detail: String {
        switch self {
        case .core: GoatL10n.sourceText("Two GOAT tools that look up and run the rest.")
        case .full: GoatL10n.sourceText("Every tool up front. Can make each agent's first prompt much larger.")
        case .coreEval: GoatL10n.sourceText("Core, plus goat_eval to run several GOAT calls as one program. Opt-in while measured.")
        }
    }
}

public enum ServerWorkspaceAccess: String, CaseIterable, Sendable, Hashable, Identifiable {
    case off
    case read
    case readWrite = "read_write"
    public var id: String { rawValue }
    public var label: String {
        switch self {
        case .off: GoatL10n.sourceText("Off")
        case .read: GoatL10n.sourceTextInContext("access", "Read")
        case .readWrite: GoatL10n.sourceText("Read and write")
        }
    }
}

public enum ServerTerminalAccess: String, CaseIterable, Sendable, Hashable, Identifiable {
    case off
    case read
    case operate
    public var id: String { rawValue }
    public var label: String {
        switch self {
        case .off: GoatL10n.sourceText("Off")
        case .read: GoatL10n.sourceTextInContext("access", "Read")
        case .operate: GoatL10n.sourceText("Operate")
        }
    }
}

public enum ServerTelemetryConsent: String, CaseIterable, Sendable, Hashable {
    case granted
    case declined
    case unset
}

/// Built-in skills managed via `disabledBuiltInSkills` (`BuiltInSkillsSettingsSection.tsx`).
public enum ServerBuiltInSkillName: String, CaseIterable, Sendable, Hashable, Identifiable {
    case goatDiscipline = "goat-discipline"
    case goatDocs = "goat-docs"
    case computerUse = "computer-use"
    case screenCode = "screen-code"

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .goatDiscipline: GoatL10n.sourceText("Development discipline skill")
        case .goatDocs: GoatL10n.sourceText("GOAT Docs skill")
        case .computerUse: GoatL10n.sourceText("Computer Use skill")
        case .screenCode: GoatL10n.sourceText("Screen Code skill")
        }
    }

    public var compactSubtitle: String {
        switch self {
        case .goatDiscipline: GoatL10n.sourceText("$goat-discipline · Code-change guidance")
        case .goatDocs: GoatL10n.sourceText("$goat-docs · GOAT user guide answers")
        case .computerUse: GoatL10n.sourceText("Built in. Teaches agents to work one window at a time: look, act once, check the result, and hand sign-ins and other private steps to you. Off keeps the tools without the skill.")
        case .screenCode: GoatL10n.sourceText("Built in. Teaches agents to run bounded screen cells on attached browser or desktop targets. Off keeps the tools without this guide.")
        }
    }

    public var fullDescription: String {
        switch self {
        case .goatDiscipline:
            GoatL10n.sourceText("Built in. On a turn whose message names $goat-discipline, agents get GOAT's longer guidance for code changes. Off keeps it out of the $ menu and out of turns.")
        case .goatDocs:
            GoatL10n.sourceText("Built in. On a turn whose message names $goat-docs, agents answer questions about GOAT from its user guides and cite them. Off keeps it out of the $ menu and out of turns.")
        case .computerUse, .screenCode:
            compactSubtitle
        }
    }
}

/// Read-only display state for Strict Input Guards (PR #6859 / #6753).
/// `.unavailable` prevents lying `"Off"` when the connected host has not delivered `cuaStrictInputGuards`.
public enum ServerControlsStrictGuardsDisplay: Equatable, Sendable {
    case on
    case off
    case mixed
    case unavailable

    public var label: String {
        switch self {
        case .on: GoatL10n.sourceText("On")
        case .off: GoatL10n.sourceText("Off")
        case .mixed: GoatL10n.sourceText("Mixed")
        case .unavailable: GoatL10n.sourceText("Managed on host desktop")
        }
    }
}

/// Wire contract selector so GOAT 2 hosts only receive canonical `ClientFrame::UpdateSettings` fields.
public enum ServerControlsWireContract: Equatable, Sendable {
    case goat2
    case legacyV1
}

public struct ServerControlsCapabilities: Equatable, Sendable {
    public var projectSettingsOverrides: Bool
    public var threadRestartContinuation: Bool
    public var offeredSourceControlProviders: Bool
    public var codexTurnSurvival: Bool
    public var codexAppServerIsolation: Bool
    public var keepAwakeWhileAgentsWork: Bool
    public var automaticServerUpdates: Bool
    public var blockedBrowserHosts: Bool
    public var telemetryConsent: Bool
    public var builtInSkills: [ServerBuiltInSkillName]
    /// False when the host takes these fields only from a UI on the computer itself, whatever the phone's scopes
    /// (`phone_policy.rs` UpdateSettings `only_phone_fields`).
    public var phoneMayWrite: Bool

    public init(
        projectSettingsOverrides: Bool = true,
        threadRestartContinuation: Bool = true,
        offeredSourceControlProviders: Bool = true,
        codexTurnSurvival: Bool = true,
        codexAppServerIsolation: Bool = true,
        keepAwakeWhileAgentsWork: Bool = true,
        automaticServerUpdates: Bool = true,
        blockedBrowserHosts: Bool = true,
        telemetryConsent: Bool = true,
        builtInSkills: [ServerBuiltInSkillName] = [.goatDiscipline, .goatDocs],
        phoneMayWrite: Bool = true
    ) {
        self.projectSettingsOverrides = projectSettingsOverrides
        self.threadRestartContinuation = threadRestartContinuation
        self.offeredSourceControlProviders = offeredSourceControlProviders
        self.codexTurnSurvival = codexTurnSurvival
        self.codexAppServerIsolation = codexAppServerIsolation
        self.keepAwakeWhileAgentsWork = keepAwakeWhileAgentsWork
        self.automaticServerUpdates = automaticServerUpdates
        self.blockedBrowserHosts = blockedBrowserHosts
        self.telemetryConsent = telemetryConsent
        self.builtInSkills = builtInSkills
        self.phoneMayWrite = phoneMayWrite
    }

    public static let allEnabled = ServerControlsCapabilities()

    /// Honest default capability set for a paired GOAT 2 host (`crates/goat2-contracts/src/subscribe/client_frame_host_settings.rs`).
    public static let goat2Host = ServerControlsCapabilities(
        projectSettingsOverrides: false,
        threadRestartContinuation: false,
        offeredSourceControlProviders: false,
        codexTurnSurvival: false,
        codexAppServerIsolation: false,
        keepAwakeWhileAgentsWork: true,
        automaticServerUpdates: true,
        blockedBrowserHosts: true,
        telemetryConsent: false,
        builtInSkills: [.goatDiscipline, .goatDocs],
        phoneMayWrite: false
    )
}

/// Complete host settings state rendered by the 4 Server Controls pages.
public struct ServerControlsSettings: Equatable, Sendable {
    public var defaultThreadEnvMode: ServerThreadEnvMode?
    public var worktreeSubmodules: ServerWorktreeSubmodules?
    public var defaultRuntimeMode: ServerRuntimeMode
    public var codexTurnsSurviveServerStop: ServerCodexTurnSurvival
    public var codexAppServerIsolation: ServerCodexIsolation

    public var branchNamingMode: ServerBranchNamingMode
    public var branchNamePrefix: String
    public var branchNameInstructions: String
    public var removeAgentCreditsOnMerge: Bool
    public var offeredSourceControlProviders: [String: Bool]
    public var defaultAutoPull: Bool
    public var ghqCloneLayout: Bool
    public var newWorktreesStartFromOrigin: Bool

    public var agentWorkspaceAccess: ServerWorkspaceAccess
    public var agentTerminalAccess: ServerTerminalAccess
    public var disabledBuiltInSkills: [String]
    public var finalConfirm: Bool
    public var responseStreamingMode: ServerResponseStreamingMode
    public var enableAgentBrowserAccess: Bool
    public var blockedBrowserHosts: [String]
    public var enableCua: Bool
    /// Strictly read-only on mobile (PR #6859 / #6753). `nil` when the host has not reported it
    /// (prevents fabricating `"Off"`). Never included in `ServerControlsPatch`.
    public var cuaStrictInputGuards: Bool?
    /// Where browser captures hide secrets: "all", "skip-localhost" or "off". Read-only here, since the computer takes
    /// this change only from its own app (phone_policy.rs). nil when the computer has not reported it.
    public var browserCaptureRedaction: String?
    public var cuaAllowedApps: [String]
    public var agentToolListing: ServerAgentToolListing
    public var standingInstructions: String

    public var keepAwakeWhileAgentsWork: Bool
    public var enableProviderUpdateChecks: Bool
    public var automaticServerUpdates: Bool
    public var continueThreadsAfterServerUpdate: Bool
    public var telemetryConsent: ServerTelemetryConsent

    public init(
        defaultThreadEnvMode: ServerThreadEnvMode? = nil,
        worktreeSubmodules: ServerWorktreeSubmodules? = nil,
        defaultRuntimeMode: ServerRuntimeMode = .fullAccess,
        codexTurnsSurviveServerStop: ServerCodexTurnSurvival = .restart,
        codexAppServerIsolation: ServerCodexIsolation = .thread,
        branchNamingMode: ServerBranchNamingMode = .semantic,
        branchNamePrefix: String = "",
        branchNameInstructions: String = "",
        removeAgentCreditsOnMerge: Bool = false,
        offeredSourceControlProviders: [String: Bool] = ["github": true, "gitlab": true],
        defaultAutoPull: Bool = false,
        ghqCloneLayout: Bool = false,
        newWorktreesStartFromOrigin: Bool = true,
        agentWorkspaceAccess: ServerWorkspaceAccess = .off,
        agentTerminalAccess: ServerTerminalAccess = .off,
        disabledBuiltInSkills: [String] = [],
        finalConfirm: Bool = false,
        responseStreamingMode: ServerResponseStreamingMode = .paragraph,
        enableAgentBrowserAccess: Bool = true,
        blockedBrowserHosts: [String] = [],
        enableCua: Bool = true,
        cuaStrictInputGuards: Bool? = nil,
        browserCaptureRedaction: String? = nil,
        cuaAllowedApps: [String] = [],
        agentToolListing: ServerAgentToolListing = .core,
        standingInstructions: String = "",
        keepAwakeWhileAgentsWork: Bool = true,
        enableProviderUpdateChecks: Bool = true,
        automaticServerUpdates: Bool = true,
        continueThreadsAfterServerUpdate: Bool = true,
        telemetryConsent: ServerTelemetryConsent = .unset
    ) {
        self.defaultThreadEnvMode = defaultThreadEnvMode
        self.worktreeSubmodules = worktreeSubmodules
        self.defaultRuntimeMode = defaultRuntimeMode
        self.codexTurnsSurviveServerStop = codexTurnsSurviveServerStop
        self.codexAppServerIsolation = codexAppServerIsolation
        self.branchNamingMode = branchNamingMode
        self.branchNamePrefix = branchNamePrefix
        self.branchNameInstructions = branchNameInstructions
        self.removeAgentCreditsOnMerge = removeAgentCreditsOnMerge
        self.offeredSourceControlProviders = offeredSourceControlProviders
        self.defaultAutoPull = defaultAutoPull
        self.ghqCloneLayout = ghqCloneLayout
        self.newWorktreesStartFromOrigin = newWorktreesStartFromOrigin
        self.agentWorkspaceAccess = agentWorkspaceAccess
        self.agentTerminalAccess = agentTerminalAccess
        self.disabledBuiltInSkills = disabledBuiltInSkills
        self.finalConfirm = finalConfirm
        self.responseStreamingMode = responseStreamingMode
        self.enableAgentBrowserAccess = enableAgentBrowserAccess
        self.blockedBrowserHosts = blockedBrowserHosts
        self.enableCua = enableCua
        self.cuaStrictInputGuards = cuaStrictInputGuards
        self.browserCaptureRedaction = browserCaptureRedaction
        self.cuaAllowedApps = cuaAllowedApps
        self.agentToolListing = agentToolListing
        self.standingInstructions = standingInstructions
        self.keepAwakeWhileAgentsWork = keepAwakeWhileAgentsWork
        self.enableProviderUpdateChecks = enableProviderUpdateChecks
        self.automaticServerUpdates = automaticServerUpdates
        self.continueThreadsAfterServerUpdate = continueThreadsAfterServerUpdate
        self.telemetryConsent = telemetryConsent
    }

    public mutating func apply(_ patch: ServerControlsPatch) {
        if let v = patch.defaultThreadEnvMode { defaultThreadEnvMode = v }
        if let v = patch.worktreeSubmodules { worktreeSubmodules = v }
        if let v = patch.defaultRuntimeMode { defaultRuntimeMode = v }
        if let v = patch.codexTurnsSurviveServerStop { codexTurnsSurviveServerStop = v }
        if let v = patch.codexAppServerIsolation { codexAppServerIsolation = v }
        if let v = patch.branchNamingMode { branchNamingMode = v }
        if let v = patch.branchNamePrefix { branchNamePrefix = v }
        if let v = patch.branchNameInstructions { branchNameInstructions = v }
        if let v = patch.removeAgentCreditsOnMerge { removeAgentCreditsOnMerge = v }
        if let map = patch.offeredSourceControlProviders {
            for (k, v) in map { offeredSourceControlProviders[k] = v }
        }
        if let v = patch.defaultAutoPull { defaultAutoPull = v }
        if let v = patch.ghqCloneLayout { ghqCloneLayout = v }
        if let v = patch.newWorktreesStartFromOrigin { newWorktreesStartFromOrigin = v }
        if let v = patch.agentWorkspaceAccess { agentWorkspaceAccess = v }
        if let v = patch.agentTerminalAccess { agentTerminalAccess = v }
        if let v = patch.disabledBuiltInSkills { disabledBuiltInSkills = v }
        if let v = patch.finalConfirm { finalConfirm = v }
        if let v = patch.responseStreamingMode { responseStreamingMode = v }
        if let v = patch.enableAgentBrowserAccess { enableAgentBrowserAccess = v }
        if let v = patch.blockedBrowserHosts { blockedBrowserHosts = v }
        if let v = patch.enableCua { enableCua = v }
        if let v = patch.agentToolListing { agentToolListing = v }
        if let v = patch.standingInstructions { standingInstructions = v }
        if let v = patch.keepAwakeWhileAgentsWork { keepAwakeWhileAgentsWork = v }
        if let v = patch.enableProviderUpdateChecks { enableProviderUpdateChecks = v }
        if let v = patch.automaticServerUpdates { automaticServerUpdates = v }
        if let v = patch.continueThreadsAfterServerUpdate { continueThreadsAfterServerUpdate = v }
        if let v = patch.telemetryConsent { telemetryConsent = v }
    }
}

/// Partial write patch sent to `update_settings`.
/// SECURITY / POLICY INVARIANT (#6859 / #6753): `cuaStrictInputGuards` is deliberately absent
/// so mobile can never mutate Strict Input Guards.
public struct ServerControlsPatch: Equatable, Sendable {
    public var defaultThreadEnvMode: ServerThreadEnvMode??
    public var worktreeSubmodules: ServerWorktreeSubmodules??
    public var defaultRuntimeMode: ServerRuntimeMode?
    public var codexTurnsSurviveServerStop: ServerCodexTurnSurvival?
    public var codexAppServerIsolation: ServerCodexIsolation?
    public var branchNamingMode: ServerBranchNamingMode?
    public var branchNamePrefix: String?
    public var branchNameInstructions: String?
    public var removeAgentCreditsOnMerge: Bool?
    public var offeredSourceControlProviders: [String: Bool]?
    public var defaultAutoPull: Bool?
    public var ghqCloneLayout: Bool?
    public var newWorktreesStartFromOrigin: Bool?
    public var agentWorkspaceAccess: ServerWorkspaceAccess?
    public var agentTerminalAccess: ServerTerminalAccess?
    public var disabledBuiltInSkills: [String]?
    public var finalConfirm: Bool?
    public var responseStreamingMode: ServerResponseStreamingMode?
    public var enableAgentBrowserAccess: Bool?
    public var blockedBrowserHosts: [String]?
    public var enableCua: Bool?
    public var agentToolListing: ServerAgentToolListing?
    public var standingInstructions: String?
    public var keepAwakeWhileAgentsWork: Bool?
    public var enableProviderUpdateChecks: Bool?
    public var automaticServerUpdates: Bool?
    public var continueThreadsAfterServerUpdate: Bool?
    public var telemetryConsent: ServerTelemetryConsent?

    public init() {}

    public var isEmpty: Bool {
        ServerControlsWireCodec.encodePatch(self, wireContract: .legacyV1).isEmpty
    }

    public mutating func merge(_ other: ServerControlsPatch) {
        if let v = other.defaultThreadEnvMode { defaultThreadEnvMode = v }
        if let v = other.worktreeSubmodules { worktreeSubmodules = v }
        if let v = other.defaultRuntimeMode { defaultRuntimeMode = v }
        if let v = other.codexTurnsSurviveServerStop { codexTurnsSurviveServerStop = v }
        if let v = other.codexAppServerIsolation { codexAppServerIsolation = v }
        if let v = other.branchNamingMode { branchNamingMode = v }
        if let v = other.branchNamePrefix { branchNamePrefix = v }
        if let v = other.branchNameInstructions { branchNameInstructions = v }
        if let v = other.removeAgentCreditsOnMerge { removeAgentCreditsOnMerge = v }
        if let map = other.offeredSourceControlProviders {
            var merged = offeredSourceControlProviders ?? [:]
            for (k, v) in map { merged[k] = v }
            offeredSourceControlProviders = merged
        }
        if let v = other.defaultAutoPull { defaultAutoPull = v }
        if let v = other.ghqCloneLayout { ghqCloneLayout = v }
        if let v = other.newWorktreesStartFromOrigin { newWorktreesStartFromOrigin = v }
        if let v = other.agentWorkspaceAccess { agentWorkspaceAccess = v }
        if let v = other.agentTerminalAccess { agentTerminalAccess = v }
        if let v = other.disabledBuiltInSkills { disabledBuiltInSkills = v }
        if let v = other.finalConfirm { finalConfirm = v }
        if let v = other.responseStreamingMode { responseStreamingMode = v }
        if let v = other.enableAgentBrowserAccess { enableAgentBrowserAccess = v }
        if let v = other.blockedBrowserHosts { blockedBrowserHosts = v }
        if let v = other.enableCua { enableCua = v }
        if let v = other.agentToolListing { agentToolListing = v }
        if let v = other.standingInstructions { standingInstructions = v }
        if let v = other.keepAwakeWhileAgentsWork { keepAwakeWhileAgentsWork = v }
        if let v = other.enableProviderUpdateChecks { enableProviderUpdateChecks = v }
        if let v = other.automaticServerUpdates { automaticServerUpdates = v }
        if let v = other.continueThreadsAfterServerUpdate { continueThreadsAfterServerUpdate = v }
        if let v = other.telemetryConsent { telemetryConsent = v }
    }
}

public struct ServerControlsEnvironmentState: Identifiable, Equatable, Sendable {
    public var id: String { environmentID }
    public let environmentID: String
    public let label: String
    public var canWrite: Bool
    public var settings: ServerControlsSettings
    public var capabilities: ServerControlsCapabilities
    public var computerUseReadiness: SettingsComputerUseReadinessInfo?
    public var computerUseEmergencyStopped: Bool

    public init(
        environmentID: String,
        label: String,
        canWrite: Bool,
        settings: ServerControlsSettings,
        capabilities: ServerControlsCapabilities = .allEnabled,
        computerUseReadiness: SettingsComputerUseReadinessInfo? = nil,
        computerUseEmergencyStopped: Bool = false
    ) {
        self.environmentID = environmentID
        self.label = label
        self.canWrite = canWrite
        self.settings = settings
        self.capabilities = capabilities
        self.computerUseReadiness = computerUseReadiness
        self.computerUseEmergencyStopped = computerUseEmergencyStopped
    }
}

/// Validates and normalizes blocked browser hosts (RN `BlockedBrowserHostsSettings.tsx`).
public enum ServerControlsBlockedHostValidator {
    public enum Result: Equatable, Sendable {
        case ok([String])
        case failure(String)
    }

    public static func add(existing: [String], rawInput: String) -> Result {
        var trimmed = rawInput.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        while trimmed.hasSuffix(".") { trimmed.removeLast() }
        guard !trimmed.isEmpty else {
            return .failure(GoatL10n.sourceText("Enter a hostname such as example.com."))
        }
        guard !trimmed.contains("://"),
              !trimmed.contains("/"),
              !trimmed.contains(" "),
              !trimmed.contains("?"),
              !trimmed.contains("#"),
              !trimmed.contains("@"),
              !trimmed.contains(":") else {
            return .failure(GoatL10n.sourceText("Enter a bare hostname without a scheme, port, or path."))
        }
        let labels = trimmed.split(separator: ".", omittingEmptySubsequences: false)
        guard !labels.isEmpty,
              labels.allSatisfy({ label in
                  !label.isEmpty
                      && label.count <= 63
                      && label.first != "-"
                      && label.last != "-"
                      && label.unicodeScalars.allSatisfy { s in
                          let v = s.value
                          return (v >= 0x30 && v <= 0x39) || (v >= 0x61 && v <= 0x7A) || s == "-"
                      }
              }) else {
            return .failure(GoatL10n.sourceText("Enter a valid hostname such as example.com."))
        }
        if existing.contains(trimmed) {
            return .failure(GoatL10n.sourceText("\(trimmed) is already blocked."))
        }
        return .ok(existing + [trimmed])
    }
}

/// Pure wire encoder/decoder for `update_settings` and host settings snapshots.
public enum ServerControlsWireCodec {
    /// Encodes a partial patch. Under `.goat2` (default), emits ONLY fields present on Rust
    /// `ClientFrame::UpdateSettings` (`crates/goat2-contracts/src/subscribe/client_frame_host_settings.rs`)
    /// so unknown GOAT 1 keys are never sent to a GOAT 2 host. Never emits `cuaStrictInputGuards`.
    public static func encodePatch(
        _ patch: ServerControlsPatch,
        wireContract: ServerControlsWireContract = .goat2
    ) -> [String: Any] {
        var dict: [String: Any] = [:]
        // Canonical GOAT 2 ClientFrame::UpdateSettings fields
        if let v = patch.newWorktreesStartFromOrigin { dict["newWorktreesStartFromOrigin"] = v }
        if let v = patch.disabledBuiltInSkills { dict["disabledBuiltInSkills"] = v }
        if let v = patch.finalConfirm { dict["finalConfirm"] = v }
        if let v = patch.enableAgentBrowserAccess { dict["enableAgentBrowserAccess"] = v }
        if let v = patch.blockedBrowserHosts { dict["blockedBrowserHosts"] = v }
        if let v = patch.enableCua { dict["computerUseEnabled"] = v }
        if let v = patch.agentToolListing { dict["agentToolListing"] = v.rawValue }
        if let v = patch.keepAwakeWhileAgentsWork { dict["keepAwakeWhileAgentsWork"] = v }
        if let v = patch.automaticServerUpdates { dict["automaticServerUpdates"] = v }

        guard wireContract == .legacyV1 else { return dict }
        // Legacy GOAT 1 fields (never sent on GOAT 2 Pen wire)
        if let opt = patch.defaultThreadEnvMode { dict["defaultThreadEnvMode"] = opt?.rawValue ?? NSNull() }
        if let opt = patch.worktreeSubmodules { dict["worktreeSubmodules"] = opt?.rawValue ?? NSNull() }
        if let v = patch.defaultRuntimeMode { dict["defaultRuntimeMode"] = v.rawValue }
        if let v = patch.codexTurnsSurviveServerStop { dict["codexTurnsSurviveServerStop"] = v.rawValue }
        if let v = patch.codexAppServerIsolation { dict["codexAppServerIsolation"] = v.rawValue }
        if let v = patch.branchNamingMode { dict["branchNamingMode"] = v.rawValue }
        if let v = patch.branchNamePrefix { dict["branchNamePrefix"] = v }
        if let v = patch.branchNameInstructions { dict["branchNameInstructions"] = v }
        if let v = patch.removeAgentCreditsOnMerge { dict["removeAgentCreditsOnMerge"] = v }
        if let v = patch.offeredSourceControlProviders { dict["offeredSourceControlProviders"] = v }
        if let v = patch.defaultAutoPull { dict["defaultAutoPull"] = v }
        if let v = patch.ghqCloneLayout { dict["ghqCloneLayout"] = v }
        if let v = patch.agentWorkspaceAccess { dict["agentWorkspaceAccess"] = v.rawValue }
        if let v = patch.agentTerminalAccess { dict["agentTerminalAccess"] = v.rawValue }
        if let v = patch.responseStreamingMode { dict["responseStreamingMode"] = v.rawValue }
        if let v = patch.standingInstructions { dict["standingInstructions"] = v }
        if let v = patch.enableProviderUpdateChecks { dict["enableProviderUpdateChecks"] = v }
        if let v = patch.continueThreadsAfterServerUpdate { dict["continueThreadsAfterServerUpdate"] = v }
        if let v = patch.telemetryConsent { dict["telemetryConsent"] = v.rawValue }
        return dict
    }

    public static func decodeSettings(from obj: [String: Any], fallback: ServerControlsSettings = ServerControlsSettings()) -> ServerControlsSettings {
        var out = fallback
        if let raw = obj["defaultThreadEnvMode"] as? String, let v = ServerThreadEnvMode(rawValue: raw) {
            out.defaultThreadEnvMode = v
        } else if obj["defaultThreadEnvMode"] is NSNull {
            out.defaultThreadEnvMode = nil
        }
        if let raw = obj["worktreeSubmodules"] as? String, let v = ServerWorktreeSubmodules(rawValue: raw) {
            out.worktreeSubmodules = v
        } else if obj["worktreeSubmodules"] is NSNull {
            out.worktreeSubmodules = nil
        }
        if let raw = obj["defaultRuntimeMode"] as? String, let v = ServerRuntimeMode(rawValue: raw) { out.defaultRuntimeMode = v }
        if let raw = obj["codexTurnsSurviveServerStop"] as? String, let v = ServerCodexTurnSurvival(rawValue: raw) { out.codexTurnsSurviveServerStop = v }
        if let raw = obj["codexAppServerIsolation"] as? String, let v = ServerCodexIsolation(rawValue: raw) { out.codexAppServerIsolation = v }
        if let raw = obj["branchNamingMode"] as? String, let v = ServerBranchNamingMode(rawValue: raw) { out.branchNamingMode = v }
        if let v = obj["branchNamePrefix"] as? String { out.branchNamePrefix = v }
        if let v = obj["branchNameInstructions"] as? String { out.branchNameInstructions = v }
        if let v = obj["removeAgentCreditsOnMerge"] as? Bool { out.removeAgentCreditsOnMerge = v }
        if let map = obj["offeredSourceControlProviders"] as? [String: Bool] { out.offeredSourceControlProviders = map }
        if let v = obj["defaultAutoPull"] as? Bool { out.defaultAutoPull = v }
        if let v = obj["ghqCloneLayout"] as? Bool { out.ghqCloneLayout = v }
        if let v = obj["newWorktreesStartFromOrigin"] as? Bool { out.newWorktreesStartFromOrigin = v }
        if let raw = obj["agentWorkspaceAccess"] as? String, let v = ServerWorkspaceAccess(rawValue: raw) { out.agentWorkspaceAccess = v }
        if let raw = obj["agentTerminalAccess"] as? String, let v = ServerTerminalAccess(rawValue: raw) { out.agentTerminalAccess = v }
        if let arr = obj["disabledBuiltInSkills"] as? [String] { out.disabledBuiltInSkills = arr }
        if let v = obj["finalConfirm"] as? Bool { out.finalConfirm = v }
        if let raw = obj["responseStreamingMode"] as? String, let v = ServerResponseStreamingMode(rawValue: raw) { out.responseStreamingMode = v }
        if let v = obj["enableAgentBrowserAccess"] as? Bool { out.enableAgentBrowserAccess = v }
        if let arr = obj["blockedBrowserHosts"] as? [String] { out.blockedBrowserHosts = arr }
        if let v = (obj["computerUseEnabled"] as? Bool) ?? (obj["enableCua"] as? Bool) { out.enableCua = v }
        if let v = obj["cuaStrictInputGuards"] as? Bool { out.cuaStrictInputGuards = v }
        if let v = obj["browserCaptureRedaction"] as? String { out.browserCaptureRedaction = v }
        if let arr = obj["cuaAllowedApps"] as? [String] { out.cuaAllowedApps = arr }
        if let raw = obj["agentToolListing"] as? String, let v = ServerAgentToolListing(rawValue: raw) { out.agentToolListing = v }
        if let v = obj["standingInstructions"] as? String { out.standingInstructions = v }
        if let v = obj["keepAwakeWhileAgentsWork"] as? Bool { out.keepAwakeWhileAgentsWork = v }
        if let v = obj["enableProviderUpdateChecks"] as? Bool { out.enableProviderUpdateChecks = v }
        if let v = obj["automaticServerUpdates"] as? Bool { out.automaticServerUpdates = v }
        if let v = obj["continueThreadsAfterServerUpdate"] as? Bool { out.continueThreadsAfterServerUpdate = v }
        if let raw = obj["telemetryConsent"] as? String, let v = ServerTelemetryConsent(rawValue: raw) { out.telemetryConsent = v }
        return out
    }
}

/// Service protocol driving all 4 Server Controls pages.
@MainActor
public protocol SettingsServerControlsServing: AnyObject {
    func loadEnvironments(environmentIDs: [String]) async throws -> [ServerControlsEnvironmentState]
    func updateSettings(environmentID: String, patch: ServerControlsPatch) async throws -> ServerControlsSettings
    func removeComputerUseAllowedApp(environmentID: String, app: String) async throws -> [String]
    func resumeComputerUse(environmentID: String) async throws -> ComputerUseControlSnapshot
    func checkFleetUpdates(environmentID: String) async throws -> FleetUpdateCheckSnapshot
}
