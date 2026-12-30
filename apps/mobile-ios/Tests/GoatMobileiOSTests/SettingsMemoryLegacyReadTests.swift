import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy read")
struct SettingsMemoryLegacyReadTests {
    @Test func rejectsForgottenItemsThatContainBodies() {
        let json = #"{"memorySpaceId":"s","memoryId":"m","pendingSync":false,"localAvailability":{"exposure":"forgotten","reasons":[],"deferred":[],"cleanupPending":false},"status":"forgotten","payload":{"text":"must not survive","evidence":[],"derivedFromMemoryRevisions":[]},"tombstone":{"memorySpaceId":"s","memoryId":"m","deleteOperationId":"o","deletingEnvironmentId":"e","deletedAtUtc":"2000-01-01T00:00:00Z","suppressedSourceKeys":[],"suppressedContent":[],"sourceExclusions":[]}}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryItem.self, from: Data(json.utf8)) }
    }
}
