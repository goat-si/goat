import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy owner policy")
struct SettingsMemoryLegacyOwnerTests {
    @Test func pendingEnrollmentWithoutRemovalIsRejected() {
        let json = #"{"version":3,"revocationPropagation":"acknowledged","policy":{"allowedRequesterEnvironmentIds":[],"ownerPolicyEpoch":3,"removals":[],"enrollments":[{"memorySpaceId":"00000000-0000-4000-8000-000000000001","ownerEnvironmentId":"e","requesterEnvironmentId":"r","ownerPolicyEpoch":3,"state":"pending","removalEpoch":2}]}}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryOwnerPolicyView.self, from: Data(json.utf8)) }
    }
    @Test func previewPolicyPreservesPendingReenrollmentAndFencesStaleUpdates() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let initial = try await client.loadLegacyMemoryOwnerPolicy(environmentID: environment)
        #expect(initial.version == 3 && initial.revocationPropagation == "pending")
        let desired = SettingsMemoryOwnerSelection.toggle(active: initial.policy.allowedRequesterEnvironmentIds,
            pending: initial.policy.enrollments.filter { $0.state == "pending" }.map(\.requesterEnvironmentId), id: "new-requester")
        let update = GoatCoreLegacyMemoryOwnerPolicyUpdateInput(requestId: "00000000-0000-4000-8000-000000000010",
            expectedVersion: initial.version, allowedRequesterEnvironmentIds: desired)
        let changed = try await client.updateLegacyMemoryOwnerPolicy(environmentID: environment, input: update)
        #expect(changed.version == 4)
        #expect(changed.policy.allowedRequesterEnvironmentIds == ["active-requester", "new-requester"])
        #expect(changed.policy.enrollments.contains { $0.requesterEnvironmentId == "pending-requester" && $0.state == "pending" })
        #expect(changed.policy.removals.contains { $0.requesterEnvironmentId == "pending-requester" && $0.state == "pending" })
        do {
            _ = try await client.updateLegacyMemoryOwnerPolicy(environmentID: environment, input: update)
            Issue.record("A stale owner-policy version must fail")
        } catch let error as GoatCoreLegacyMemoryError { #expect(error.code == .revisionChanged) }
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
