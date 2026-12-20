import Foundation

// packages/contracts/src/memory.ts:559-573.
public struct GoatCoreLegacyMemoryMoveInput: Codable, Equatable, Sendable {
    public let memorySpaceId: String
    public let memoryId: String
    public let operationId: String
    public let expectedHeads: [String]
    public let expectedScopeVersion: Int
    public let fromScope: GoatCoreLegacyMemoryScope
    public let toScope: GoatCoreLegacyMemoryScope

    public init(memorySpaceId: String, memoryId: String, operationId: String, expectedHeads: [String],
                expectedScopeVersion: Int, fromScope: GoatCoreLegacyMemoryScope, toScope: GoatCoreLegacyMemoryScope) {
        self.memorySpaceId = memorySpaceId; self.memoryId = memoryId; self.operationId = operationId
        self.expectedHeads = expectedHeads; self.expectedScopeVersion = expectedScopeVersion
        self.fromScope = fromScope; self.toScope = toScope
    }
}

public enum GoatCoreLegacyMemoryMoveRequest: Codable, Equatable, Sendable {
    case move(GoatCoreLegacyMemoryMoveInput)
    case receiptFor(GoatCoreLegacyMemoryMoveInput)

    private enum CodingKeys: String, CodingKey { case receiptFor }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        if container.contains(.receiptFor) {
            self = .receiptFor(try container.decode(GoatCoreLegacyMemoryMoveInput.self, forKey: .receiptFor))
        } else {
            self = .move(try GoatCoreLegacyMemoryMoveInput(from: decoder))
        }
    }
    public func encode(to encoder: any Encoder) throws {
        switch self {
        case .move(let input): try input.encode(to: encoder)
        case .receiptFor(let input):
            var container = encoder.container(keyedBy: CodingKeys.self)
            try container.encode(input, forKey: .receiptFor)
        }
    }
}
