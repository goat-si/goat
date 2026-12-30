import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy sync status")
struct SettingsMemoryLegacyStatusTests {
    @Test func optInsAreOmittedUnlessEnabled() throws {
        let plain = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(GoatCoreLegacyMemorySyncStatusInput())) as? [String: Any])
        #expect(plain.isEmpty)
        let invalid = Data(#"{"includeGenerationHold":false}"#.utf8)
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemorySyncStatusInput.self, from: invalid) }
    }

    /// The host names one condition in two places: a status field and a storage warning.
    @Test(arguments: ["capacity_exceeded", "index_unavailable", "fts_braked", "report_backlog"])
    func statusRowsNameEachConditionOnce(warning: String) throws {
        func rows(warnings: [String]) throws -> [String] {
            let base = try JSONEncoder().encode(PreviewLegacyMemoryStatusFixture.make(pendingSync: 0, includeRetainedLocalSpaceId: false))
            let status = try #require(JSONSerialization.jsonObject(with: base, options: .mutableContainers) as? NSMutableDictionary)
            status.setValue("2026-12-30T00:00:00Z", forKeyPath: "storage.measuredAtUtc")
            status.setValue(warnings, forKeyPath: "storage.warnings")
            status.setValue([["dimension": "memory", "current": 1, "limit": 1, "reclaimable": 0, "reserved": 0, "warning": "full", "blockedReasons": []]],
                            forKeyPath: "storage.quotas")
            status.setValue("unavailable", forKeyPath: "processing.indexCoverage.status")
            status.setValue("braked", forKeyPath: "storage.ftsAdmission.state")
            status.setValue(2, forKeyPath: "processing.reportBacklog")
            let decoded = try JSONDecoder().decode(GoatCoreLegacyMemorySyncStatus.self, from: JSONSerialization.data(withJSONObject: status))
            return SettingsMemoryLegacyPresentation.statusRows(for: decoded)
        }
        let plain = try rows(warnings: []), warned = try rows(warnings: [warning])
        #expect(warned.count == plain.count)
        #expect(Set(warned) == Set(plain))
        #expect(warned.prefix(3) == plain.prefix(3))
    }
}
