import Foundation

// apps/mobile/src/features/settings/SettingsMemoryRouteScreen.test.tsx:1508-1545: versioned project binding.
final class PreviewLegacyMemoryProjectBacking: @unchecked Sendable {
    private let lock = NSLock()
    private let environment = "synthetic-selected-tunnel"
    private let space = "00000000-0000-4000-8000-000000000001"
    private var version = 2
    private var projectKey: GoatCoreLegacyMemoryProjectKey? = .repository(groupingKey: "repo-key")
    private let repositoryKey: GoatCoreLegacyMemoryProjectKey? = .repository(groupingKey: "repo-key")
    private var completed: [String: (GoatCoreLegacyMemoryProjectBindingUpdateInput, GoatCoreLegacyMemoryProjectBindingUpdateResult)] = [:]

    private func validate(environmentID: String, spaceID: String, project: GoatCoreLegacyMemoryProjectRef) throws {
        guard environmentID == environment, project.environmentId == environment, spaceID == space,
              project.projectId == "synthetic-project" else {
            throw GoatCoreError.rpcFailure(message: "Unknown Preview project binding")
        }
    }

    func get(environmentID: String, input: GoatCoreLegacyMemoryProjectBindingGetInput) throws -> GoatCoreLegacyMemoryProjectBinding {
        try lock.withLock {
            try validate(environmentID: environmentID, spaceID: input.memorySpaceId, project: input.project)
            return GoatCoreLegacyMemoryProjectBinding(memorySpaceId: space, project: input.project,
                projectKey: projectKey, repositoryKey: repositoryKey, version: version)
        }
    }

    func update(environmentID: String, input: GoatCoreLegacyMemoryProjectBindingUpdateInput) throws -> GoatCoreLegacyMemoryProjectBindingUpdateResult {
        try lock.withLock {
            try validate(environmentID: environmentID, spaceID: input.memorySpaceId, project: input.project)
            if let (previous, result) = completed[input.requestId] {
                guard previous == input else { throw GoatCoreError.rpcFailure(message: "Memory project request ID reused") }
                return result
            }
            guard input.expectedVersion == version else { throw GoatCoreError.rpcFailure(message: "Memory project binding revision changed") }
            switch input.action {
            case .setExplicit(let id): projectKey = .explicit(sharedProjectId: id)
            case .useRepository: projectKey = repositoryKey
            }
            version += 1
            let binding = GoatCoreLegacyMemoryProjectBinding(memorySpaceId: space, project: input.project,
                projectKey: projectKey, repositoryKey: repositoryKey, version: version)
            let result = GoatCoreLegacyMemoryProjectBindingUpdateResult(binding: binding, requestId: input.requestId)
            completed[input.requestId] = (input, result)
            return result
        }
    }
}
