import Foundation
import Observation

/// `@Observable` BYOK Live Voice provider & key management ViewModel (`#6862` parity).
///
/// Security invariants:
/// - Plaintext API keys are NEVER persisted in `UserDefaults`, `@AppStorage`, files, or logs.
/// - Keys are transmitted write-only over Pen 2 Noise-encrypted HTTP directly into the paired
///   host's encrypted `ManagedSecretsVault`.
/// - Transient in-memory draft keys are wiped immediately on save, cancel, error, or view exit.
/// - Enforces `consumerOauthProxyingAllowed == false` fail-closed.
@Observable
@MainActor
public final class LiveVoiceByokViewModel {
    private let client: any GoatCoreLiveVoiceProviding
    private let rustSession: RustLiveVoiceSessionBridge
    public let environmentID: String

    public private(set) var providers: [LiveVoiceProviderStatus] = []
    public private(set) var settings: LiveVoiceSettings = LiveVoiceSettings()
    public private(set) var extraVoicesByProvider: [LiveVoiceByokProvider: [LiveVoiceVoiceOption]] = [:]
    public private(set) var isLoading: Bool = false
    public private(set) var isBusy: Bool = false
    /// A save sends every voice and model at once. Before they were read, it would replace the saved ones with nothing.
    public private(set) var hasLoadedSettings = false
    public var canChangeSettings: Bool { hasLoadedSettings && !isBusy }
    public private(set) var loadErrorMessage: String?

    private var editingProviders: Set<LiveVoiceByokProvider> = []
    private var draftKeysByProvider: [LiveVoiceByokProvider: String] = [:]
    private var rowErrorsByProvider: [LiveVoiceByokProvider: String] = [:]

    public init(
        client: any GoatCoreLiveVoiceProviding,
        environmentID: String
    ) {
        self.client = client
        self.environmentID = environmentID
        self.rustSession = RustLiveVoiceSessionBridge(environmentID: environmentID)
    }

    /// Canonical BYOK provider catalog backed by Rust `LiveVoiceSessionHandle`.
    public var byokCatalog: RustLiveVoiceByokCatalog { rustSession.byokProviderCatalog() }

    /// Validates an official provider URL against Rust pinned-host guardrails.
    public func validateProviderURL(_ url: String, for provider: LiveVoiceByokProvider) throws -> String {
        try rustSession.validateProviderURL(provider: provider, url: url)
    }

    // MARK: - Queries

    public func isEditingKey(for provider: LiveVoiceByokProvider) -> Bool {
        editingProviders.contains(provider)
    }

    public func draftKey(for provider: LiveVoiceByokProvider) -> String {
        draftKeysByProvider[provider] ?? ""
    }

    public func errorMessage(for provider: LiveVoiceByokProvider) -> String? {
        rowErrorsByProvider[provider]
    }

    public func voices(for entry: LiveVoiceProviderStatus) -> [LiveVoiceVoiceOption] {
        if let extra = extraVoicesByProvider[entry.provider], !extra.isEmpty {
            return extra
        }
        return entry.voices
    }

    public func selectedVoiceID(for entry: LiveVoiceProviderStatus) -> String {
        let catalog = voices(for: entry)
        if let saved = settings.voices[entry.provider.rawValue],
           entry.provider == .elevenlabs || catalog.contains(where: { $0.id == saved }) {
            return saved
        }
        return entry.defaultVoice
    }

    public func isHearingProviderReady(_ provider: LiveVoiceHearingProvider) -> Bool {
        guard let byok = provider.byokProvider else { return true }
        return providers.first(where: { $0.provider == byok })?.ready == true
    }

    public func isSpeakingProviderReady(_ provider: LiveVoiceSpeakingProvider) -> Bool {
        guard let byok = provider.byokProvider else { return true }
        return providers.first(where: { $0.provider == byok })?.ready == true
    }

    // MARK: - Loading & Settings Mutations

    public func load() async {
        guard !isLoading else { return }
        isLoading = true
        loadErrorMessage = nil
        defer { isLoading = false }

        do {
            let snapshot = try await client.fetchLiveVoiceByokProviders(environmentID: environmentID)
            applySnapshot(snapshot)
        } catch {
            loadErrorMessage = error.localizedDescription
        }
    }

    public func selectHearingProvider(_ provider: LiveVoiceHearingProvider) async {
        guard canChangeSettings else { return }
        var next = settings
        next.hearingProvider = provider
        await persistSettings(next)
    }

    public func selectSpeakingProvider(_ provider: LiveVoiceSpeakingProvider) async {
        guard canChangeSettings else { return }
        var next = settings
        next.speakingProvider = provider
        await persistSettings(next)
    }

    public func selectVoice(provider: LiveVoiceByokProvider, voiceID: String) async {
        let trimmed = voiceID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard canChangeSettings, trimmed.isEmpty || LiveVoiceV2Wire.isSafeVoiceIdentifier(trimmed) else { return }
        var next = settings
        next.voices[provider.rawValue] = trimmed.isEmpty ? nil : trimmed
        await persistSettings(next)
    }

