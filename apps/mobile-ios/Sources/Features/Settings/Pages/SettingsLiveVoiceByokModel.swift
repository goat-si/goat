import Foundation
import Observation

/// Observable state for Settings > Microphone > Live Voice (BYOK) (PR #6862 parity).
/// Manages multi-environment selection, write-only API key writes/deletes, Hearing (STT) &
/// Speaking (TTS) routing, voice catalogs, and optional model overrides with optimistic rollback.
@Observable
@MainActor
public final class SettingsLiveVoiceByokModel {
    public let environments: [SettingsVoiceEnvironmentOption]
    private let service: any SettingsLiveVoiceByokServing

    public private(set) var selectedEnvironmentID: String?
    public private(set) var config: LiveVoiceByokConfigSnapshot?
    public private(set) var isLoading = false
    public private(set) var isBusy = false
    public private(set) var errorMessage: String?
    public private(set) var extraVoices: [LiveVoiceByokProvider: [LiveVoiceVoiceOption]] = [:]

    // Inline key editor state — wiped immediately on save, cancel, environment switch, or disappear.
    public private(set) var editingProvider: LiveVoiceByokProvider?
    public var draftKey: String = ""
    public private(set) var providerErrors: [LiveVoiceByokProvider: String] = [:]
    /// The Remove question on screen, naming its provider.
    public private(set) var removeKeyConfirm: SettingsConfirm?

    // Optional model override editor state per provider.
    public private(set) var editingModelProvider: LiveVoiceByokProvider?
    public var draftModelID: String = ""

    private var envGeneration: UInt64 = 0
    private var loadGeneration: UInt64 = 0

    public let sectionTitle = "Live Voice (BYOK)"
    public var vaultFooter: String { GoatL10n.sourceText("API keys are encrypted in your host's secrets vault and never stored on this phone. Configure ElevenLabs, OpenAI, Gemini, or Grok to use Live Voice without ChatGPT sign-in or a local speech model.") }

    public init(
        environments: [SettingsVoiceEnvironmentOption],
        selectedEnvironmentID: String? = nil,
        service: any SettingsLiveVoiceByokServing
    ) {
        self.environments = environments
        self.selectedEnvironmentID = selectedEnvironmentID ?? environments.first?.id
        self.service = service
    }

    public var hasEnvironment: Bool { selectedEnvironmentID != nil }
    public var providers: [LiveVoiceProviderStatus] { config?.providers ?? [] }
    public var settings: LiveVoiceSettings { config?.settings ?? LiveVoiceSettings() }

    public func providerError(for provider: LiveVoiceByokProvider) -> String? {
        providerErrors[provider]
    }

    public func isReady(_ provider: LiveVoiceByokProvider) -> Bool {
        providers.contains { $0.provider == provider && $0.ready }
    }

    public func isHearingOptionDisabled(_ option: LiveVoiceHearingProvider) -> Bool {
        if isBusy || config == nil { return true }
        guard let byok = option.byokProvider else { return false }
        return !isReady(byok)
    }

    public func isSpeakingOptionDisabled(_ option: LiveVoiceSpeakingProvider) -> Bool {
        if isBusy || config == nil { return true }
        guard let byok = option.byokProvider else { return false }
        return !isReady(byok)
    }

    public func voices(for provider: LiveVoiceByokProvider) -> [LiveVoiceVoiceOption] {
        if let loaded = extraVoices[provider], !loaded.isEmpty {
            return loaded
        }
        return providers.first { $0.provider == provider }?.voices ?? []
    }

    public func activeVoiceID(for entry: LiveVoiceProviderStatus) -> String {
        let candidates = voices(for: entry.provider)
        let stored = settings.voices[entry.provider.rawValue]
        if let stored, entry.provider == .elevenlabs || candidates.contains(where: { $0.id == stored }) {
            return stored
        }
        return entry.defaultVoice
    }

    public func activeModelID(for provider: LiveVoiceByokProvider) -> String? {
        let raw = settings.models[provider.rawValue]?.trimmingCharacters(in: .whitespacesAndNewlines)
        return raw?.isEmpty == false ? raw : nil
    }

    public func selectEnvironment(_ environmentID: String) async {
        guard selectedEnvironmentID != environmentID,
              environments.contains(where: { $0.id == environmentID }) else { return }
        envGeneration &+= 1
        clearSensitiveDrafts()
        editingModelProvider = nil
        draftModelID = ""
        selectedEnvironmentID = environmentID
        config = nil
        extraVoices = [:]
        providerErrors = [:]
        errorMessage = nil
        isBusy = false
        await refresh()
    }

