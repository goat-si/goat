import Testing
@testable import GoatMobileiOSCore

@Suite struct UsageTotalsDetailTests {
    @Test func processedTokenDetailsFollowTheSourceAndPeriod() {
        #expect(usageProcessedTokensDetail(tokens: 120, sessions: 1, activeCount: 2, isSnapshot: true, periodOnly: false, isPast24Hours: false) == "Across 1 thread")
        #expect(usageProcessedTokensDetail(tokens: 120, sessions: 3, activeCount: 2, isSnapshot: true, periodOnly: false, isPast24Hours: false) == "Across 3 threads")
        #expect(usageProcessedTokensDetail(tokens: 120, sessions: 3, activeCount: 2, isSnapshot: false, periodOnly: true, isPast24Hours: false) == nil)
        #expect(usageProcessedTokensDetail(tokens: 120, sessions: 3, activeCount: 2, isSnapshot: false, periodOnly: false, isPast24Hours: true) == "60 per active hour")
    }
}
