import Foundation
import Observation

public struct ServerControlsAllowedAppRow: Identifiable, Equatable, Sendable {
    public var id: String { "\(environmentID)::\(app)" }
    public let environmentID: String
    public let environmentLabel: String
    public let app: String
}

/// Observable state driving all 4 writable Server Controls pages (RN `SettingsServerControlsRouteScreen.tsx`).
/// Implements optimistic writes with automatic rollback on host error, queued patch coalescing,
/// capability gating, Computer Use controls, Built-in Skills toggles, and PR #6859 / #6753
/// strictly read-only Strict Input Guards.
@Observable
@MainActor
public final class SettingsServerControlsModel {
    public let page: ServerControlsPage
    public let environmentIDs: [String]
    private let service: any SettingsServerControlsServing

    public private(set) var targets: [ServerControlsEnvironmentState] = []
    public private(set) var isLoading = false
    public private(set) var isSaving = false
    public private(set) var errorMessage: String?
    public private(set) var blockedHostValidationError: String?
    public var allowedAppErrorAlert: SettingsNotice?
    public private(set) var fleetUpdateResult: FleetUpdateCheckSnapshot?
    public var computerUseAdvancedExpanded = false
    public var projectSelected = false
    public private(set) var expandedBuiltInSkills: Set<ServerBuiltInSkillName> = []

    private var writeInFlight = false
    private var queuedPatch: ServerControlsPatch?
    private var loadGeneration: UInt64 = 0
    private var mutationGeneration: UInt64 = 0

    public init(
        page: ServerControlsPage,
        environmentIDs: [String],
        service: any SettingsServerControlsServing
    ) {
        self.page = page
        self.environmentIDs = environmentIDs
        self.service = service
    }

    public var hasConnectedSelection: Bool { !targets.isEmpty }
    public var canWriteSettings: Bool { hasConnectedSelection && targets.allSatisfy(\.canWrite) }
    /// The computer refuses these fields from any phone, so they are shown but never offered as editable.
    public var isComputerOnly: Bool { targets.contains { !$0.capabilities.phoneMayWrite } }
    public var isWriteDisabled: Bool { !canWriteSettings || isSaving || !hasConnectedSelection || isComputerOnly }

    public func load() async {
        loadGeneration &+= 1
        let generation = loadGeneration
        let startMutationGen = mutationGeneration
        isLoading = true
        errorMessage = nil
        defer {
            if loadGeneration == generation {
                isLoading = false
            }
        }
        do {
            let loaded = try await service.loadEnvironments(environmentIDs: environmentIDs)
            guard loadGeneration == generation, !writeInFlight, mutationGeneration == startMutationGen else { return }
            targets = loaded
        } catch {
            guard loadGeneration == generation else { return }
            errorMessage = Self.readableError(error, fallback: GoatL10n.sourceText("Could not load server settings."))
        }
    }

    // MARK: - Capability Gates

    public var supportsProjectOverrides: Bool { hasConnectedSelection && targets.allSatisfy(\.capabilities.projectSettingsOverrides) }
    public var supportsContinuation: Bool { hasConnectedSelection && targets.allSatisfy(\.capabilities.threadRestartContinuation) }
    public var supportsOfferedHosts: Bool { hasConnectedSelection && targets.allSatisfy(\.capabilities.offeredSourceControlProviders) }
    public var supportsCodexSurvival: Bool { hasConnectedSelection && targets.allSatisfy(\.capabilities.codexTurnSurvival) }
    public var supportsCodexIsolation: Bool { hasConnectedSelection && targets.allSatisfy(\.capabilities.codexAppServerIsolation) }
    public var supportsKeepAwake: Bool { hasConnectedSelection && targets.allSatisfy(\.capabilities.keepAwakeWhileAgentsWork) }
    public var supportsAutomaticServerUpdates: Bool { hasConnectedSelection && targets.allSatisfy(\.capabilities.automaticServerUpdates) }
    public var supportsBlockedBrowserHosts: Bool { hasConnectedSelection && targets.allSatisfy(\.capabilities.blockedBrowserHosts) }
    public var supportsTelemetryConsent: Bool { hasConnectedSelection && targets.allSatisfy(\.capabilities.telemetryConsent) }

    public var supportedBuiltInSkills: [ServerBuiltInSkillName] {
        guard hasConnectedSelection else { return [] }
        return [.goatDiscipline, .goatDocs].filter { skill in
            targets.allSatisfy { $0.capabilities.builtInSkills.contains(skill) }
        }
    }

    // MARK: - Uniform / Mixed Projections

