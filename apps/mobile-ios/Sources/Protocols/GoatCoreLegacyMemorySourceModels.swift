import Foundation

// packages/contracts/src/memory.ts:1472-1482,1708-1715.
public struct GoatCoreLegacyMemoryReadSourceInput: Codable, Equatable, Sendable {
    public let memorySpaceId: String
    public let memoryId: String
    public let limit: Int
    public let cursor: String?
    public let sourceThread: GoatCoreLegacyMemoryThreadRef
    public let messageIds: [String]
    public init(memorySpaceId: String, memoryId: String, limit: Int, cursor: String? = nil,
                sourceThread: GoatCoreLegacyMemoryThreadRef, messageIds: [String]) {
        self.memorySpaceId = memorySpaceId; self.memoryId = memoryId; self.limit = limit; self.cursor = cursor
        self.sourceThread = sourceThread; self.messageIds = messageIds
    }
}
public struct GoatCoreLegacyMemorySourceMessage: Codable, Equatable, Sendable {
    public let messageId: String
    public let text: String
    public init(messageId: String, text: String) { self.messageId = messageId; self.text = text }
}
public struct GoatCoreLegacyMemorySourcePage: Codable, Equatable, Sendable {
    public let sourceThread: GoatCoreLegacyMemoryThreadRef
    public let watermark: GoatCoreLegacyMemorySourceWatermark
    public let messages: [GoatCoreLegacyMemorySourceMessage]
    public let nextCursor: String?
    public init(sourceThread: GoatCoreLegacyMemoryThreadRef, watermark: GoatCoreLegacyMemorySourceWatermark,
                messages: [GoatCoreLegacyMemorySourceMessage], nextCursor: String?) {
        self.sourceThread = sourceThread; self.watermark = watermark; self.messages = messages; self.nextCursor = nextCursor
    }
    private enum CodingKeys: String, CodingKey { case sourceThread, watermark, messages, nextCursor }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        sourceThread = try container.decode(GoatCoreLegacyMemoryThreadRef.self, forKey: .sourceThread)
        watermark = try container.decode(GoatCoreLegacyMemorySourceWatermark.self, forKey: .watermark)
        messages = try container.decode([GoatCoreLegacyMemorySourceMessage].self, forKey: .messages)
        nextCursor = try container.decode(String?.self, forKey: .nextCursor)
        guard Set(messages.map(\.messageId)).count == messages.count else {
            throw DecodingError.dataCorruptedError(forKey: .messages, in: container, debugDescription: "Duplicate memory source message")
        }
    }
    public func encode(to encoder: any Encoder) throws {
        guard Set(messages.map(\.messageId)).count == messages.count else {
            throw EncodingError.invalidValue(messages, .init(codingPath: encoder.codingPath, debugDescription: "Duplicate memory source message"))
        }
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(sourceThread, forKey: .sourceThread); try container.encode(watermark, forKey: .watermark)
        try container.encode(messages, forKey: .messages); try container.encode(nextCursor, forKey: .nextCursor)
    }
}
