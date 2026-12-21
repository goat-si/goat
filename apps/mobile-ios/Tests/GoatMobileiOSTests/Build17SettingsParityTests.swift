import Foundation
import Testing
@testable import GoatMobileiOSCore

// MARK: - Build 17 Wave-1 Lane F Parity Tests
// Covers:
// 1. P0 S5-01 Live Voice BYOK in Settings > Microphone (PR #6862 parity)
// 2. P0 S5-04 Writable Server Controls + Computer Use + PR #6859 #6753 read-only Strict Input Guards
// 3. P1 Built-in & Global Skills listing, inspection, rescan, and toggles

@MainActor
private final class FakeLiveVoiceByokService: SettingsLiveVoiceByokServing {
    var snapshotByEnv: [String: LiveVoiceByokConfigSnapshot]
    var voicesByProvider: [LiveVoiceByokProvider: [LiveVoiceVoiceOption]] = [:]
    var failFetch = false
    var failUpdateError: String?
    var failSaveKeyError: String?
    var failRemoveKeyError: String?
    var savedKeys: [(envID: String, provider: LiveVoiceByokProvider, apiKey: String)] = []
    var removedKeys: [(envID: String, provider: LiveVoiceByokProvider)] = []
    var updatedSettings: [(envID: String, settings: LiveVoiceSettings)] = []
    var voiceFetches: [(envID: String, provider: LiveVoiceByokProvider)] = []
    var onFetchEnv: (@MainActor (String) async -> Void)?

    init(snapshotByEnv: [String: LiveVoiceByokConfigSnapshot]) {
        self.snapshotByEnv = snapshotByEnv
    }

    func fetchProviders(environmentID: String) async throws -> LiveVoiceByokConfigSnapshot {
        if let onFetchEnv { await onFetchEnv(environmentID) }
        if failFetch { throw GoatCoreError.rpcFailure(message: "Could not reach host speech API.") }
        guard let snap = snapshotByEnv[environmentID] else {
            throw GoatCoreError.rpcFailure(message: "Unknown environment \(environmentID)")
        }
        return snap
    }

    func saveProviderKey(
        environmentID: String,
        provider: LiveVoiceByokProvider,
        apiKey: String
    ) async throws -> LiveVoiceByokConfigSnapshot {
        if let failSaveKeyError { throw GoatCoreError.rpcFailure(message: failSaveKeyError) }
        savedKeys.append((environmentID, provider, apiKey))
        let existing = snapshotByEnv[environmentID] ?? LiveVoiceByokConfigSnapshot(providers: [], settings: LiveVoiceSettings())
        let updatedProviders = existing.providers.map { entry in
            guard entry.provider == provider else { return entry }
            return LiveVoiceProviderStatus(
                provider: entry.provider,
                label: entry.label,
                hasStoredKey: true,
                keySource: .vault,
                ready: true,
                supportsRealtime: entry.supportsRealtime,
                supportsStt: entry.supportsStt,
                supportsTts: entry.supportsTts,
                defaultVoice: entry.defaultVoice,
                voices: entry.voices,
                reason: nil
            )
        }
        let snap = LiveVoiceByokConfigSnapshot(
            consumerOauthProxyingAllowed: existing.consumerOauthProxyingAllowed,
            providers: updatedProviders,
            settings: existing.settings
        )
        snapshotByEnv[environmentID] = snap
        return snap
    }

    func removeProviderKey(
        environmentID: String,
        provider: LiveVoiceByokProvider
    ) async throws -> LiveVoiceByokConfigSnapshot {
        if let failRemoveKeyError { throw GoatCoreError.rpcFailure(message: failRemoveKeyError) }
        removedKeys.append((environmentID, provider))
        let existing = snapshotByEnv[environmentID] ?? LiveVoiceByokConfigSnapshot(providers: [], settings: LiveVoiceSettings())
        let updatedProviders = existing.providers.map { entry in
            guard entry.provider == provider else { return entry }
            return LiveVoiceProviderStatus(
                provider: entry.provider,
                label: entry.label,
                hasStoredKey: false,
                keySource: .none,
                ready: false,
                supportsRealtime: entry.supportsRealtime,
                supportsStt: entry.supportsStt,
                supportsTts: entry.supportsTts,
                defaultVoice: entry.defaultVoice,
                voices: entry.voices,
                reason: nil
            )
        }
        var nextSettings = existing.settings
        if nextSettings.hearingProvider.byokProvider == provider {
            nextSettings.hearingProvider = .local
        }
        if nextSettings.speakingProvider.byokProvider == provider {
            nextSettings.speakingProvider = .auto
        }
        let snap = LiveVoiceByokConfigSnapshot(
            consumerOauthProxyingAllowed: existing.consumerOauthProxyingAllowed,
            providers: updatedProviders,
            settings: nextSettings
        )
        snapshotByEnv[environmentID] = snap
        return snap
    }

