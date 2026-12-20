import Foundation

// packages/contracts/src/memory.ts:1636-1646; SettingsMemoryRouteScreen.tsx:2030-2043.
public struct GoatCoreLegacyMemoryReportResetInput: Codable, Equatable, Sendable {
    public let memorySpaceId: String
    public let environmentId: String
    public let reportIds: [String]

    public init(memorySpaceId: String, environmentId: String, reportIds: [String]) {
        self.memorySpaceId = memorySpaceId
        self.environmentId = environmentId
        self.reportIds = reportIds
    }
}

public struct GoatCoreLegacyMemoryReportResetResult: Codable, Equatable, Sendable {
    public let resetCount: Int
    public let unchangedCount: Int

    public init(resetCount: Int, unchangedCount: Int) {
        self.resetCount = resetCount
        self.unchangedCount = unchangedCount
    }
}
