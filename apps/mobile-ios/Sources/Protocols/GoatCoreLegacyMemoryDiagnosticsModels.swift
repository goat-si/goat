import Foundation

// packages/contracts/src/memory.ts:1134-1165; apps/mobile/src/features/settings/MemorySyncDiagnostics.test.tsx:37-55.
public struct GoatCoreLegacyMemoryHubPublication: Codable, Equatable, Sendable {
    public let state: String
    public let code: String?
    public init(state: String, code: String? = nil) { self.state = state; self.code = code }
}
public struct GoatCoreLegacyMemoryHubDiagnostics: Codable, Equatable, Sendable {
    public let version: Int
    public let publication: GoatCoreLegacyMemoryHubPublication
    public let readiness: String
    public let connection: String
    public let recoverableHolds: [String]
    public let permanentHolds: [String]
    public let reconcile: String
    public init(version: Int, publication: GoatCoreLegacyMemoryHubPublication, readiness: String, connection: String,
                recoverableHolds: [String], permanentHolds: [String], reconcile: String) {
        self.version = version; self.publication = publication; self.readiness = readiness; self.connection = connection
        self.recoverableHolds = recoverableHolds; self.permanentHolds = permanentHolds; self.reconcile = reconcile
    }
}
public struct GoatCoreLegacyMemoryHubReconcileInput: Codable, Equatable, Sendable {
    public let memorySpaceId: String
    public let environmentId: String
    public let expectedVersion: Int
    public init(memorySpaceId: String, environmentId: String, expectedVersion: Int) {
        self.memorySpaceId = memorySpaceId; self.environmentId = environmentId; self.expectedVersion = expectedVersion
    }
}
public struct GoatCoreLegacyMemoryHubReconcileResult: Codable, Equatable, Sendable {
    public let version: Int
    public let rearmedClasses: [String]
    public init(version: Int, rearmedClasses: [String]) { self.version = version; self.rearmedClasses = rearmedClasses }
}