    private func uniform<T: Equatable>(_ keyPath: KeyPath<ServerControlsSettings, T>) -> T? {
        guard let first = targets.first?.settings[keyPath: keyPath] else { return nil }
        return targets.allSatisfy { $0.settings[keyPath: keyPath] == first } ? first : nil
    }

    public var uniformThreadEnvMode: ServerThreadEnvMode? {
        guard !isThreadEnvModeMixed else { return nil }
        return targets.first?.settings.defaultThreadEnvMode
    }

    public var isThreadEnvModeMixed: Bool {
        guard let firstTarget = targets.first else { return false }
        let firstValue = firstTarget.settings.defaultThreadEnvMode
        return targets.dropFirst().contains { $0.settings.defaultThreadEnvMode != firstValue }
    }

    public var uniformWorktreeSubmodules: ServerWorktreeSubmodules? {
        guard !isWorktreeSubmodulesMixed else { return nil }
        return targets.first?.settings.worktreeSubmodules
    }

    public var isWorktreeSubmodulesMixed: Bool {
        guard let firstTarget = targets.first else { return false }
        let firstValue = firstTarget.settings.worktreeSubmodules
        return targets.dropFirst().contains { $0.settings.worktreeSubmodules != firstValue }
    }

    public var uniformRuntimeMode: ServerRuntimeMode? { uniform(\.defaultRuntimeMode) }
    public var uniformCodexTurnSurvival: ServerCodexTurnSurvival? { uniform(\.codexTurnsSurviveServerStop) }
    public var uniformCodexIsolation: ServerCodexIsolation? { uniform(\.codexAppServerIsolation) }

    public var uniformBranchNamingMode: ServerBranchNamingMode? { uniform(\.branchNamingMode) }
    public var uniformBranchNamePrefix: String? { uniform(\.branchNamePrefix) }
    public var uniformBranchNameInstructions: String? { uniform(\.branchNameInstructions) }
    public var uniformRemoveAgentCreditsOnMerge: Bool? { uniform(\.removeAgentCreditsOnMerge) }
    public var uniformDefaultAutoPull: Bool? { uniform(\.defaultAutoPull) }
    public var uniformGhqCloneLayout: Bool? { uniform(\.ghqCloneLayout) }
    public var uniformNewWorktreesStartFromOrigin: Bool? { uniform(\.newWorktreesStartFromOrigin) }

    public func isSourceControlProviderOffered(_ kind: String) -> Bool? {
        guard let first = targets.first?.settings.offeredSourceControlProviders[kind] else { return nil }
        return targets.allSatisfy { $0.settings.offeredSourceControlProviders[kind] == first } ? first : nil
    }

    public var uniformAgentWorkspaceAccess: ServerWorkspaceAccess? { uniform(\.agentWorkspaceAccess) }
    public var uniformAgentTerminalAccess: ServerTerminalAccess? { uniform(\.agentTerminalAccess) }
    public var uniformFinalConfirm: Bool? { uniform(\.finalConfirm) }
    public var uniformResponseStreamingMode: ServerResponseStreamingMode? { uniform(\.responseStreamingMode) }
    public var uniformEnableAgentBrowserAccess: Bool? { uniform(\.enableAgentBrowserAccess) }
    public var blockedBrowserHosts: [String]? { targets.count == 1 ? targets[0].settings.blockedBrowserHosts : nil }
    public var uniformEnableCua: Bool? { uniform(\.enableCua) }
    public var uniformAgentToolListing: ServerAgentToolListing? { uniform(\.agentToolListing) }
    public var uniformStandingInstructions: String? { uniform(\.standingInstructions) }

    public var uniformKeepAwakeWhileAgentsWork: Bool? { uniform(\.keepAwakeWhileAgentsWork) }
    public var uniformEnableProviderUpdateChecks: Bool? { uniform(\.enableProviderUpdateChecks) }
    public var uniformAutomaticServerUpdates: Bool? { uniform(\.automaticServerUpdates) }
    public var uniformContinueThreadsAfterServerUpdate: Bool? { uniform(\.continueThreadsAfterServerUpdate) }
    public var uniformTelemetryConsent: ServerTelemetryConsent? { uniform(\.telemetryConsent) }

    // MARK: - Strict Input Guards (Strictly Read-Only, PR #6859 / #6753)

    public let strictInputGuardsIsReadOnly = true
    public var strictInputGuardsTitle: String { GoatL10n.sourceText("Strict input guards") }
    public var strictInputGuardsDescription: String { GoatL10n.sourceText("Off by default. Turn on to stop agents from pasting into apps and to check chat sends, clicks outside the window and table-cell edits first. Changed on the host desktop app.") }