    func updateSettings(
        environmentID: String,
        settings: LiveVoiceSettings
    ) async throws -> LiveVoiceByokConfigSnapshot {
        if let failUpdateError { throw GoatCoreError.rpcFailure(message: failUpdateError) }
        updatedSettings.append((environmentID, settings))
        let existing = snapshotByEnv[environmentID] ?? LiveVoiceByokConfigSnapshot(providers: [], settings: LiveVoiceSettings())
        let snap = LiveVoiceByokConfigSnapshot(
            consumerOauthProxyingAllowed: existing.consumerOauthProxyingAllowed,
            providers: existing.providers,
            settings: settings
        )
        snapshotByEnv[environmentID] = snap
        return snap
    }

    func fetchProviderVoices(
        environmentID: String,
        provider: LiveVoiceByokProvider
    ) async throws -> [LiveVoiceVoiceOption] {
        voiceFetches.append((environmentID, provider))
        return voicesByProvider[provider] ?? []
    }
}

@MainActor
private final class FakeServerControlsService: SettingsServerControlsServing {
    var states: [ServerControlsEnvironmentState]
    var failUpdateError: String?
    var failRemoveAppError: String?
    var failResumeError: String?
    var updateCalls: [(environmentID: String, patch: ServerControlsPatch)] = []
    var removedApps: [(environmentID: String, app: String)] = []
    var resumedEnvs: [String] = []
    var fleetCheckEnvs: [String] = []
    var onBeforeUpdate: (@MainActor () async -> Void)?

    init(states: [ServerControlsEnvironmentState]) {
        self.states = states
    }

    func loadEnvironments(environmentIDs: [String]) async throws -> [ServerControlsEnvironmentState] {
        if environmentIDs.isEmpty { return states }
        return states.filter { environmentIDs.contains($0.environmentID) }
    }

    func updateSettings(environmentID: String, patch: ServerControlsPatch) async throws -> ServerControlsSettings {
        if let onBeforeUpdate { await onBeforeUpdate() }
        if let failUpdateError { throw GoatCoreError.rpcFailure(message: failUpdateError) }
        updateCalls.append((environmentID, patch))
        guard let idx = states.firstIndex(where: { $0.environmentID == environmentID }) else {
            throw GoatCoreError.rpcFailure(message: "Environment not found")
        }
        states[idx].settings.apply(patch)
        return states[idx].settings
    }

    func removeComputerUseAllowedApp(environmentID: String, app: String) async throws -> [String] {
        if let failRemoveAppError { throw GoatCoreError.rpcFailure(message: failRemoveAppError) }
        removedApps.append((environmentID, app))
        guard let idx = states.firstIndex(where: { $0.environmentID == environmentID }) else { return [] }
        states[idx].settings.cuaAllowedApps.removeAll { $0 == app }
        return states[idx].settings.cuaAllowedApps
    }

    func resumeComputerUse(environmentID: String) async throws -> ComputerUseControlSnapshot {
        if let failResumeError { throw GoatCoreError.rpcFailure(message: failResumeError) }
        resumedEnvs.append(environmentID)
        if let idx = states.firstIndex(where: { $0.environmentID == environmentID }) {
            states[idx].computerUseEmergencyStopped = false
        }
        return ComputerUseControlSnapshot(emergencyStopped: false)
    }

    func checkFleetUpdates(environmentID: String) async throws -> FleetUpdateCheckSnapshot {
        fleetCheckEnvs.append(environmentID)
        return FleetUpdateCheckSnapshot(
            checkedAt: "2026-12-21T12:00:00Z",
            checkingMore: false,
            timedOutHosts: [],
            hostErrorCount: 0,
            serverUpdateCount: 1,
            runtimeUpdateCount: 2
        )
    }
}

@MainActor
private final class FakeSkillsService: SettingsSkillsServing {
    var snapshotByEnv: [String: GlobalSkillsInventorySnapshot]
    var failError: String?
    var rescanCalls: [(envID: String, includeBuiltIn: Bool)] = []

    init(snapshotByEnv: [String: GlobalSkillsInventorySnapshot]) {
        self.snapshotByEnv = snapshotByEnv
    }

    func rescanSkills(environmentID: String, includeBuiltIn: Bool) async throws -> GlobalSkillsInventorySnapshot {
        rescanCalls.append((environmentID, includeBuiltIn))
        if let failError { throw GoatCoreError.rpcFailure(message: failError) }
        return snapshotByEnv[environmentID] ?? GlobalSkillsInventorySnapshot(globalSkillsDir: "", skills: [])
    }
}

