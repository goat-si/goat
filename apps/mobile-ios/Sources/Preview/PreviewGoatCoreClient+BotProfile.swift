import Foundation

extension PreviewGoatCoreClient {
    public func loadBotProfileSettings(environmentID: String) async throws -> SettingsBotProfileSnapshot {
        try checkForcedError()
        return lock.withLock {
            .init(environmentID: environmentID, connected: true, writable: true, supportsProfileEditing: true, canManage: true,
                  supportsMemoryIsolation: true, supportsAvatarUpload: true, supportsColor: true, supportsInstructions: true, supportsTools: true, imageModels: ["preview::image"], bots: previewBotProfiles)
        }
    }
    public func renameBotProfile(environmentID: String, botID: String, name: String) async throws {
        try checkForcedError()
        try lock.withLock {
            guard let index = previewBotProfiles.firstIndex(where: { $0.id == botID }) else {
                throw GoatCoreError.coreBindingNotAttached(operation: "preview bot not found")
            }
            let bot = previewBotProfiles[index]
            previewBotProfiles[index] = .init(id: bot.id, name: name, isMain: bot.isMain, archived: bot.archived, sessionThreadID: bot.sessionThreadID, excludeSharedMemory: bot.excludeSharedMemory, avatarImageURL: bot.avatarImageURL, color: bot.color, purpose: bot.purpose, runtimeMode: bot.runtimeMode, finalConfirm: bot.finalConfirm, instructions: bot.instructions, avatar: bot.avatar, avatarCrop: bot.avatarCrop, tools: bot.tools)
        }
    }
    public func setBotProfileArchived(environmentID: String, botID: String, archived: Bool) async throws {
        try checkForcedError()
        try lock.withLock {
            guard let index = previewBotProfiles.firstIndex(where: { $0.id == botID && !$0.isMain }) else {
                throw GoatCoreError.coreBindingNotAttached(operation: "preview member bot not found")
            }
            let bot = previewBotProfiles[index]
            previewBotProfiles[index] = .init(id: bot.id, name: bot.name, isMain: false, archived: archived, sessionThreadID: bot.sessionThreadID, excludeSharedMemory: bot.excludeSharedMemory, avatarImageURL: bot.avatarImageURL, color: bot.color, purpose: bot.purpose, runtimeMode: bot.runtimeMode, finalConfirm: bot.finalConfirm, instructions: bot.instructions, avatar: bot.avatar, avatarCrop: bot.avatarCrop, tools: bot.tools)
        }
    }
    public func setSettingsBotMemoryIsolation(environmentID: String, botID: String, excluded: Bool) async throws {
        try checkForcedError()
        try lock.withLock {
            guard let index = previewBotProfiles.firstIndex(where: { $0.id == botID && !$0.archived }) else {
                throw GoatCoreError.coreBindingNotAttached(operation: "preview bot not found")
            }
            let bot = previewBotProfiles[index]
            previewBotProfiles[index] = .init(id: bot.id, name: bot.name, isMain: bot.isMain,
                archived: bot.archived, sessionThreadID: bot.sessionThreadID, excludeSharedMemory: excluded, avatarImageURL: bot.avatarImageURL, color: bot.color, purpose: bot.purpose, runtimeMode: bot.runtimeMode, finalConfirm: bot.finalConfirm, instructions: bot.instructions, avatar: bot.avatar, avatarCrop: bot.avatarCrop, tools: bot.tools)
        }
    }
    public func uploadSettingsBotAvatar(environmentID: String, data: Data, mimeType: String) async throws -> String {
        try checkForcedError()
        return lock.withLock { previewBotAvatarData = data; return "/preview/avatar" }
    }
    public func updateSettingsBotProfile(environmentID: String, botID: String, name: String, avatarImageURL: String) async throws {
        try checkForcedError()
        try lock.withLock {
            guard let index = previewBotProfiles.firstIndex(where: { $0.id == botID }) else {
                throw GoatCoreError.coreBindingNotAttached(operation: "preview bot not found")
            }
            let bot = previewBotProfiles[index]
            previewBotProfiles[index] = .init(id: bot.id, name: name, isMain: bot.isMain, archived: bot.archived,
                sessionThreadID: bot.sessionThreadID, excludeSharedMemory: bot.excludeSharedMemory, avatarImageURL: avatarImageURL, color: bot.color, purpose: bot.purpose, runtimeMode: bot.runtimeMode, finalConfirm: bot.finalConfirm, instructions: bot.instructions, avatar: bot.avatar, avatarCrop: bot.avatarCrop, tools: bot.tools)
        }
    }
    public func saveSettingsBotProfile(environmentID: String, botID: String, update: SettingsBotProfileUpdate) async throws {
        try checkForcedError()
        try lock.withLock {
            guard let index = previewBotProfiles.firstIndex(where: { $0.id == botID }) else {
                throw GoatCoreError.coreBindingNotAttached(operation: "preview bot not found")
            }
            let bot = previewBotProfiles[index]
            previewBotProfiles[index] = .init(id: bot.id, name: update.name ?? bot.name, isMain: bot.isMain, archived: bot.archived,
                sessionThreadID: bot.sessionThreadID, excludeSharedMemory: bot.excludeSharedMemory,
                avatarImageURL: update.avatarImageChanged ? update.avatarImageURL : bot.avatarImageURL, color: update.colorChanged ? update.color : bot.color,
                purpose: update.purpose ?? bot.purpose, runtimeMode: update.runtimeMode ?? bot.runtimeMode,
                finalConfirm: update.finalConfirm ?? bot.finalConfirm, instructions: update.instructions ?? bot.instructions,
                avatar: update.avatar ?? bot.avatar, avatarCrop: update.avatarCrop ?? bot.avatarCrop, tools: bot.tools)
        }
    }
    public func loadSettingsBotAvatar(environmentID: String, path: String) async throws -> Data {
        try checkForcedError()
        return try lock.withLock {
            let data = path == "/preview/avatar" ? previewBotAvatarData : path == "/preview/candidate" ? previewBotAvatarCandidate : nil
            guard let data else {
                throw GoatCoreError.coreBindingNotAttached(operation: "preview avatar not found")
            }
            return data
        }
    }

    public func loadSettingsBotModels(environmentID: String) async throws -> SettingsBotModelsSnapshot {
        try checkForcedError()
        return lock.withLock {
            .init(environmentID: environmentID, botID: "main", connected: true, writable: true,
                  selected: previewBotSelectedModel, choices: [previewBotSelectedModel],
                  backupsSupported: true, fallbacks: previewBotFallbacks,
                  sessionRouting: previewBotSessionRouting, autoPlacement: previewBotAutoPlacement, settingsWritable: true)
        }
    }
    public func setSettingsBotModel(environmentID: String, botID: String, selection: SettingsBotModelChoice) async throws {
        try checkForcedError()
        lock.withLock { previewBotSelectedModel = selection }
    }
    public func setSettingsBotFallbacks(environmentID: String, botID: String, fallbacks: [SettingsBotFallback]) async throws {
        try checkForcedError()
        lock.withLock { previewBotFallbacks = fallbacks }
    }
    public func setSettingsBotRouting(environmentID: String, update: SettingsBotRoutingUpdate) async throws {
        try checkForcedError()
        lock.withLock {
            switch update {
            case .sessionRouting(let value): previewBotSessionRouting = value
            case .autoPlacement(let value): previewBotAutoPlacement = value
            }
        }
    }
}
