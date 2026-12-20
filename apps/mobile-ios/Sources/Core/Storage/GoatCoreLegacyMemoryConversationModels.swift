import Foundation

// apps/mobile/src/features/settings/MemoryGenerationSettings.tsx:36-109.
public struct GoatCoreLegacyMemoryConversationSettings: Codable, Equatable, Sendable {
    public let conversationMemoryEnabled: Bool
    public let memoryEnabled: Bool
    public let enableAgentMemoryAccess: Bool
    public let supportsConversationMemoryControl: Bool
    /// The host's resolved configured selection, absent when the partial config cannot supply it.
    public let configuredModelSelection: GoatCoreLegacyMemoryModelSelection?
    public init(conversationMemoryEnabled: Bool, memoryEnabled: Bool, enableAgentMemoryAccess: Bool,
                supportsConversationMemoryControl: Bool, configuredModelSelection: GoatCoreLegacyMemoryModelSelection? = nil) {
        self.conversationMemoryEnabled = conversationMemoryEnabled; self.memoryEnabled = memoryEnabled
        self.enableAgentMemoryAccess = enableAgentMemoryAccess; self.supportsConversationMemoryControl = supportsConversationMemoryControl
        self.configuredModelSelection = configuredModelSelection
    }
}
public struct GoatCoreLegacyMemoryConversationPatch: Codable, Equatable, Sendable {
    public let conversationMemoryEnabled: Bool?
    public let memoryEnabled: Bool?
    public let enableAgentMemoryAccess: Bool?
    public init(conversationMemoryEnabled: Bool? = nil, memoryEnabled: Bool? = nil, enableAgentMemoryAccess: Bool? = nil) {
        self.conversationMemoryEnabled = conversationMemoryEnabled; self.memoryEnabled = memoryEnabled; self.enableAgentMemoryAccess = enableAgentMemoryAccess
    }
    private enum CodingKeys: String, CodingKey { case conversationMemoryEnabled, memoryEnabled, enableAgentMemoryAccess }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        if container.contains(.conversationMemoryEnabled) { conversationMemoryEnabled = try container.decode(Bool.self, forKey: .conversationMemoryEnabled) }
        else { conversationMemoryEnabled = nil }
        if container.contains(.memoryEnabled) { memoryEnabled = try container.decode(Bool.self, forKey: .memoryEnabled) }
        else { memoryEnabled = nil }
        if container.contains(.enableAgentMemoryAccess) { enableAgentMemoryAccess = try container.decode(Bool.self, forKey: .enableAgentMemoryAccess) }
        else { enableAgentMemoryAccess = nil }
    }
    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encodeIfPresent(conversationMemoryEnabled, forKey: .conversationMemoryEnabled)
        try container.encodeIfPresent(memoryEnabled, forKey: .memoryEnabled)
        try container.encodeIfPresent(enableAgentMemoryAccess, forKey: .enableAgentMemoryAccess)
    }
}
