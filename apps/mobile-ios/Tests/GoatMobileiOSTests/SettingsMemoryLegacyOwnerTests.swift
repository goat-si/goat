import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy owner policy")
struct SettingsMemoryLegacyOwnerTests {
    @Test func pendingEnrollmentWithoutRemovalIsRejected() {
        let json = #"{"version":3,"revocationPropagation":"acknowledged","policy":{"allowedRequesterEnvironmentIds":[],"ownerPolicyEpoch":3,"removals":[],"enrollments":[{"memorySpaceId":"00000000-0000-4000-8000-000000000001","ownerEnvironmentId":"e","requesterEnvironmentId":"r","ownerPolicyEpoch":3,"state":"pending","removalEpoch":2}]}}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryOwnerPolicyView.self, from: Data(json.utf8)) }
    }

    @Test func ownerPolicyRequiresSettingsWrite() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        try client.setPreviewLegacyMemoryAccess(environmentID: environment,
            snapshot: .init(authenticated: true, permissions: ["memory:read"], proxiedByHub: false, isGoat2Pen: false))
        do {
            _ = try await client.loadLegacyMemoryOwnerPolicy(environmentID: environment)
            Issue.record("Owner policy must require settings:write")
        } catch let error as GoatCoreLegacyMemoryAuthorizationError { #expect(error.requiredPermission == "settings:write") }
    }
}
