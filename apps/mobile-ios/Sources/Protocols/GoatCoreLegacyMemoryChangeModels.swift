import Foundation

// packages/contracts/src/memory.ts:2009-2021.
public struct GoatCoreLegacyMemoryChangeSignal: Codable, Equatable, Sendable {
    public let memorySpaceId: String
    public let projectionWatermark: Int
    public let kind: String
    public let memoryId: String?

    public init(memorySpaceId: String, projectionWatermark: Int, kind: String, memoryId: String? = nil) {
        self.memorySpaceId = memorySpaceId; self.projectionWatermark = projectionWatermark
        self.kind = kind; self.memoryId = memoryId
    }
    private enum CodingKeys: String, CodingKey { case memorySpaceId, projectionWatermark, kind, memoryId }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        memorySpaceId = try container.decode(String.self, forKey: .memorySpaceId)
        projectionWatermark = try container.decode(Int.self, forKey: .projectionWatermark)
        kind = try container.decode(String.self, forKey: .kind)
        memoryId = try container.decodeIfPresent(String.self, forKey: .memoryId)
        guard projectionWatermark >= 0,
              (kind == "reset" && !container.contains(.memoryId)) || (["upsert", "forget", "invalidate"].contains(kind) && memoryId != nil) else {
            throw DecodingError.dataCorruptedError(forKey: .kind, in: container, debugDescription: "Invalid memory change")
        }
    }
    public func encode(to encoder: any Encoder) throws {
        guard projectionWatermark >= 0,
              (kind == "reset" && memoryId == nil) || (["upsert", "forget", "invalidate"].contains(kind) && memoryId != nil) else {
            throw EncodingError.invalidValue(kind, .init(codingPath: encoder.codingPath, debugDescription: "Invalid memory change"))
        }
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(memorySpaceId, forKey: .memorySpaceId)
        try container.encode(projectionWatermark, forKey: .projectionWatermark)
        try container.encode(kind, forKey: .kind); try container.encodeIfPresent(memoryId, forKey: .memoryId)
    }
}
