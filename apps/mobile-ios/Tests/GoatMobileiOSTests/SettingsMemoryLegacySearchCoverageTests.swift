import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory Preview index coverage")
struct SettingsMemoryLegacySearchCoverageTests {
    @Test func searchAndStatusReportTheSameIndexedRecords() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let space = "00000000-0000-4000-8000-000000000001"
        let page = try await client.searchLegacyMemory(environmentID: environment,
            input: .init(memorySpaceId: space, limit: 20, query: "Synthetic"))
        let coverage = try #require(page.indexCoverage)
        #expect(coverage.status == "available" && coverage.eligibleItems == 1 && coverage.indexedItems == 1 && coverage.unindexedItems == 0)
        #expect(coverage.projectionWatermark == page.projectionWatermark)
        let status = try await client.loadLegacyMemorySyncStatus(environmentID: environment, input: .init())
        #expect(status.processing.indexCoverage == coverage)
    }
}
