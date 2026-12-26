import Foundation

/// Live `SettingsLiveVoiceByokServing` delegating directly to the canonical `GoatCoreLiveVoiceProviding`
/// conformance on `LiveGoatCoreClient`, `CutoverGatedGoatCoreClient`, and `DeferredLiveGoatCoreClient`.
/// Plaintext API keys are sent write-only over Noise-encrypted Pen HTTP into the host's secrets vault
/// and are never stored on this device.
@MainActor
public final class LiveSettingsLiveVoiceByokService: SettingsLiveVoiceByokServing {
    private let client: any GoatCoreClientProtocol

    public init(client: any GoatCoreClientProtocol) {
        self.client = client
    }

    private func liveVoiceClient() throws -> any GoatCoreLiveVoiceProviding {
        guard let provider = client as? any GoatCoreLiveVoiceProviding else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Live Voice BYOK is unavailable on this client."))
        }
        return provider
    }

    public func fetchProviders(environmentID: String) async throws -> LiveVoiceByokConfigSnapshot {
        try await liveVoiceClient().fetchLiveVoiceByokProviders(environmentID: environmentID)
    }

    public func saveProviderKey(
        environmentID: String,
        provider: LiveVoiceByokProvider,
        apiKey: String
    ) async throws -> LiveVoiceByokConfigSnapshot {
        try await liveVoiceClient().saveLiveVoiceByokProviderKey(
            environmentID: environmentID,
            provider: provider,
            apiKey: apiKey
        )
    }

    public func removeProviderKey(
        environmentID: String,
        provider: LiveVoiceByokProvider
    ) async throws -> LiveVoiceByokConfigSnapshot {
        try await liveVoiceClient().removeLiveVoiceByokProviderKey(
            environmentID: environmentID,
            provider: provider
        )
    }

    public func updateSettings(
        environmentID: String,
        settings: LiveVoiceSettings
    ) async throws -> LiveVoiceByokConfigSnapshot {
        try await liveVoiceClient().updateLiveVoiceByokSettings(
            environmentID: environmentID,
            settings: settings
        )
    }

    public func fetchProviderVoices(
        environmentID: String,
        provider: LiveVoiceByokProvider
    ) async throws -> [LiveVoiceVoiceOption] {
        try await liveVoiceClient().fetchLiveVoiceByokProviderVoices(
            environmentID: environmentID,
            provider: provider
        )
    }
}