private func makeByokSnapshot(
    elevenLabsReady: Bool = false,
    openAIReady: Bool = true,
    hearing: LiveVoiceHearingProvider = .local,
    speaking: LiveVoiceSpeakingProvider = .auto
) -> LiveVoiceByokConfigSnapshot {
    LiveVoiceByokConfigSnapshot(
        consumerOauthProxyingAllowed: false,
        providers: [
            LiveVoiceProviderStatus(
                provider: .elevenlabs,
                label: "ElevenLabs",
                hasStoredKey: elevenLabsReady,
                keySource: elevenLabsReady ? .vault : .none,
                ready: elevenLabsReady,
                supportsRealtime: false,
                supportsStt: true,
                supportsTts: true,
                defaultVoice: "rachel",
                voices: [LiveVoiceVoiceOption(id: "rachel", name: "Rachel")],
                reason: nil
            ),
            LiveVoiceProviderStatus(
                provider: .openai,
                label: "OpenAI",
                hasStoredKey: openAIReady,
                keySource: openAIReady ? .env : .none,
                ready: openAIReady,
                supportsRealtime: true,
                supportsStt: true,
                supportsTts: true,
                defaultVoice: "marin",
                voices: [
                    LiveVoiceVoiceOption(id: "marin", name: "Marin"),
                    LiveVoiceVoiceOption(id: "alloy", name: "Alloy"),
                ],
                reason: nil
            ),
            LiveVoiceProviderStatus(
                provider: .gemini,
                label: "Gemini",
                hasStoredKey: false,
                keySource: .none,
                ready: false,
                supportsRealtime: true,
                supportsStt: true,
                supportsTts: true,
                defaultVoice: "Aoede",
                voices: [LiveVoiceVoiceOption(id: "Aoede", name: "Aoede")],
                reason: nil
            ),
            LiveVoiceProviderStatus(
                provider: .xai,
                label: "Grok",
                hasStoredKey: false,
                keySource: .none,
                ready: false,
                supportsRealtime: true,
                supportsStt: true,
                supportsTts: true,
                defaultVoice: "ara",
                voices: [LiveVoiceVoiceOption(id: "ara", name: "Ara")],
                reason: nil
            ),
        ],
        settings: LiveVoiceSettings(
            hearingProvider: hearing,
            speakingProvider: speaking,
            voices: ["openai": "marin"],
            models: [:]
        )
    )
}

private func makeServerEnv(
    id: String = "studio",
    label: String = "Mac Studio",
    canWrite: Bool = true,
    cuaStrictInputGuards: Bool? = false,
    enableCua: Bool = true,
    cuaAllowedApps: [String] = [],
    disabledBuiltInSkills: [String] = [],
    capabilities: ServerControlsCapabilities = .allEnabled
) -> ServerControlsEnvironmentState {
    var settings = ServerControlsSettings()
    settings.enableCua = enableCua
    settings.cuaStrictInputGuards = cuaStrictInputGuards
    settings.cuaAllowedApps = cuaAllowedApps
    settings.disabledBuiltInSkills = disabledBuiltInSkills
    return ServerControlsEnvironmentState(
        environmentID: id,
        label: label,
        canWrite: canWrite,
        settings: settings,
        capabilities: capabilities,
        computerUseReadiness: SettingsComputerUseReadinessInfo(summary: "Computer Use is ready on this computer.", steps: []),
        computerUseEmergencyStopped: false
    )
}

// MARK: - 1. Live Voice BYOK Tests (P0 S5-01 / PR #6862)

@MainActor
@Suite("Build 17 Settings Parity: Live Voice BYOK")
struct Build17LiveVoiceByokTests {
    @Test func wireCodecFailsClosedIfConsumerOauthProxyingAllowedIsNotFalse() {
        let unsafeJSON = """
        {
          "consumerOauthProxyingAllowed": true,
          "providers": [],
          "settings": { "hearingProvider": "local", "speakingProvider": "auto", "voices": {}, "models": {} }
        }
        """
        #expect(throws: (any Error).self) {
            _ = try LiveVoiceByokWireCodec.decodeConfigSnapshot(from: unsafeJSON)
        }