    public var strictInputGuardsDisplay: ServerControlsStrictGuardsDisplay {
        let known = targets.compactMap(\.settings.cuaStrictInputGuards)
        guard !known.isEmpty else { return .unavailable }
        let hasUnknown = known.count < targets.count
        let hasOn = known.contains(true)
        let hasOff = known.contains(false)
        if hasUnknown || (hasOn && hasOff) { return .mixed }
        return hasOn ? .on : .off
    }

    public var strictInputGuardsValueLabel: String { strictInputGuardsDisplay.label }

    // MARK: - Browser capture redaction (read-only)

    public var captureRedactionValueLabel: String {
        let modes = Set(targets.map(\.settings.browserCaptureRedaction))
        guard modes.count == 1, let mode = modes.first else {
            return GoatL10n.sourceText(modes.isEmpty ? "Managed on host desktop" : "Mixed")
        }
        return switch mode {
        case "all": GoatL10n.sourceText("On every site")
        case "skip-localhost": GoatL10n.sourceText("On every site except localhost")
        case "off": GoatL10n.sourceText("Off")
        default: GoatL10n.sourceText("Managed on host desktop")
        }
    }

    // MARK: - Computer Use Projections

    public var allowedAppsEntries: [ServerControlsAllowedAppRow] {
        targets.flatMap { target in
            target.settings.cuaAllowedApps.map { app in
                ServerControlsAllowedAppRow(environmentID: target.environmentID, environmentLabel: target.label, app: app)
            }
        }
    }

    public var anyComputerUseEmergencyStopped: Bool {
        targets.contains(where: \.computerUseEmergencyStopped)
    }

    public var computerUseSkillEnabled: Bool? { builtInSkillEnabled(.computerUse) }
    public var screenCodeSkillEnabled: Bool? { builtInSkillEnabled(.screenCode) }

    public func builtInSkillEnabled(_ skill: ServerBuiltInSkillName) -> Bool? {
        guard let first = targets.first else { return nil }
        let firstOn = !first.settings.disabledBuiltInSkills.contains(skill.rawValue)
        return targets.allSatisfy { (!$0.settings.disabledBuiltInSkills.contains(skill.rawValue)) == firstOn } ? firstOn : nil
    }

    public func toggleBuiltInSkillDisclosure(_ skill: ServerBuiltInSkillName) {
        if expandedBuiltInSkills.contains(skill) {
            expandedBuiltInSkills.remove(skill)
        } else {
            expandedBuiltInSkills.insert(skill)
        }
    }

    // MARK: - Mutations (Optimistic + Rollback + Queued Coalescing)

    public func setDefaultThreadEnvMode(_ mode: ServerThreadEnvMode?) async {
        var patch = ServerControlsPatch()
        patch.defaultThreadEnvMode = .some(mode)
        await applyPatch(patch)
    }

    public func setWorktreeSubmodules(_ mode: ServerWorktreeSubmodules?) async {
        var patch = ServerControlsPatch()
        patch.worktreeSubmodules = .some(mode)
        await applyPatch(patch)
    }

    public func setDefaultRuntimeMode(_ mode: ServerRuntimeMode) async {
        var patch = ServerControlsPatch()
        patch.defaultRuntimeMode = mode
        await applyPatch(patch)
    }

    public func setCodexTurnSurvival(_ mode: ServerCodexTurnSurvival) async {
        guard supportsCodexSurvival else { return }
        var patch = ServerControlsPatch()
        patch.codexTurnsSurviveServerStop = mode
        await applyPatch(patch)
    }

    public func setCodexIsolation(_ mode: ServerCodexIsolation) async {
        guard supportsCodexIsolation else { return }
        var patch = ServerControlsPatch()
        patch.codexAppServerIsolation = mode
        await applyPatch(patch)
    }

    public func setBranchNamingMode(_ mode: ServerBranchNamingMode) async {
        var patch = ServerControlsPatch()
        patch.branchNamingMode = mode
        await applyPatch(patch)
    }

    public func setBranchNamePrefix(_ prefix: String) async {
        var patch = ServerControlsPatch()
        patch.branchNamePrefix = prefix.trimmingCharacters(in: .whitespacesAndNewlines)
        await applyPatch(patch)
    }

    public func setBranchNameInstructions(_ instructions: String) async {
        var patch = ServerControlsPatch()
        patch.branchNameInstructions = instructions.trimmingCharacters(in: .whitespacesAndNewlines)
        await applyPatch(patch)
    }

    public func setRemoveAgentCreditsOnMerge(_ value: Bool) async {
        var patch = ServerControlsPatch()
        patch.removeAgentCreditsOnMerge = value
        await applyPatch(patch)
    }

