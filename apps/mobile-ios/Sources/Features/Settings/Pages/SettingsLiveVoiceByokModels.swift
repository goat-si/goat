import Foundation

/// Wire codec & protocol boundary for Settings > Microphone > Live Voice (BYOK) (PR #6862 parity).
/// Reuses canonical `LiveVoiceByok*` models and `LiveVoiceV2Wire` from `Sources/Features/Voice`.
public enum LiveVoiceByokWireCodec {
    public static func decodeConfigSnapshot(from rawJSON: String) throws -> LiveVoiceByokConfigSnapshot {
        try LiveVoiceV2Wire.decodeByokConfigSnapshot(body: rawJSON, status: 200)
    }

    public static func isValidModelIdentifier(_ raw: String) -> Bool {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty { return true }
        return LiveVoiceV2Wire.isSafeModelIdentifier(trimmed)
    }
}

/// Service boundary for Live Voice BYOK operations in Settings > Microphone.
@MainActor
public protocol SettingsLiveVoiceByokServing: AnyObject {
    func fetchProviders(environmentID: String) async throws -> LiveVoiceByokConfigSnapshot
    func saveProviderKey(environmentID: String, provider: LiveVoiceByokProvider, apiKey: String) async throws -> LiveVoiceByokConfigSnapshot
    func removeProviderKey(environmentID: String, provider: LiveVoiceByokProvider) async throws -> LiveVoiceByokConfigSnapshot
    func updateSettings(environmentID: String, settings: LiveVoiceSettings) async throws -> LiveVoiceByokConfigSnapshot
    func fetchProviderVoices(environmentID: String, provider: LiveVoiceByokProvider) async throws -> [LiveVoiceVoiceOption]
}