        let validJSON = """
        {
          "consumerOauthProxyingAllowed": false,
          "providers": [
            {
              "provider": "openai",
              "label": "OpenAI",
              "hasStoredKey": true,
              "keySource": "vault",
              "ready": true,
              "supportsRealtime": true,
              "supportsStt": true,
              "supportsTts": true,
              "defaultVoice": "marin",
              "voices": [{ "id": "marin", "name": "Marin" }]
            }
          ],
          "settings": {
            "hearingProvider": "openai",
            "speakingProvider": "openai",
            "voices": { "openai": "marin" },
            "models": { "openai": "gpt-realtime" }
          }
        }
        """
        let decoded = try? LiveVoiceByokWireCodec.decodeConfigSnapshot(from: validJSON)
        #expect(decoded?.consumerOauthProxyingAllowed == false)
        #expect(decoded?.providers.first?.provider == .openai)
        #expect(decoded?.settings.hearingProvider == .openai)
        #expect(decoded?.settings.models["openai"] == "gpt-realtime")
    }

    @Test func hearingSpeakingGatingKeyWriteWipeAndVoiceRefreshMatchRN() async {
        let storage = MemoryPreferenceStorage()
        let prefs = SettingsPreferences(storage: storage)
        let service = FakeLiveVoiceByokService(snapshotByEnv: ["studio": makeByokSnapshot()])
        service.voicesByProvider[.elevenlabs] = [
            LiveVoiceVoiceOption(id: "rachel", name: "Rachel"),
            LiveVoiceVoiceOption(id: "adam", name: "Adam"),
        ]
        let byok = SettingsLiveVoiceByokModel(
            environments: [SettingsVoiceEnvironmentOption(id: "studio", label: "Mac Studio")],
            service: service
        )
        let micModel = SettingsMicrophonePageModel(
            preferences: prefs,
            permission: .granted,
            voiceEnvironments: [SettingsVoiceEnvironmentOption(id: "studio", label: "Mac Studio")],
            liveVoiceByok: byok
        )
        #expect(micModel.liveVoiceByok != nil)

        await byok.refresh()
        #expect(byok.providers.count == 4)
        #expect(byok.isHearingOptionDisabled(.local) == false)
        #expect(byok.isHearingOptionDisabled(.openai) == false)
        #expect(byok.isHearingOptionDisabled(.elevenlabs) == true)
        #expect(byok.isSpeakingOptionDisabled(.auto) == false)
        #expect(byok.isSpeakingOptionDisabled(.device) == false)
        #expect(byok.isSpeakingOptionDisabled(.gemini) == true)

        // Blank API key validation fails locally without calling host.
        byok.beginEditingKey(for: .elevenlabs)
        byok.draftKey = "   "
        await byok.saveEditingKey()
        #expect(service.savedKeys.isEmpty)
        #expect(byok.providerError(for: .elevenlabs) == "Enter an API key before saving.")

        // Saving a real key sends write-only PUT, wipes draftKey, closes editor, unlocks ElevenLabs,
        // and never writes any secret into local SettingsPreferences.
        byok.draftKey = "xi_secret_key_12345"
        await byok.saveEditingKey()
        #expect(service.savedKeys.count == 1)
        #expect(service.savedKeys[0].provider == .elevenlabs)
        #expect(service.savedKeys[0].apiKey == "xi_secret_key_12345")
        #expect(byok.draftKey.isEmpty)
        #expect(byok.editingProvider == nil)
        #expect(byok.isHearingOptionDisabled(.elevenlabs) == false)
        if let rawData = storage.data, let text = String(data: rawData, encoding: .utf8) {
            #expect(!text.contains("xi_secret_key_12345"))
        }

        // Refreshing ElevenLabs voices populates live catalog.
        await byok.refreshVoices(for: .elevenlabs)
        #expect(byok.voices(for: .elevenlabs).map(\.id) == ["rachel", "adam"])

        // Selecting hearing/speaking/voice/model persists via PUT /api/speech/live/settings.
        await byok.selectHearing(.elevenlabs)
        await byok.selectSpeaking(.elevenlabs)
        await byok.selectVoice(provider: .elevenlabs, voiceID: "adam")
        await byok.updateModel(provider: .openai, modelID: "gpt-realtime-mini")
        #expect(byok.settings.hearingProvider == .elevenlabs)
        #expect(byok.settings.speakingProvider == .elevenlabs)
        #expect(byok.settings.voices["elevenlabs"] == "adam")
        #expect(byok.settings.models["openai"] == "gpt-realtime-mini")

        // Removing the key resets host-selected ElevenLabs back to local/auto.
        await byok.removeKey(for: .elevenlabs)
        #expect(service.removedKeys.count == 1)
        #expect(byok.settings.hearingProvider == .local)
        #expect(byok.settings.speakingProvider == .auto)
    }

    @Test func optimisticSettingsMutationRollsBackAndSurfacesErrorOnFailure() async {
        let service = FakeLiveVoiceByokService(snapshotByEnv: ["studio": makeByokSnapshot()])
        let byok = SettingsLiveVoiceByokModel(
            environments: [SettingsVoiceEnvironmentOption(id: "studio", label: "Mac Studio")],
            service: service
        )
        await byok.refresh()
        #expect(byok.settings.hearingProvider == .local)

        service.failUpdateError = "Host rejected settings write."
        await byok.selectHearing(.openai)

        // Must roll back to .local and surface the error message.
        #expect(byok.settings.hearingProvider == .local)
        #expect(byok.errorMessage == "Host rejected settings write.")
    }

    @Test func environmentSwitchClearsSensitiveDraftsAndRefreshesTarget() async {
        let service = FakeLiveVoiceByokService(snapshotByEnv: [
            "studio": makeByokSnapshot(elevenLabsReady: false, openAIReady: true, hearing: .openai),
            "mini": makeByokSnapshot(elevenLabsReady: true, openAIReady: false, hearing: .elevenlabs),
        ])
        let byok = SettingsLiveVoiceByokModel(
            environments: [
                SettingsVoiceEnvironmentOption(id: "studio", label: "Mac Studio"),
                SettingsVoiceEnvironmentOption(id: "mini", label: "Mac mini"),
            ],
            service: service
        )
        await byok.refresh()
        #expect(byok.selectedEnvironmentID == "studio")
        #expect(byok.settings.hearingProvider == .openai)

        byok.beginEditingKey(for: .gemini)
        byok.draftKey = "sensitive-draft-key"
        await byok.selectEnvironment("mini")
        #expect(byok.selectedEnvironmentID == "mini")
        #expect(byok.draftKey.isEmpty)
        #expect(byok.editingProvider == nil)
        #expect(byok.settings.hearingProvider == .elevenlabs)
    }
}

