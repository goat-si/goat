import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy errors")
struct SettingsMemoryLegacyErrorTests {
    @Test func wireErrorRequiresKnownCodeAndCapacityDetails() throws {
        let valid = Data(#"{"_tag":"MemoryRpcError","code":"revision_changed"}"#.utf8)
        let error = try JSONDecoder().decode(GoatCoreLegacyMemoryError.self, from: valid)
        #expect(error.code == .revisionChanged)
        let missingCapacity = Data(#"{"_tag":"MemoryRpcError","code":"capacity_exceeded"}"#.utf8)
        let unknown = Data(#"{"_tag":"MemoryRpcError","code":"unknown"}"#.utf8)
        let extra = Data(#"{"_tag":"MemoryRpcError","code":"revision_changed","cause":"private"}"#.utf8)
        let badDimension = Data(#"{"_tag":"MemoryRpcError","code":"capacity_exceeded","capacity":{"code":"capacity_exceeded","dimension":"unknown","current":1,"limit":2,"reclaimable":0}}"#.utf8)
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryError.self, from: missingCapacity) }
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryError.self, from: unknown) }
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryError.self, from: extra) }
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryError.self, from: badDimension) }
    }
}
