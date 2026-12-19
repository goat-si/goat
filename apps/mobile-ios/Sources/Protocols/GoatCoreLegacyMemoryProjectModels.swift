import Foundation

// packages/contracts/src/memory.ts:149-156,1971-2008.
public enum GoatCoreLegacyMemoryProjectKey: Codable, Equatable, Sendable {
    case repository(groupingKey: String)
    case explicit(sharedProjectId: String)

    private enum CodingKeys: String, CodingKey { case kind, groupingKey, sharedProjectId }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let kind = try container.decode(String.self, forKey: .kind)
        switch kind {
        case "repository": self = .repository(groupingKey: try container.decode(String.self, forKey: .groupingKey))
        case "explicit": self = .explicit(sharedProjectId: try container.decode(String.self, forKey: .sharedProjectId))
        default: throw DecodingError.dataCorruptedError(forKey: .kind, in: container, debugDescription: "Unknown project key kind")
        }
    }
    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .repository(let key):
            try container.encode("repository", forKey: .kind)
            try container.encode(key, forKey: .groupingKey)
        case .explicit(let id):
            try container.encode("explicit", forKey: .kind)
            try container.encode(id, forKey: .sharedProjectId)
        }
    }
}

public struct GoatCoreLegacyMemoryProjectRef: Codable, Equatable, Sendable {
    public let environmentId: String
    public let projectId: String
    public init(environmentId: String, projectId: String) { self.environmentId = environmentId; self.projectId = projectId }
}

public struct GoatCoreLegacyMemoryProjectBinding: Codable, Equatable, Sendable {
    public let memorySpaceId: String
    public let project: GoatCoreLegacyMemoryProjectRef
    public let projectKey: GoatCoreLegacyMemoryProjectKey?
    public let repositoryKey: GoatCoreLegacyMemoryProjectKey?
    public let version: Int
    public init(memorySpaceId: String, project: GoatCoreLegacyMemoryProjectRef, projectKey: GoatCoreLegacyMemoryProjectKey?,
                repositoryKey: GoatCoreLegacyMemoryProjectKey?, version: Int) {
        self.memorySpaceId = memorySpaceId; self.project = project; self.projectKey = projectKey
        self.repositoryKey = repositoryKey; self.version = version
    }
    private enum CodingKeys: String, CodingKey { case memorySpaceId, project, projectKey, repositoryKey, version }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        memorySpaceId = try container.decode(String.self, forKey: .memorySpaceId)
        project = try container.decode(GoatCoreLegacyMemoryProjectRef.self, forKey: .project)
        projectKey = try container.decode(GoatCoreLegacyMemoryProjectKey?.self, forKey: .projectKey)
        repositoryKey = try container.decode(GoatCoreLegacyMemoryProjectKey?.self, forKey: .repositoryKey)
        if case .some(.explicit(_)) = repositoryKey {
            throw DecodingError.dataCorruptedError(forKey: .repositoryKey, in: container, debugDescription: "Repository binding requires a repository key")
        }
        version = try container.decode(Int.self, forKey: .version)
    }
    public func encode(to encoder: any Encoder) throws {
        if case .some(.explicit(_)) = repositoryKey {
            throw EncodingError.invalidValue(repositoryKey as Any, .init(codingPath: encoder.codingPath, debugDescription: "Repository binding requires a repository key"))
        }
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(memorySpaceId, forKey: .memorySpaceId); try container.encode(project, forKey: .project)
        try container.encode(projectKey, forKey: .projectKey); try container.encode(repositoryKey, forKey: .repositoryKey)
        try container.encode(version, forKey: .version)
    }
}

public struct GoatCoreLegacyMemoryProjectBindingGetInput: Codable, Equatable, Sendable {
    public let memorySpaceId: String
    public let project: GoatCoreLegacyMemoryProjectRef
    public init(memorySpaceId: String, project: GoatCoreLegacyMemoryProjectRef) { self.memorySpaceId = memorySpaceId; self.project = project }
}

public struct GoatCoreLegacyMemoryProjectBindingUpdateInput: Codable, Equatable, Sendable {
    public enum Action: Equatable, Sendable { case setExplicit(sharedProjectId: String), useRepository }
    public let memorySpaceId: String
    public let project: GoatCoreLegacyMemoryProjectRef
    public let requestId: String
    public let expectedVersion: Int
    public let action: Action

    public init(memorySpaceId: String, project: GoatCoreLegacyMemoryProjectRef, requestId: String,
                expectedVersion: Int, action: Action) {
        self.memorySpaceId = memorySpaceId; self.project = project; self.requestId = requestId
        self.expectedVersion = expectedVersion; self.action = action
    }
    private enum CodingKeys: String, CodingKey { case memorySpaceId, project, requestId, expectedVersion, action, sharedProjectId }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        memorySpaceId = try container.decode(String.self, forKey: .memorySpaceId)
        project = try container.decode(GoatCoreLegacyMemoryProjectRef.self, forKey: .project)
        requestId = try container.decode(String.self, forKey: .requestId)
        expectedVersion = try container.decode(Int.self, forKey: .expectedVersion)
        let value = try container.decode(String.self, forKey: .action)
        switch value {
        case "setExplicit": action = .setExplicit(sharedProjectId: try container.decode(String.self, forKey: .sharedProjectId))
        case "useRepository": action = .useRepository
        default: throw DecodingError.dataCorruptedError(forKey: .action, in: container, debugDescription: "Unknown binding action")
        }
    }
    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(memorySpaceId, forKey: .memorySpaceId)
        try container.encode(project, forKey: .project)
        try container.encode(requestId, forKey: .requestId)
        try container.encode(expectedVersion, forKey: .expectedVersion)
        switch action {
        case .setExplicit(let id):
            try container.encode("setExplicit", forKey: .action)
            try container.encode(id, forKey: .sharedProjectId)
        case .useRepository: try container.encode("useRepository", forKey: .action)
        }
    }
}

public struct GoatCoreLegacyMemoryProjectBindingUpdateResult: Codable, Equatable, Sendable {
    public let binding: GoatCoreLegacyMemoryProjectBinding
    public let requestId: String
    public init(binding: GoatCoreLegacyMemoryProjectBinding, requestId: String) { self.binding = binding; self.requestId = requestId }
}