// MARK: - 2. Writable Server Controls + Computer Use + Strict Input Guards (P0 S5-04 / PR #6859 #6753)

@MainActor
@Suite("Build 17 Settings Parity: Server Controls, Computer Use & Strict Guards")
struct Build17ServerControlsTests {
    @Test func allFourPagesMutateRealHostSettingsAndRollBackOnError() async {
        let env = makeServerEnv()
        let service = FakeServerControlsService(states: [env])
        let model = SettingsServerControlsModel(
            page: .newThreads,
            environmentIDs: ["studio"],
            service: service
        )
        await model.load()
        #expect(model.hasConnectedSelection)
        #expect(model.canWriteSettings)

        // New threads mutations
        await model.setDefaultThreadEnvMode(.worktree)
        await model.setWorktreeSubmodules(.topLevel)
        await model.setDefaultRuntimeMode(.approvalRequired)
        await model.setCodexTurnSurvival(.always)
        await model.setCodexIsolation(.shared)
        #expect(service.updateCalls.count == 5)
        #expect(model.uniformThreadEnvMode == .worktree)
        #expect(model.uniformWorktreeSubmodules == .topLevel)
        #expect(model.uniformRuntimeMode == .approvalRequired)
        #expect(model.uniformCodexTurnSurvival == .always)
        #expect(model.uniformCodexIsolation == .shared)

        // Source control mutations
        await model.setBranchNamingMode(.staticPrefix)
        await model.setBranchNamePrefix("goat/")
        await model.setRemoveAgentCreditsOnMerge(true)
        await model.setDefaultAutoPull(true)
        await model.setGhqCloneLayout(true)
        await model.setNewWorktreesStartFromOrigin(false)
        #expect(model.uniformBranchNamingMode == .staticPrefix)
        #expect(model.uniformBranchNamePrefix == "goat/")
        #expect(model.uniformRemoveAgentCreditsOnMerge == true)
        #expect(model.uniformDefaultAutoPull == true)
        #expect(model.uniformGhqCloneLayout == true)
        #expect(model.uniformNewWorktreesStartFromOrigin == false)

        // Agent behavior + Maintenance mutations
        await model.setAgentWorkspaceAccess(.readWrite)
        await model.setAgentTerminalAccess(.operate)
        await model.setFinalConfirm(true)
        await model.setResponseStreamingMode(.paragraph)
        await model.setEnableAgentBrowserAccess(false)
        await model.setAgentToolListing(.full)
        await model.setStandingInstructions("Run tests before finishing.")
        await model.setKeepAwakeWhileAgentsWork(false)
        await model.setEnableProviderUpdateChecks(false)
        await model.setAutomaticServerUpdates(false)
        await model.setContinueThreadsAfterServerUpdate(false)
        await model.setTelemetryConsent(.declined)
        #expect(model.uniformAgentWorkspaceAccess == .readWrite)
        #expect(model.uniformAgentTerminalAccess == .operate)
        #expect(model.uniformFinalConfirm == true)
        #expect(model.uniformResponseStreamingMode == .paragraph)
        #expect(model.uniformEnableAgentBrowserAccess == false)
        #expect(model.uniformAgentToolListing == .full)
        #expect(model.uniformStandingInstructions == "Run tests before finishing.")
        #expect(model.uniformKeepAwakeWhileAgentsWork == false)
        #expect(model.uniformAutomaticServerUpdates == false)
        #expect(model.uniformTelemetryConsent == .declined)

        // Optimistic write failure rolls back to prior confirmed state and surfaces error.
        service.failUpdateError = "Permission denied on Mac Studio."
        await model.setFinalConfirm(false)
        #expect(model.uniformFinalConfirm == true)
        #expect(model.errorMessage?.contains("Permission denied on Mac Studio.") == true)
    }

