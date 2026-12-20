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

    private enum CodingKeys: String, CodingKey { case memoryEnabled, episodicRetention, dreamEnabled, dreamRequireL1Approval, dreamAuthorizedProviders }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        memoryEnabled = try container.decode(Bool.self, forKey: .memoryEnabled)
        episodicRetention = try container.decode(String.self, forKey: .episodicRetention)
        dreamEnabled = try container.decode(Bool.self, forKey: .dreamEnabled)
        dreamRequireL1Approval = try container.decode(Bool.self, forKey: .dreamRequireL1Approval)
        dreamAuthorizedProviders = try container.decode([String].self, forKey: .dreamAuthorizedProviders)
        guard ["never", "30d", "90d"].contains(episodicRetention) else {
            throw DecodingError.dataCorruptedError(forKey: .episodicRetention, in: container, debugDescription: "Invalid memory retention")
        }
    }
    public func encode(to encoder: any Encoder) throws {
        guard ["never", "30d", "90d"].contains(episodicRetention) else {
            throw EncodingError.invalidValue(episodicRetention, .init(codingPath: encoder.codingPath, debugDescription: "Invalid memory retention"))
        }
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(memoryEnabled, forKey: .memoryEnabled); try container.encode(episodicRetention, forKey: .episodicRetention)
        try container.encode(dreamEnabled, forKey: .dreamEnabled); try container.encode(dreamRequireL1Approval, forKey: .dreamRequireL1Approval)
        try container.encode(dreamAuthorizedProviders, forKey: .dreamAuthorizedProviders)
    }
}

public struct GoatCoreMemorySettingsState: Codable, Equatable, Sendable {
    public let state: String
    public let settings: GoatCoreMemorySettings

    public init(state: String, settings: GoatCoreMemorySettings) {
        self.state = state
        self.settings = settings
    }

    private enum CodingKeys: String, CodingKey { case state, settings }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        state = try container.decode(String.self, forKey: .state)
        settings = try container.decode(GoatCoreMemorySettings.self, forKey: .settings)
        guard ["writable", "no_permission", "outdated"].contains(state) else {
            throw DecodingError.dataCorruptedError(forKey: .state, in: container, debugDescription: "Invalid memory settings access")
        }
    }
    public func encode(to encoder: any Encoder) throws {
        guard ["writable", "no_permission", "outdated"].contains(state) else {
            throw EncodingError.invalidValue(state, .init(codingPath: encoder.codingPath, debugDescription: "Invalid memory settings access"))
        }
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(state, forKey: .state); try container.encode(settings, forKey: .settings)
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

    private enum CodingKeys: String, CodingKey {
        case memoryEnabled, memoryEpisodicRetention, memoryDreamEnabled, memoryDreamRequireL1Approval, memoryDreamAuthorizedProviders
    }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        if container.contains(.memoryEnabled) { memoryEnabled = try container.decode(Bool.self, forKey: .memoryEnabled) } else { memoryEnabled = nil }
        if container.contains(.memoryEpisodicRetention) { memoryEpisodicRetention = try container.decode(String.self, forKey: .memoryEpisodicRetention) } else { memoryEpisodicRetention = nil }
        if container.contains(.memoryDreamEnabled) { memoryDreamEnabled = try container.decode(Bool.self, forKey: .memoryDreamEnabled) } else { memoryDreamEnabled = nil }
        if container.contains(.memoryDreamRequireL1Approval) { memoryDreamRequireL1Approval = try container.decode(Bool.self, forKey: .memoryDreamRequireL1Approval) } else { memoryDreamRequireL1Approval = nil }
        if container.contains(.memoryDreamAuthorizedProviders) { memoryDreamAuthorizedProviders = try container.decode([String].self, forKey: .memoryDreamAuthorizedProviders) } else { memoryDreamAuthorizedProviders = nil }
        if let retention = memoryEpisodicRetention, !["never", "30d", "90d"].contains(retention) {
            throw DecodingError.dataCorruptedError(forKey: .memoryEpisodicRetention, in: container, debugDescription: "Invalid memory retention")
        }
    }
    public func encode(to encoder: any Encoder) throws {
        if let retention = memoryEpisodicRetention, !["never", "30d", "90d"].contains(retention) {
            throw EncodingError.invalidValue(retention, .init(codingPath: encoder.codingPath, debugDescription: "Invalid memory retention"))
        }
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encodeIfPresent(memoryEnabled, forKey: .memoryEnabled)
        try container.encodeIfPresent(memoryEpisodicRetention, forKey: .memoryEpisodicRetention)
        try container.encodeIfPresent(memoryDreamEnabled, forKey: .memoryDreamEnabled)
        try container.encodeIfPresent(memoryDreamRequireL1Approval, forKey: .memoryDreamRequireL1Approval)
        try container.encodeIfPresent(memoryDreamAuthorizedProviders, forKey: .memoryDreamAuthorizedProviders)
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
