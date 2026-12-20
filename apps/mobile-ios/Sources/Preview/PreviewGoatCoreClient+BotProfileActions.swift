import Foundation

// Preview-only fixtures for SettingsGoatBotRouteScreen.tsx:480-573 and useMobileBotAvatarActions.ts:180-244.
extension PreviewGoatCoreClient {
    public func resetSettingsBotMemory(environmentID: String, botID: String) async throws {
        try checkForcedError()
        try lock.withLock {
            guard previewBotProfiles.contains(where: { $0.id == botID && !$0.archived }) else {
                throw GoatCoreError.rpcFailure(message: "Preview bot not found")
            }
            previewBotMemory[botID] = []
        }
    }
    public func resetSettingsBotSession(environmentID: String, threadID: String) async throws {
        try checkForcedError()
        try lock.withLock {
            guard previewBotProfiles.contains(where: { $0.sessionThreadID == threadID && !$0.archived }) else {
                throw GoatCoreError.rpcFailure(message: "Preview session not found")
            }
            previewBotSessionContexts[threadID] = []
        }
    }
    public func generateSettingsBotAvatar(environmentID: String, prompt: String, model: String?) async throws -> SettingsBotAvatarCandidate {
        try checkForcedError()
        guard !prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              let url = Bundle.module.url(forResource: "PreviewFile", withExtension: "png") else {
            throw GoatCoreError.rpcFailure(message: "Preview image unavailable")
        }
        let data = try Data(contentsOf: url)
        lock.withLock { previewBotAvatarCandidate = data }
        return .init(mediaID: "preview-candidate", previewURL: "/preview/candidate")
    }
    public func adoptSettingsBotAvatar(environmentID: String, mediaID: String) async throws -> String {
        try checkForcedError()
        return try lock.withLock {
            guard mediaID == "preview-candidate", let data = previewBotAvatarCandidate else {
                throw GoatCoreError.rpcFailure(message: "Preview candidate not found")
            }
            previewBotAvatarData = data
            previewBotAvatarCandidate = nil
            return "/preview/avatar"
        }
    }
}