    @Test func strictInputGuardsAreReadOnlyReflectOnOffMixedAndNeverWriteToHost() async {
        // Single environment Off -> On without any write
        let offEnv = makeServerEnv(id: "local", label: "Local", cuaStrictInputGuards: false)
        let service = FakeServerControlsService(states: [offEnv])
        let model = SettingsServerControlsModel(
            page: .agentBehavior,
            environmentIDs: ["local"],
            service: service
        )
        await model.load()
        #expect(model.strictInputGuardsDisplay == .off)
        #expect(model.strictInputGuardsValueLabel == "Off")
        #expect(model.strictInputGuardsDescription.contains("host desktop app"))
        #expect(model.strictInputGuardsIsReadOnly == true)

        // Update host value to On and reload -> reflects On with zero writes
        service.states[0].settings.cuaStrictInputGuards = true
        await model.load()
        #expect(model.strictInputGuardsDisplay == .on)
        #expect(model.strictInputGuardsValueLabel == "On")
        #expect(service.updateCalls.isEmpty)

        // Multi-environment mixed values show Mixed read-only
        let secondEnv = makeServerEnv(id: "remote", label: "Remote", cuaStrictInputGuards: false)
        let mixedService = FakeServerControlsService(states: [service.states[0], secondEnv])
        let mixedModel = SettingsServerControlsModel(
            page: .agentBehavior,
            environmentIDs: ["local", "remote"],
            service: mixedService
        )
        await mixedModel.load()
        #expect(mixedModel.strictInputGuardsDisplay == .mixed)
        #expect(mixedModel.strictInputGuardsValueLabel == "Mixed")
        #expect(mixedService.updateCalls.isEmpty)

        // Wire patch encoder under .goat2 emits ONLY canonical ClientFrame::UpdateSettings fields
        // and never emits cuaStrictInputGuards or unknown legacy GOAT 1 keys.
        var patch = ServerControlsPatch()
        patch.enableCua = false
        patch.branchNamingMode = .staticPrefix
        let goat2Wire = ServerControlsWireCodec.encodePatch(patch, wireContract: .goat2)
        #expect(goat2Wire["cuaStrictInputGuards"] == nil)
        #expect(goat2Wire["computerUseEnabled"] as? Bool == false)
        #expect(goat2Wire["branchNamingMode"] == nil)

        // When host has not reported cuaStrictInputGuards (nil), display stays .unavailable
        // instead of fabricating "Off".
        let unhydratedEnv = makeServerEnv(id: "new", label: "Fresh Host", cuaStrictInputGuards: nil)
        let unhydratedModel = SettingsServerControlsModel(
            page: .agentBehavior,
            environmentIDs: ["new"],
            service: FakeServerControlsService(states: [unhydratedEnv])
        )
        await unhydratedModel.load()
        #expect(unhydratedModel.strictInputGuardsDisplay == .unavailable)
        #expect(unhydratedModel.strictInputGuardsValueLabel == "Managed on host desktop")
    }

