import Foundation

// packages/contracts/src/memory.ts:1699-1707; apps/mobile/src/features/settings/SettingsMemoryRouteScreen.tsx:1730-1775.
public struct GoatCoreLegacyMemoryRevertInput: Codable, Equatable, Sendable {
    public let memorySpaceId: String
    public let operationId: String
    public let memoryId: String
    public let resolutionId: String
    public let restoredRevisionId: String
    public let expectedHeads: [String]
    public init(memorySpaceId: String, operationId: String, memoryId: String, resolutionId: String,
                restoredRevisionId: String, expectedHeads: [String]) {
        self.memorySpaceId = memorySpaceId; self.operationId = operationId; self.memoryId = memoryId
        self.resolutionId = resolutionId; self.restoredRevisionId = restoredRevisionId; self.expectedHeads = expectedHeads
    }
    private enum CodingKeys: String, CodingKey { case memorySpaceId, operationId, memoryId, resolutionId, restoredRevisionId, expectedHeads }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        memorySpaceId = try container.decode(String.self, forKey: .memorySpaceId)
        operationId = try container.decode(String.self, forKey: .operationId)
        memoryId = try container.decode(String.self, forKey: .memoryId)
        resolutionId = try container.decode(String.self, forKey: .resolutionId)
        restoredRevisionId = try container.decode(String.self, forKey: .restoredRevisionId)
        expectedHeads = try container.decode([String].self, forKey: .expectedHeads)
        guard expectedHeads.count == 1 else {
            throw DecodingError.dataCorruptedError(forKey: .expectedHeads, in: container, debugDescription: "Revert requires one expected head")
        }
    }
    public func encode(to encoder: any Encoder) throws {
        guard expectedHeads.count == 1 else {
            throw EncodingError.invalidValue(expectedHeads.count, .init(codingPath: encoder.codingPath, debugDescription: "Revert requires one expected head"))
        }
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(memorySpaceId, forKey: .memorySpaceId); try container.encode(operationId, forKey: .operationId)
        try container.encode(memoryId, forKey: .memoryId); try container.encode(resolutionId, forKey: .resolutionId)
        try container.encode(restoredRevisionId, forKey: .restoredRevisionId); try container.encode(expectedHeads, forKey: .expectedHeads)
    }
}
