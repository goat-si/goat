import XCTest
@testable import GoatMobileiOSCore

final class S8cNewTaskDestinationTests: XCTestCase {
    func testNoProjectPrefersListEnvironment() {
        let input = NewTaskDestinationInput(projects: [], scopes: [], connectedEnvironmentIds: ["a", "b"], requestId: "r", listEnvironmentId: "b")
        XCTAssertEqual(newTaskDestinationRoute(input), .thread(.draft(.init(requestId: "r", environmentId: "b", projectId: newTaskNoProjectStartLocationID))))
    }
    func testDestinationPriorityAndConnectedScope() {
        let a = NewTaskProjectOption(id: "a", environmentId: "one", title: "repo", workspaceRoot: "/a", repositoryIdentity: "repo")
        let b = NewTaskProjectOption(id: "b", environmentId: "two", title: "repo", workspaceRoot: "/b", repositoryIdentity: "repo")
        let other = NewTaskProjectOption(id: "c", environmentId: "two", title: "other", workspaceRoot: "/c")
        let ra = NewTaskDestinationProjectRef(environmentId: "one", projectId: "a")
        let rc = NewTaskDestinationProjectRef(environmentId: "two", projectId: "c")
        func route(_ project: NewTaskProjectOption) -> GoatRoute {
            .thread(.draft(.init(requestId: "r", environmentId: project.environmentId, projectId: project.id)))
        }
        var input = NewTaskDestinationInput(projects: [a, b, other], scopes: [[a, b], [other]], connectedEnvironmentIds: ["two"], requestId: "r", currentProject: ra, filteredScope: [other], lastProject: rc)
        XCTAssertEqual(newTaskDestinationRoute(input), route(b))
        input.currentProject = nil
        XCTAssertEqual(newTaskDestinationRoute(input), route(other))
        input.filteredScope = [a, b]
        input.lastProject = nil
        XCTAssertEqual(newTaskDestinationRoute(input), route(b))
        input.lastProject = ra
        XCTAssertEqual(newTaskDestinationRoute(input), route(b))
        input.filteredScope = nil
        input.useLastProject = false
        XCTAssertEqual(newTaskDestinationRoute(input), .newTaskProject(defaultMachine: true))
        input.useLastProject = true
        var archived = a
        archived.isArchived = true
        input.projects = [archived, other]
        input.scopes = [[archived], [other]]
        XCTAssertEqual(newTaskDestinationRoute(input), .newTaskProject(defaultMachine: true))
    }
}
