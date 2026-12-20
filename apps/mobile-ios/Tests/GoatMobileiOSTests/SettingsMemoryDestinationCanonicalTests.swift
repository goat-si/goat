import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory destination canonical IDs")
struct SettingsMemoryDestinationCanonicalTests {
    @Test func rejectsNonCanonicalMemoryIDs() {
        let environment = "synthetic-selected-tunnel"
        let cases = ["00000000-0000-0000-0000-000000000000", "00000000-0000-4000-8000-00000000000A", "00000000-0000-9000-8000-000000000001"]
        for value in cases {
            #expect(!SettingsMemoryDestination.isValid(["environmentId": environment, "memorySpaceId": value]))
        }
    }
}
