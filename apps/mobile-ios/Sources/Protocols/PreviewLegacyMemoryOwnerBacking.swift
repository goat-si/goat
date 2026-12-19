import Foundation

// Transition follows GOAT 1 apps/server/src/serverSettings.ts:468-539 at 916b5ccc.
final class PreviewLegacyMemoryOwnerBacking: @unchecked Sendable {
    private let lock = NSLock()
    private let environment = "synthetic-selected-tunnel"
    private let space = "00000000-0000-4000-8000-000000000001"
    private var version = 3
    private var policy: GoatCoreLegacyMemoryOwnerPolicy

    init() {
        let space = "00000000-0000-4000-8000-000000000001"
        let owner = "synthetic-selected-tunnel"
        policy = .init(allowedRequesterEnvironmentIds: ["active-requester"], ownerPolicyEpoch: 3,
            removals: [.init(memorySpaceId: space, ownerEnvironmentId: owner, requesterEnvironmentId: "pending-requester", removalEpoch: 2, state: "pending")],
            enrollments: [.init(memorySpaceId: space, ownerEnvironmentId: owner, requesterEnvironmentId: "active-requester", ownerPolicyEpoch: 1, state: "active"),
                          .init(memorySpaceId: space, ownerEnvironmentId: owner, requesterEnvironmentId: "pending-requester", ownerPolicyEpoch: 3, state: "pending", removalEpoch: 2)])
    }
    private func view() -> GoatCoreLegacyMemoryOwnerPolicyView {
        .init(policy: policy, version: version, revocationPropagation: policy.removals.contains { $0.state == "pending" } ? "pending" : "acknowledged")
    }
    func get(environmentID: String) throws -> GoatCoreLegacyMemoryOwnerPolicyView {
        try lock.withLock {
            guard environmentID == environment else { throw GoatCoreLegacyMemoryError(code: .unavailable) }
            return view()
        }
    }
    func update(environmentID: String, input: GoatCoreLegacyMemoryOwnerPolicyUpdateInput) throws -> GoatCoreLegacyMemoryOwnerPolicyView {
        try lock.withLock {
            guard environmentID == environment else { throw GoatCoreLegacyMemoryError(code: .unavailable) }
            guard input.expectedVersion == version else { throw GoatCoreLegacyMemoryError(code: .revisionChanged) }
            guard input.allowedRequesterEnvironmentIds.count <= 128,
                  Set(input.allowedRequesterEnvironmentIds).count == input.allowedRequesterEnvironmentIds.count,
                  input.allowedRequesterEnvironmentIds.allSatisfy({ !$0.isEmpty }), UUID(uuidString: input.requestId) != nil else {
                throw GoatCoreError.rpcFailure(message: "Invalid owner policy update")
            }
            let wanted = Set(input.allowedRequesterEnvironmentIds)
            var epoch = policy.ownerPolicyEpoch
            for removal in policy.removals where removal.state == "acknowledged" { epoch = max(epoch, removal.ack?.revokedThroughEpoch ?? epoch) }
            var removals = policy.removals.filter { $0.state == "pending" }
            var enrollments: [GoatCoreLegacyMemoryOwnerEnrollment] = []
            for enrollment in policy.enrollments {
                if wanted.contains(enrollment.requesterEnvironmentId) && enrollment.memorySpaceId == space && enrollment.ownerEnvironmentId == environment {
                    enrollments.append(enrollment)
                } else if enrollment.state == "active" {
                    epoch += 1
                    let removal = GoatCoreLegacyMemoryOwnerRemoval(memorySpaceId: enrollment.memorySpaceId, ownerEnvironmentId: enrollment.ownerEnvironmentId,
                        requesterEnvironmentId: enrollment.requesterEnvironmentId, removalEpoch: epoch, state: "pending")
                    removals.removeAll { $0.pair == removal.pair }
                    removals.append(removal)
                }
            }
            var enrolling = false
            for id in input.allowedRequesterEnvironmentIds where !enrollments.contains(where: { $0.requesterEnvironmentId == id }) {
                enrolling = true
                epoch += 1
                let removal = removals.first { $0.memorySpaceId == space && $0.ownerEnvironmentId == environment && $0.requesterEnvironmentId == id }
                enrollments.append(.init(memorySpaceId: space, ownerEnvironmentId: environment, requesterEnvironmentId: id, ownerPolicyEpoch: epoch,
                    state: removal == nil ? "active" : "pending", removalEpoch: removal?.removalEpoch))
            }
            let reserved = Set(removals.map(\.pair) + enrollments.map(\.pair)).count
            if enrolling && reserved > 128 {
                throw GoatCoreLegacyMemoryError(code: .capacityExceeded,
                    capacity: .init(code: "capacity_exceeded", dimension: "members", current: reserved, limit: 128, reclaimable: 0))
            }
            let next = GoatCoreLegacyMemoryOwnerPolicy(allowedRequesterEnvironmentIds: enrollments.filter { $0.state == "active" }.map(\.requesterEnvironmentId),
                ownerPolicyEpoch: epoch, removals: removals, enrollments: enrollments)
            guard next.valid else { throw GoatCoreError.rpcFailure(message: "Invalid Preview owner policy") }
            policy = next
            version += 1
            let result = view()
            return result
        }
    }
}
