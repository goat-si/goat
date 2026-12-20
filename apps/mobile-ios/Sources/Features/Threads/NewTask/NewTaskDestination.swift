import Foundation

public struct NewTaskDestinationProjectRef: Sendable, Equatable {
    public var environmentId: String
    public var projectId: String
    public init(environmentId: String, projectId: String) {
        self.environmentId = environmentId
        self.projectId = projectId
    }
}

/// A scope is supplied as repository-identity-grouped projects; unlike RN it has no separate stale refs or root ranking.
public struct NewTaskDestinationInput: Sendable {
    public var projects: [NewTaskProjectOption]
    public var scopes: [[NewTaskProjectOption]]
    public var connectedEnvironmentIds: [String]
    public var requestId: String
    public var useLastProject: Bool?
    public var currentProject: NewTaskDestinationProjectRef?
    public var filteredScope: [NewTaskProjectOption]?
    public var listEnvironmentId: String?
    public var lastProject: NewTaskDestinationProjectRef?

    public init(projects: [NewTaskProjectOption], scopes: [[NewTaskProjectOption]], connectedEnvironmentIds: [String], requestId: String, useLastProject: Bool? = nil, currentProject: NewTaskDestinationProjectRef? = nil, filteredScope: [NewTaskProjectOption]? = nil, listEnvironmentId: String? = nil, lastProject: NewTaskDestinationProjectRef? = nil) {
        self.projects = projects
        self.scopes = scopes
        self.connectedEnvironmentIds = connectedEnvironmentIds
        self.requestId = requestId
        self.useLastProject = useLastProject
        self.currentProject = currentProject
        self.filteredScope = filteredScope
        self.listEnvironmentId = listEnvironmentId
        self.lastProject = lastProject
    }
}

public func newTaskDestinationRoute(_ input: NewTaskDestinationInput) -> GoatRoute {
    func matches(_ project: NewTaskProjectOption, _ ref: NewTaskDestinationProjectRef?) -> Bool {
        project.environmentId == ref?.environmentId && project.id == ref?.projectId
    }
    func find(_ ref: NewTaskDestinationProjectRef?) -> NewTaskProjectOption? {
        input.projects.first { matches($0, ref) }
    }
    func target(_ scope: [NewTaskProjectOption], preferred: String?) -> NewTaskProjectOption? {
        let ordered = scope.filter { $0.environmentId == preferred } + scope.filter { $0.environmentId != preferred }
        return ordered.first { input.connectedEnvironmentIds.contains($0.environmentId) } ?? ordered.first
    }
    let liveFiltered = input.filteredScope?.filter { !$0.isArchived } ?? []
    let filtered = liveFiltered.first { matches($0, input.lastProject) } ?? target(liveFiltered, preferred: input.listEnvironmentId)
    let last = find(input.lastProject)
    var project: NewTaskProjectOption?
    if input.useLastProject != false {
        project = find(input.currentProject) ?? filtered ?? (last?.isArchived == false ? last : nil)
    }
    if let matched = project, let scope = input.scopes.first(where: { $0.contains(matched) }) {
        project = target(scope, preferred: matched.environmentId)
    }
    if let project {
        return .thread(.draft(GoatThreadDraft(requestId: input.requestId, environmentId: project.environmentId, projectId: project.id, defaultMachine: true)))
    }
    if !input.projects.contains(where: { !$0.isScratch && !$0.isArchived }) {
        let environment = input.connectedEnvironmentIds.first { $0 == input.listEnvironmentId } ?? input.connectedEnvironmentIds.first
        if let environment {
            return .thread(.draft(GoatThreadDraft(requestId: input.requestId, environmentId: environment, projectId: newTaskNoProjectStartLocationID, defaultMachine: true)))
        }
    }
    return .newTaskProject(defaultMachine: true)
}
