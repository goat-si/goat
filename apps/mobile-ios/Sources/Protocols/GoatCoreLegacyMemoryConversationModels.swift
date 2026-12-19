import Foundation

// apps/mobile/src/features/settings/MemoryGenerationSettings.tsx:36-109.
public struct GoatCoreLegacyMemoryConversationSettings: Codable, Equatable, Sendable {
    public let conversationMemoryEnabled: Bool
    public let memoryEnabled: Bool
    public let enableAgentMemoryAccess: Bool
    public let supportsConversationMemoryControl: Bool
    public init(conversationMemoryEnabled: Bool, memoryEnabled: Bool, enableAgentMemoryAccess: Bool,
                supportsConversationMemoryControl: Bool) {
        self.conversationMemoryEnabled = conversationMemoryEnabled; self.memoryEnabled = memoryEnabled
        self.enableAgentMemoryAccess = enableAgentMemoryAccess; self.supportsConversationMemoryControl = supportsConversationMemoryControl
    }
}
public struct GoatCoreLegacyMemoryConversationPatch: Codable, Equatable, Sendable {
    public let conversationMemoryEnabled: Bool?
    public let memoryEnabled: Bool?
    public let enableAgentMemoryAccess: Bool?
    public init(conversationMemoryEnabled: Bool? = nil, memoryEnabled: Bool? = nil, enableAgentMemoryAccess: Bool? = nil) {
        self.conversationMemoryEnabled = conversationMemoryEnabled; self.memoryEnabled = memoryEnabled; self.enableAgentMemoryAccess = enableAgentMemoryAccess
    }
}