    public func setOfferedSourceControlProvider(_ kind: String, offered: Bool) async {
        guard supportsOfferedHosts else { return }
        var patch = ServerControlsPatch()
        patch.offeredSourceControlProviders = [kind: offered]
        await applyPatch(patch)
    }

    public func setDefaultAutoPull(_ value: Bool) async {
        var patch = ServerControlsPatch()
        patch.defaultAutoPull = value
        await applyPatch(patch)
    }

    public func setGhqCloneLayout(_ value: Bool) async {
        var patch = ServerControlsPatch()
        patch.ghqCloneLayout = value
        await applyPatch(patch)
    }

    public func setNewWorktreesStartFromOrigin(_ value: Bool) async {
        var patch = ServerControlsPatch()
        patch.newWorktreesStartFromOrigin = value
        await applyPatch(patch)
    }

    public func setAgentWorkspaceAccess(_ access: ServerWorkspaceAccess) async {
        var patch = ServerControlsPatch()
        patch.agentWorkspaceAccess = access
        await applyPatch(patch)
    }

    public func setAgentTerminalAccess(_ access: ServerTerminalAccess) async {
        var patch = ServerControlsPatch()
        patch.agentTerminalAccess = access
        await applyPatch(patch)
    }

    public func setBuiltInSkill(_ skill: ServerBuiltInSkillName, enabled: Bool) async {
        guard canWriteSettings, !writeInFlight else { return }
        mutationGeneration &+= 1
        writeInFlight = true
        isSaving = true
        errorMessage = nil
        let previous = targets
        var failures: [String] = []

        for idx in targets.indices {
            var nextDisabled = targets[idx].settings.disabledBuiltInSkills.filter { $0 != skill.rawValue }
            if !enabled { nextDisabled.append(skill.rawValue) }
            targets[idx].settings.disabledBuiltInSkills = nextDisabled
            var patch = ServerControlsPatch()
            patch.disabledBuiltInSkills = nextDisabled
            do {
                let confirmed = try await service.updateSettings(environmentID: targets[idx].environmentID, patch: patch)
                targets[idx].settings = confirmed
            } catch {
                targets[idx] = previous[idx]
                failures.append("\(targets[idx].label): \(Self.readableError(error, fallback: GoatL10n.sourceText("The change was not saved.")))")
            }
        }
        writeInFlight = false
        isSaving = false
        if !failures.isEmpty { errorMessage = failures.joined(separator: "\n") }
        if let nextQueued = queuedPatch {
            queuedPatch = nil
            await applyPatch(nextQueued)
        }
    }

    public func setFinalConfirm(_ value: Bool) async {
        var patch = ServerControlsPatch()
        patch.finalConfirm = value
        await applyPatch(patch)
    }

    public func setResponseStreamingMode(_ mode: ServerResponseStreamingMode) async {
        var patch = ServerControlsPatch()
        patch.responseStreamingMode = mode
        await applyPatch(patch)
    }

    public func setEnableAgentBrowserAccess(_ value: Bool) async {
        var patch = ServerControlsPatch()
        patch.enableAgentBrowserAccess = value
        await applyPatch(patch)
    }

    @discardableResult
    public func addBlockedBrowserHost(_ rawInput: String) async -> Bool {
        guard let existing = blockedBrowserHosts, supportsBlockedBrowserHosts else { return false }
        switch ServerControlsBlockedHostValidator.add(existing: existing, rawInput: rawInput) {
        case .failure(let message):
            blockedHostValidationError = message
            return false
        case .ok(let updated):
            blockedHostValidationError = nil
            var patch = ServerControlsPatch()
            patch.blockedBrowserHosts = updated
            await applyPatch(patch)
            return errorMessage == nil
        }
    }

    public func removeBlockedBrowserHost(_ host: String) async {
        guard let existing = blockedBrowserHosts else { return }
        blockedHostValidationError = nil
        var patch = ServerControlsPatch()
        patch.blockedBrowserHosts = existing.filter { $0 != host }
        await applyPatch(patch)
    }

    public func setEnableCua(_ value: Bool) async {
        var patch = ServerControlsPatch()
        patch.enableCua = value
        await applyPatch(patch)
    }

