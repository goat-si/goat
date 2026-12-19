import Foundation

// RN packages/client-runtime/src/goat2/memoryMethods.ts:82-110.
public struct GoatCoreMemorySettings: Codable, Equatable, Sendable {
    public let memoryEnabled: Bool
    public let episodicRetention: String
    public let dreamEnabled: Bool
    public let dreamRequireL1Approval: Bool
    public let dreamAuthorizedProviders: [String]

    public init(memoryEnabled: Bool, episodicRetention: String, dreamEnabled: Bool,
                dreamRequireL1Approval: Bool, dreamAuthorizedProviders: [String]) {
        self.memoryEnabled = memoryEnabled
        self.episodicRetention = episodicRetention
        self.dreamEnabled = dreamEnabled
        self.dreamRequireL1Approval = dreamRequireL1Approval
        self.dreamAuthorizedProviders = dreamAuthorizedProviders
    }
}

public struct GoatCoreMemorySettingsState: Codable, Equatable, Sendable {
    public let state: String
    public let settings: GoatCoreMemorySettings

    public init(state: String, settings: GoatCoreMemorySettings) {
        self.state = state
        self.settings = settings
    }
}

public struct GoatCoreMemorySettingsPatch: Codable, Equatable, Sendable {
    public let memoryEnabled: Bool?
    public let memoryEpisodicRetention: String?
    public let memoryDreamEnabled: Bool?
    public let memoryDreamRequireL1Approval: Bool?
    public let memoryDreamAuthorizedProviders: [String]?

    public init(memoryEnabled: Bool? = nil, memoryEpisodicRetention: String? = nil,
                memoryDreamEnabled: Bool? = nil, memoryDreamRequireL1Approval: Bool? = nil,
                memoryDreamAuthorizedProviders: [String]? = nil) {
        self.memoryEnabled = memoryEnabled
        self.memoryEpisodicRetention = memoryEpisodicRetention
        self.memoryDreamEnabled = memoryDreamEnabled
        self.memoryDreamRequireL1Approval = memoryDreamRequireL1Approval
        self.memoryDreamAuthorizedProviders = memoryDreamAuthorizedProviders
    }
}

public struct GoatCoreMemoryDreamProvider: Codable, Equatable, Sendable {
    public let instanceId: String
    public let name: String
    public let canAuthorize: Bool

    public init(instanceId: String, name: String, canAuthorize: Bool) {
        self.instanceId = instanceId
        self.name = name
        self.canAuthorize = canAuthorize
    }
}