    public func refresh() async {
        guard let envID = selectedEnvironmentID else {
            config = nil
            return
        }
        loadGeneration &+= 1
        let generation = loadGeneration
        let envGen = envGeneration
        isLoading = true
        errorMessage = nil
        do {
            let fetched = try await service.fetchProviders(environmentID: envID)
            guard generation == loadGeneration, envGen == envGeneration, selectedEnvironmentID == envID else { return }
            guard !fetched.consumerOauthProxyingAllowed else {
                errorMessage = GoatL10n.sourceText("Invalid Live Voice provider response.")
                if generation == loadGeneration && envGen == envGeneration { isLoading = false }
                return
            }
            config = fetched
        } catch {
            guard generation == loadGeneration, envGen == envGeneration, selectedEnvironmentID == envID else { return }
            errorMessage = Self.readableError(error, fallback: GoatL10n.sourceText("Could not load Live Voice providers."))
        }
        if generation == loadGeneration && envGen == envGeneration {
            isLoading = false
        }
    }

    public func beginEditingKey(for provider: LiveVoiceByokProvider) {
        draftKey = ""
        providerErrors.removeValue(forKey: provider)
        editingProvider = provider
    }

    public func cancelEditingKey() {
        if let provider = editingProvider {
            providerErrors.removeValue(forKey: provider)
        }
        clearSensitiveDrafts()
    }

    public func clearSensitiveDrafts() {
        draftKey = ""
        editingProvider = nil
    }