    @Test func doubleOptionalMixedStateDetectsInheritVsExplicitValueAndNonPreviewFailsClosed() async {
        // Double-optional regression: [nil (Inherit), .worktree] MUST report mixed, not Inherit.
        var inheritEnv = makeServerEnv(id: "a", label: "Host A")
        inheritEnv.settings.defaultThreadEnvMode = nil
        inheritEnv.settings.worktreeSubmodules = nil
        var explicitEnv = makeServerEnv(id: "b", label: "Host B")
        explicitEnv.settings.defaultThreadEnvMode = .worktree
        explicitEnv.settings.worktreeSubmodules = .topLevel

        let model = SettingsServerControlsModel(
            page: .newThreads,
            environmentIDs: ["a", "b"],
            service: FakeServerControlsService(states: [inheritEnv, explicitEnv])
        )
        await model.load()
        #expect(model.isThreadEnvModeMixed == true)
        #expect(model.uniformThreadEnvMode == nil)
        #expect(model.isWorktreeSubmodulesMixed == true)
        #expect(model.uniformWorktreeSubmodules == nil)

        // Non-preview unconfigured client must fail closed (never fake success).
        let unconfigured = UnconfiguredGoatCoreClient()
        let liveSvc = LiveSettingsServerControlsService(
            client: unconfigured,
            machines: { [SettingsMachineRecord(id: "m1", label: "Studio", status: .online)] }
        )
        await #expect(throws: (any Error).self) {
            _ = try await liveSvc.loadEnvironments(environmentIDs: ["m1"])
        }
        var patch = ServerControlsPatch()
        patch.enableCua = false
        await #expect(throws: (any Error).self) {
            _ = try await liveSvc.updateSettings(environmentID: "m1", patch: patch)
        }
        await #expect(throws: (any Error).self) {
            _ = try await liveSvc.removeComputerUseAllowedApp(environmentID: "m1", app: "Safari")
        }
        await #expect(throws: (any Error).self) {
            _ = try await liveSvc.resumeComputerUse(environmentID: "m1")
        }
        let skillsSvc = LiveSettingsSkillsService(client: unconfigured)
        await #expect(throws: (any Error).self) {
            _ = try await skillsSvc.rescanSkills(environmentID: "m1", includeBuiltIn: true)
        }
    }

    @Test func computerUseToggleAllowedAppsErrorRetryResumeAndBlockedHostsMatchRN() async {
        let env = makeServerEnv(
            id: "studio",
            label: "Mac Studio",
            enableCua: true,
            cuaAllowedApps: ["Safari"]
        )
        var stoppedEnv = env
        stoppedEnv.computerUseEmergencyStopped = true
        let service = FakeServerControlsService(states: [stoppedEnv])
        let model = SettingsServerControlsModel(
            page: .agentBehavior,
            environmentIDs: ["studio"],
            service: service
        )
        await model.load()

        // Computer Use toggle writes enableCua
        await model.setEnableCua(false)
        #expect(model.uniformEnableCua == false)
        #expect(service.updateCalls.last?.patch.enableCua == false)

        // Emergency stop resume clears stopped state
        #expect(model.anyComputerUseEmergencyStopped == true)
        await model.resumeComputerUse(environmentID: "studio")
        #expect(service.resumedEnvs == ["studio"])
        #expect(model.anyComputerUseEmergencyStopped == false)

        // Allowed app removal fails -> surfaces alert, retries -> removes app (#3556)
        service.failRemoveAppError = "Local is busy."
        await model.removeAllowedApp(environmentID: "studio", app: "Safari")
        #expect(model.allowedAppErrorAlert?.title == "Could not remove the app")
        #expect(model.allowedAppErrorAlert?.message == "Mac Studio: Local is busy.")
        #expect(model.allowedAppsEntries.count == 1)

        service.failRemoveAppError = nil
        await model.removeAllowedApp(environmentID: "studio", app: "Safari")
        #expect(service.removedApps.count == 1)
        #expect(model.allowedAppsEntries.isEmpty)

        // Blocked browser hosts rejects URLs/paths and normalizes bare hostnames
        let bad = await model.addBlockedBrowserHost("https://example.com/path")
        #expect(bad == false)
        #expect(model.blockedHostValidationError != nil)
        let good = await model.addBlockedBrowserHost(" Example.COM. ")
        #expect(good == true)
        #expect(model.blockedBrowserHosts == ["example.com"])
        await model.removeBlockedBrowserHost("example.com")
        #expect(model.blockedBrowserHosts == [])

        // Computer Use Advanced skills toggle computer-use and screen-code in disabledBuiltInSkills
        #expect(model.computerUseSkillEnabled == true)
        #expect(model.screenCodeSkillEnabled == true)
        await model.setBuiltInSkill(.computerUse, enabled: false)
        await model.setBuiltInSkill(.screenCode, enabled: false)
        #expect(model.computerUseSkillEnabled == false)
        #expect(model.screenCodeSkillEnabled == false)
    }

    @Test func capabilityGatingDisablesUnsupportedControls() async {
        var caps = ServerControlsCapabilities.allEnabled
        caps.automaticServerUpdates = false
        caps.codexTurnSurvival = false
        caps.keepAwakeWhileAgentsWork = false
        caps.blockedBrowserHosts = false
        let env = makeServerEnv(capabilities: caps)
        let service = FakeServerControlsService(states: [env])
        let model = SettingsServerControlsModel(page: .maintenance, environmentIDs: ["studio"], service: service)
        await model.load()
        #expect(model.supportsAutomaticServerUpdates == false)
        #expect(model.supportsCodexSurvival == false)
        #expect(model.supportsKeepAwake == false)
        #expect(model.supportsBlockedBrowserHosts == false)
    }

    @Test func allFourServerControlRoutesWireToWritableDestination() {
        let destinations = SettingsPageDestinations.live(SettingsPageContext(
            client: PreviewGoatCoreClient(),
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            identity: .preview,
            machines: { [SettingsMachineRecord(id: "m1", label: "Studio", status: .online)] }
        ))
        for route: SettingsRouteName in [
            .settingsEnvironmentNewThreads,
            .settingsEnvironmentSourceControl,
            .settingsEnvironmentAgentBehavior,
            .settingsEnvironmentMaintenance,
        ] {
            #expect(destinations.canOpen(route))
            #expect(destinations.page(for: SettingsRouteRequest(route), onOpen: { _ in }) != nil)
        }
    }
}

// MARK: - 3. Built-in & Global Skills UI Tests (P1)

@MainActor
@Suite("Build 17 Settings Parity: Built-in & Global Skills")
struct Build17SkillsParityTests {
    @Test func builtInSkillsToggleAndProjectOverrideDisclosureMatchRN() async {
        let env = makeServerEnv(id: "studio", label: "Mac Studio")
        let service = FakeServerControlsService(states: [env])
        let model = SettingsServerControlsModel(
            page: .agentBehavior,
            environmentIDs: ["studio"],
            service: service
        )
        await model.load()
        #expect(model.supportedBuiltInSkills == [.goatDiscipline, .goatDocs])
        #expect(model.builtInSkillEnabled(.goatDiscipline) == true)
        #expect(model.builtInSkillEnabled(.goatDocs) == true)

        await model.setBuiltInSkill(.goatDiscipline, enabled: false)
        #expect(model.builtInSkillEnabled(.goatDiscipline) == false)
        #expect(service.updateCalls.last?.patch.disabledBuiltInSkills == ["goat-discipline"])

        await model.setBuiltInSkill(.goatDiscipline, enabled: true)
        #expect(model.builtInSkillEnabled(.goatDiscipline) == true)
        #expect(service.updateCalls.last?.patch.disabledBuiltInSkills == [])
    }