    public func removeAllowedApp(environmentID: String, app: String) async {
        guard canWriteSettings, !writeInFlight else { return }
        mutationGeneration &+= 1
        writeInFlight = true
        isSaving = true
        defer {
            writeInFlight = false
            isSaving = false
        }
        do {
            let remaining = try await service.removeComputerUseAllowedApp(environmentID: environmentID, app: app)
            if let idx = targets.firstIndex(where: { $0.environmentID == environmentID }) {
                targets[idx].settings.cuaAllowedApps = remaining
            }
            allowedAppErrorAlert = nil
        } catch {
            let label = targets.first(where: { $0.environmentID == environmentID })?.label ?? environmentID
            let reason = Self.readableError(error, fallback: GoatL10n.sourceText("The change was not saved. Try again."))
            allowedAppErrorAlert = SettingsNotice(
                title: GoatL10n.sourceText("Could not remove the app"),
                message: "\(label): \(reason)"
            )
        }
    }

    public func resumeComputerUse(environmentID: String) async {
        mutationGeneration &+= 1
        isSaving = true
        errorMessage = nil
        defer { isSaving = false }
        do {
            let snap = try await service.resumeComputerUse(environmentID: environmentID)
            if let idx = targets.firstIndex(where: { $0.environmentID == environmentID }) {
                targets[idx].computerUseEmergencyStopped = snap.stopped
            }
        } catch {
            errorMessage = Self.readableError(error, fallback: GoatL10n.sourceText("Could not resume Computer Use."))
        }
    }

    public func setAgentToolListing(_ listing: ServerAgentToolListing) async {
        var patch = ServerControlsPatch()
        patch.agentToolListing = listing
        await applyPatch(patch)
    }

    public func setStandingInstructions(_ instructions: String) async {
        var patch = ServerControlsPatch()
        patch.standingInstructions = instructions.trimmingCharacters(in: .whitespacesAndNewlines)
        await applyPatch(patch)
    }

    public func setKeepAwakeWhileAgentsWork(_ value: Bool) async {
        guard supportsKeepAwake else { return }
        var patch = ServerControlsPatch()
        patch.keepAwakeWhileAgentsWork = value
        await applyPatch(patch)
    }

    public func setEnableProviderUpdateChecks(_ value: Bool) async {
        var patch = ServerControlsPatch()
        patch.enableProviderUpdateChecks = value
        await applyPatch(patch)
    }

    public func setAutomaticServerUpdates(_ value: Bool) async {
        guard supportsAutomaticServerUpdates else { return }
        var patch = ServerControlsPatch()
        patch.automaticServerUpdates = value
        await applyPatch(patch)
    }

    public func setContinueThreadsAfterServerUpdate(_ value: Bool) async {
        guard supportsContinuation else { return }
        var patch = ServerControlsPatch()
        patch.continueThreadsAfterServerUpdate = value
        await applyPatch(patch)
    }

    public func setTelemetryConsent(_ consent: ServerTelemetryConsent) async {
        guard supportsTelemetryConsent else { return }
        var patch = ServerControlsPatch()
        patch.telemetryConsent = consent
        await applyPatch(patch)
    }

    public func checkFleetUpdates() async {
        guard let envID = targets.first?.environmentID else { return }
        isSaving = true
        errorMessage = nil
        defer { isSaving = false }
        do {
            fleetUpdateResult = try await service.checkFleetUpdates(environmentID: envID)
        } catch {
            errorMessage = Self.readableError(error, fallback: GoatL10n.sourceText("Could not check for fleet updates."))
        }
    }

    public func applyPatch(_ patch: ServerControlsPatch) async {
        guard !patch.isEmpty, canWriteSettings else { return }
        if writeInFlight {
            var nextQueued = queuedPatch ?? ServerControlsPatch()
            nextQueued.merge(patch)
            queuedPatch = nextQueued
            return
        }
        mutationGeneration &+= 1
        writeInFlight = true
        isSaving = true
        errorMessage = nil

        let previous = targets
        for idx in targets.indices {
            targets[idx].settings.apply(patch)
        }

        var failures: [String] = []
        for idx in targets.indices {
            do {
                let confirmed = try await service.updateSettings(environmentID: targets[idx].environmentID, patch: patch)
                targets[idx].settings = confirmed
            } catch {
                targets[idx] = previous[idx]
                failures.append("\(targets[idx].label): \(Self.readableError(error, fallback: GoatL10n.sourceText("The change was not saved.")))")
            }
        }

        writeInFlight = false
        isSaving = false
        if !failures.isEmpty {
            errorMessage = failures.joined(separator: "\n")
        }

        if let nextQueued = queuedPatch {
            queuedPatch = nil
            await applyPatch(nextQueued)
        }
    }

    private static func readableError(_ error: any Error, fallback: String) -> String {
        if case let .rpcFailure(message) = error as? GoatCoreError {
            let trimmed = message.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty { return trimmed }
        }
        let desc = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
        return desc.isEmpty ? fallback : desc
    }
}