    public func selectModel(provider: LiveVoiceByokProvider, modelID: String) async {
        let trimmed = modelID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard canChangeSettings, LiveVoiceV2Wire.isSafeModelIdentifier(trimmed) else { return }
        var next = settings
        next.models[provider.rawValue] = trimmed
        await persistSettings(next)
    }

    public func refreshVoices(for provider: LiveVoiceByokProvider) async {
        guard !isBusy else { return }
        isBusy = true
        defer { isBusy = false }

        rowErrorsByProvider[provider] = nil
        extraVoicesByProvider[provider] = nil
        do {
            let options = try await client.fetchLiveVoiceByokProviderVoices(
                environmentID: environmentID,
                provider: provider
            )
            extraVoicesByProvider[provider] = options
            if options.isEmpty { rowErrorsByProvider[provider] = GoatL10n.sourceText("Could not load voices.") }
        } catch {
            rowErrorsByProvider[provider] = error.localizedDescription
        }
    }

    // MARK: - Write-Only Key Management (Zero Local Persistence)

    public func beginEditingKey(for provider: LiveVoiceByokProvider) {
        rowErrorsByProvider[provider] = nil
        draftKeysByProvider[provider] = ""
        editingProviders.insert(provider)
    }

    public func updateDraftKey(_ value: String, for provider: LiveVoiceByokProvider) {
        draftKeysByProvider[provider] = value
    }

    public func cancelEditingKey(for provider: LiveVoiceByokProvider) {
        draftKeysByProvider[provider] = ""
        rowErrorsByProvider[provider] = nil
        editingProviders.remove(provider)
    }

    @discardableResult
    public func saveKey(for provider: LiveVoiceByokProvider) async -> Bool {
        guard !isBusy else { return false }
        let trimmed = (draftKeysByProvider[provider] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            rowErrorsByProvider[provider] = GoatL10n.sourceText("Enter an API key before saving.")
            return false
        }

        // Immediately clear draft from ViewModel state before awaiting network I/O so it never
        // lingers on error or cancellation.
        draftKeysByProvider[provider] = ""
        rowErrorsByProvider[provider] = nil
        // Reject consumer OAuth JWTs locally via Rust auth-guard before sending anything over Pen.
        if trimmed.hasPrefix("eyJ"), trimmed.split(separator: ".").count == 3 {
            do { _ = try rustSession.validateByokKey(provider: provider, rawApiKey: trimmed) }
            catch {
                rowErrorsByProvider[provider] = error.localizedDescription
                return false
            }
        }
        isBusy = true
        defer { isBusy = false }

        do {
            let snapshot = try await client.saveLiveVoiceByokProviderKey(
                environmentID: environmentID,
                provider: provider,
                apiKey: trimmed
            )
            applySnapshot(snapshot)
            extraVoicesByProvider[provider] = nil
            editingProviders.remove(provider)
            return true
        } catch {
            rowErrorsByProvider[provider] = error.localizedDescription
            return false
        }
    }

    public func removeKey(for provider: LiveVoiceByokProvider) async {
        guard !isBusy else { return }
        rowErrorsByProvider[provider] = nil
        isBusy = true
        defer { isBusy = false }

        do {
            let snapshot = try await client.removeLiveVoiceByokProviderKey(
                environmentID: environmentID,
                provider: provider
            )
            applySnapshot(snapshot)
            extraVoicesByProvider[provider] = nil
        } catch {
            rowErrorsByProvider[provider] = error.localizedDescription
        }
    }

    public func synthesizeModularSpeech(text: String) async throws -> Data {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw LiveVoiceV2Error.invalidPayload("Speech text cannot be empty.")
        }
        return try await client.synthesizeLiveVoiceByokTts(
            environmentID: environmentID,
            request: LiveVoiceTtsRequest(text: trimmed)
        )
    }

    /// Wipes every transient API key draft from memory (called on view disappear / background).
    public func clearAllDraftSecrets() {
        for key in draftKeysByProvider.keys {
            draftKeysByProvider[key] = ""
        }
        draftKeysByProvider.removeAll()
        editingProviders.removeAll()
    }

    // MARK: - Private Helpers

    private func persistSettings(_ next: LiveVoiceSettings) async {
        isBusy = true
        loadErrorMessage = nil
        defer { isBusy = false }

        do {
            let snapshot = try await client.updateLiveVoiceByokSettings(
                environmentID: environmentID,
                settings: next
            )
            applySnapshot(snapshot)
        } catch {
            loadErrorMessage = error.localizedDescription
        }
    }

    private func applySnapshot(_ snapshot: LiveVoiceByokConfigSnapshot) {
        guard !snapshot.consumerOauthProxyingAllowed else {
            loadErrorMessage = LiveVoiceV2Error.unsafeAuthPolicy.localizedDescription
            return
        }
        let ordered = LiveVoiceByokProvider.allCases.compactMap { kind in
            snapshot.providers.first(where: { $0.provider == kind })
        }
        providers = ordered.isEmpty ? snapshot.providers : ordered
        settings = snapshot.settings
        hasLoadedSettings = true
    }
}