    @Test func globalAndBuiltInSkillsInventoryFiltersInspectsRescansAndRecoversFromErrors() async {
        let inventory = GlobalSkillsInventorySnapshot(
            globalSkillsDir: "/Users/test/.goat2/skills",
            skills: [
                GlobalSkillRecord(
                    name: "goat-discipline",
                    path: "builtin://goat-discipline",
                    scope: "built_in",
                    enabled: true,
                    displayName: "Development discipline skill",
                    description: "Code-change guidance",
                    slug: "goat-discipline",
                    pluginName: nil
                ),
                GlobalSkillRecord(
                    name: "deploy-helper",
                    path: "/Users/test/.goat2/skills/deploy-helper/SKILL.md",
                    scope: "global",
                    enabled: true,
                    displayName: "Deploy Helper",
                    description: "Checks release artifacts before shipping.",
                    slug: "goat:deploy-helper",
                    pluginName: "ops-kit"
                ),
                GlobalSkillRecord(
                    name: "legacy-audit",
                    path: "/Users/test/.goat2/skills/legacy-audit/SKILL.md",
                    scope: "global",
                    enabled: false,
                    displayName: "Legacy Audit",
                    description: "Disabled audit helper.",
                    slug: "goat:legacy-audit",
                    pluginName: nil
                ),
            ]
        )
        let service = FakeSkillsService(snapshotByEnv: ["studio": inventory])
        let model = SettingsSkillsModel(
            environmentID: "studio",
            environmentLabel: "Mac Studio",
            service: service
        )

        // Error state + retry recovery
        service.failError = "Host offline."
        await model.rescan()
        #expect(model.errorMessage == "Host offline.")
        #expect(model.allSkills.isEmpty)

        // Retry succeeds and populates Built-in & Global lists
        service.failError = nil
        await model.rescan()
        #expect(model.errorMessage == nil)
        #expect(model.globalSkillsDir == "/Users/test/.goat2/skills")
        #expect(model.builtInSkills.map(\.name) == ["goat-discipline"])
        #expect(model.globalSkills.map(\.name) == ["deploy-helper", "legacy-audit"])

        // Scope filter & search query
        model.scopeFilter = .global
        #expect(model.filteredSkills.map(\.name) == ["deploy-helper", "legacy-audit"])
        model.searchQuery = "ops-kit"
        #expect(model.filteredSkills.map(\.name) == ["deploy-helper"])
        model.scopeFilter = .builtIn
        model.searchQuery = ""
        #expect(model.filteredSkills.map(\.name) == ["goat-discipline"])

        // Inspection selection
        model.inspect(inventory.skills[1])
        #expect(model.inspectedSkill?.name == "deploy-helper")
        #expect(model.inspectedSkill?.pluginName == "ops-kit")
        model.dismissInspection()
        #expect(model.inspectedSkill == nil)
    }

    @Test func machineDetailWiresSkillsAndServerControlEntriesForOnlineHost() async {
        let inventory = GlobalSkillsInventorySnapshot(
            globalSkillsDir: "/Users/test/.goat2/skills",
            skills: [
                GlobalSkillRecord(name: "goat-docs", path: "builtin://goat-docs", scope: "built_in", enabled: true)
            ]
        )
        let skillsService = FakeSkillsService(snapshotByEnv: ["studio": inventory])
        let vm = SettingsMachineDetailViewModel(
            environmentID: "studio",
            client: PreviewMachinesClient([SettingsMachineRecord(id: "studio", label: "Mac Studio", status: .online)]),
            canOpen: { route in
                [.settingsEnvironmentNewThreads, .settingsEnvironmentAgentBehavior].contains(route)
            },
            scopeMachines: { [SettingsMachineRecord(id: "studio", label: "Mac Studio", status: .online)] },
            skillsService: skillsService
        )
        await vm.load()
        #expect(vm.isMachineOnline == true)
        #expect(vm.showsServerControlEntries == true)
        #expect(vm.serverControlEntries.map(\.route) == [.settingsEnvironmentNewThreads, .settingsEnvironmentAgentBehavior])
        #expect(vm.skillsModel != nil)
        await vm.skillsModel?.rescan()
        #expect(vm.skillsModel?.builtInSkills.map(\.name) == ["goat-docs"])
    }
}

@MainActor
private final class PreviewMachinesClient: SettingsMachinesClienting {
    let list: [SettingsMachineRecord]
    init(_ list: [SettingsMachineRecord]) { self.list = list }
    func loadMachines() async throws -> [SettingsMachineRecord] { list }
    func removeMachine(id: String) async throws {}
    func reconnectMachine(id: String) async throws -> SettingsMachineRecord {
        list.first(where: { $0.id == id }) ?? SettingsMachineRecord(id: id, label: id, status: .online)
    }
}