    public func saveEditingKey() async {
        guard !isBusy, let provider = editingProvider else { return }
        let trimmed = draftKey.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            providerErrors[provider] = GoatL10n.sourceText("Enter an API key before saving.")
            return
        }
        guard let envID = selectedEnvironmentID else { return }
        let envGen = envGeneration
        providerErrors.removeValue(forKey: provider)
        isBusy = true
        errorMessage = nil
        draftKey = ""
        defer { if envGen == envGeneration { isBusy = false } }
        do {
            let updated = try await service.saveProviderKey(
                environmentID: envID,
                provider: provider,
                apiKey: trimmed
            )
            guard envGen == envGeneration, selectedEnvironmentID == envID else { return }
            guard !updated.consumerOauthProxyingAllowed else {
                providerErrors[provider] = GoatL10n.sourceText("Invalid Live Voice provider response.")
                return
            }
            config = updated
            extraVoices[provider] = nil
            editingProvider = nil
        } catch {
            guard envGen == envGeneration, selectedEnvironmentID == envID else { return }
            providerErrors[provider] = Self.readableError(error, fallback: GoatL10n.sourceText("Could not save API key."))
        }
    }

    /// Remove asks first: the computer deletes the saved key only after Remove in the question.
    public func requestRemoveKey(for provider: LiveVoiceByokProvider, locale: Locale? = nil) {
        guard !isBusy, let entry = providers.first(where: { $0.provider == provider }), entry.hasStoredKey else { return }
        removeKeyConfirm = SettingsConfirm(
            title: GoatL10n.sourceText("Remove the \(entry.label) key?", locale: locale),
            message: GoatL10n.sourceText("Live Voice stops using it, and the computer deletes it from its secrets vault. You can add it again later.", locale: locale),
            confirmTitle: GoatL10n.sourceText("Remove", locale: locale),
            cancelTitle: GoatL10n.sourceText("Cancel", locale: locale),
            isDestructive: true,
            targetID: provider.rawValue
        )
    }

    public func cancelRemoveKey() { removeKeyConfirm = nil }

    /// Takes the question the alert showed: closing the alert clears the shown one first.
    public func confirmRemoveKey(_ prompt: SettingsConfirm) async {
        removeKeyConfirm = nil
        guard let provider = prompt.targetID.flatMap(LiveVoiceByokProvider.init(rawValue:)) else { return }
        await removeKey(for: provider)
    }

    public func removeKey(for provider: LiveVoiceByokProvider) async {
        guard !isBusy, let envID = selectedEnvironmentID else { return }
        let envGen = envGeneration
        providerErrors.removeValue(forKey: provider)
        isBusy = true
        errorMessage = nil
        defer { if envGen == envGeneration { isBusy = false } }
        do {
            let updated = try await service.removeProviderKey(environmentID: envID, provider: provider)
            guard envGen == envGeneration, selectedEnvironmentID == envID else { return }
            guard !updated.consumerOauthProxyingAllowed else {
                providerErrors[provider] = GoatL10n.sourceText("Invalid Live Voice provider response.")
                return
            }
            config = updated
            extraVoices.removeValue(forKey: provider)
        } catch {
            guard envGen == envGeneration, selectedEnvironmentID == envID else { return }
            providerErrors[provider] = Self.readableError(error, fallback: GoatL10n.sourceText("Could not remove API key."))
        }
    }

    public func selectHearing(_ option: LiveVoiceHearingProvider) async {
        guard !isHearingOptionDisabled(option) else { return }
        var next = settings
        next.hearingProvider = option
        await commitSettings(next)
    }

    public func selectSpeaking(_ option: LiveVoiceSpeakingProvider) async {
        guard !isSpeakingOptionDisabled(option) else { return }
        var next = settings
        next.speakingProvider = option
        await commitSettings(next)
    }

    public func selectVoice(provider: LiveVoiceByokProvider, voiceID: String) async {
        guard config != nil, !isBusy else { return }
        var next = settings
        next.voices[provider.rawValue] = voiceID.isEmpty ? nil : voiceID
        await commitSettings(next)
    }

    public func beginEditingModel(for provider: LiveVoiceByokProvider) {
        editingModelProvider = provider
        draftModelID = activeModelID(for: provider) ?? ""
        providerErrors.removeValue(forKey: provider)
    }

    public func cancelEditingModel() {
        if let provider = editingModelProvider {
            providerErrors.removeValue(forKey: provider)
        }
        editingModelProvider = nil
        draftModelID = ""
    }

    public func saveEditingModel() async {
        guard let provider = editingModelProvider else { return }
        await updateModel(provider: provider, modelID: draftModelID)
        if providerErrors[provider] == nil {
            editingModelProvider = nil
            draftModelID = ""
        }
    }

    public func updateModel(provider: LiveVoiceByokProvider, modelID: String) async {
        guard config != nil, !isBusy else { return }
        let trimmed = modelID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard LiveVoiceByokWireCodec.isValidModelIdentifier(trimmed) else {
            providerErrors[provider] = GoatL10n.sourceText("Model ID may contain only letters, digits, '.', '-', and '_'.")
            return
        }
        providerErrors.removeValue(forKey: provider)
        var next = settings
        if trimmed.isEmpty {
            next.models.removeValue(forKey: provider.rawValue)
        } else {
            next.models[provider.rawValue] = trimmed
        }
        await commitSettings(next)
    }

    public func refreshVoices(for provider: LiveVoiceByokProvider) async {
        guard !isBusy, let envID = selectedEnvironmentID else { return }
        let envGen = envGeneration
        isBusy = true
        errorMessage = nil
        defer { if envGen == envGeneration { isBusy = false } }
        extraVoices[provider] = nil
        do {
            let fetched = try await service.fetchProviderVoices(environmentID: envID, provider: provider)
            guard envGen == envGeneration, selectedEnvironmentID == envID else { return }
            extraVoices[provider] = fetched
            if fetched.isEmpty { errorMessage = GoatL10n.sourceText("Could not load voices.") }
        } catch {
            guard envGen == envGeneration, selectedEnvironmentID == envID else { return }
            errorMessage = Self.readableError(error, fallback: GoatL10n.sourceText("Could not load voices."))
        }
    }

    /// Optimistic update with automatic rollback on failure.
    private func commitSettings(_ next: LiveVoiceSettings) async {
        guard let envID = selectedEnvironmentID, let previous = config else { return }
        let envGen = envGeneration
        config = LiveVoiceByokConfigSnapshot(
            consumerOauthProxyingAllowed: previous.consumerOauthProxyingAllowed,
            providers: previous.providers,
            settings: next
        )
        isBusy = true
        errorMessage = nil
        defer { if envGen == envGeneration { isBusy = false } }
        do {
            let confirmed = try await service.updateSettings(environmentID: envID, settings: next)
            guard envGen == envGeneration, selectedEnvironmentID == envID else { return }
            guard !confirmed.consumerOauthProxyingAllowed else {
                config = previous
                errorMessage = GoatL10n.sourceText("Invalid Live Voice provider response.")
                return
            }
            config = confirmed
        } catch {
            guard envGen == envGeneration, selectedEnvironmentID == envID else { return }
            config = previous
            errorMessage = Self.readableError(error, fallback: GoatL10n.sourceText("Could not save Live Voice settings."))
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
