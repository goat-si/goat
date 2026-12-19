import XCTest
@testable import GoatMobileiOSCore

/// New project flow (RN apps/mobile/src/features/projects/AddProjectScreen.tsx:686-960, client-runtime projects.ts:282-322).
actor NewProjectClient: ProjectsManagerClient {
    var commitError: String?
    var publishFailure: String?
    var createFailure: String?
    var arrives = true
    var holdCreate = false
    private(set) var creates: [String] = []
    private(set) var publishes: [(String, String, String, String)] = []
    private(set) var waits: [(String, String, Int)] = []
    private var gate: CheckedContinuation<Void, Never>?
    private var entered: CheckedContinuation<Void, Never>?
    private var firstFinished = false

    func configure(commitError: String? = nil, publishFailure: String? = nil, createFailure: String? = nil, arrives: Bool = true, holdCreate: Bool = false) {
        self.commitError = commitError
        self.publishFailure = publishFailure
        self.createFailure = createFailure
        self.arrives = arrives
        self.holdCreate = holdCreate
    }
    func createCount() -> Int { creates.count }
    func publishCalls() -> [(String, String, String, String)] { publishes }
    func waitCalls() -> [(String, String, Int)] { waits }
    func waitUntilCreateEnteredOrFinished() async {
        if !creates.isEmpty || firstFinished { return }
        await withCheckedContinuation { entered = $0 }
    }
    func markFinished() { firstFinished = true; entered?.resume(); entered = nil }
    func release() { gate?.resume(); gate = nil }

    func createNewProject(environmentID: String, name: String) async throws -> NewProjectCreation {
        creates.append(name)
        entered?.resume()
        entered = nil
        if holdCreate {
            holdCreate = false
            await withCheckedContinuation { gate = $0 }
        }
        if let createFailure { throw Boom(message: createFailure) }
        return NewProjectCreation(projectID: "p1", workspaceRoot: "/Users/me/src/" + name, commitError: commitError)
    }
    func publishRepository(environmentID: String, cwd: String, providerID: String, repository: String) async throws {
        publishes.append((environmentID, cwd, providerID, repository))
        if let publishFailure { throw Boom(message: publishFailure) }
    }
    func startProjectClone(environmentID: String, projectID: String, title: String, remoteURL: String, destinationPath: String) async throws -> String { projectID }
    func waitForProject(environmentID: String, projectID: String, timeoutMs: Int) async -> ManagedProjectGroup? {
        waits.append((environmentID, projectID, timeoutMs))
        guard arrives else { return nil }
        return sampleGroup(id: projectID, title: projectID, root: "/Users/me/src/new-app", environmentID: environmentID)
    }

    func loadProjects() async throws -> [ManagedProjectGroup] { [] }
    func loadEnvironments() async throws -> [AddProjectEnvironment] { [] }
    func setPinned(groupID: String, pinned: Bool) async throws {}
    func setArchived(groupID: String, archived: Bool) async throws {}
    func rename(groupID: String, title: String) async throws {}
    func remove(groupID: String) async throws {}
    func removeMembers(groupID: String, members: [ManagedProjectMember]) async throws {}
    func setThreadEnvMode(groupID: String, mode: ProjectThreadEnvMode) async throws {}
    func setSubmoduleMode(groupID: String, mode: ProjectWorktreeSubmoduleMode) async throws {}
    func addLocalProject(environmentID: String, path: String) async throws -> ManagedProjectGroup { throw Boom(message: "unused") }
    func lookupRepository(environmentID: String, providerID: String, query: String) async throws -> AddProjectRepositoryRef { throw Boom(message: "unused") }
    func cloneRepository(environmentID: String, remoteURL: String, destinationPath: String) async throws -> ManagedProjectGroup { throw Boom(message: "unused") }
}

@MainActor
final class Wave12CProjectsNewProjectTests: XCTestCase {
    private let github = NewProjectPublishTarget(id: "github", label: "GitHub", owner: "acme")
    private let gitlab = NewProjectPublishTarget(id: "gitlab", label: "GitLab", owner: nil)

    func testPublishTargetPrefersTheChosenKindThenTheFirst() {
        XCTAssertEqual(selectedNewProjectPublishTarget([github, gitlab], selectedID: "gitlab"), gitlab)
        XCTAssertEqual(selectedNewProjectPublishTarget([github, gitlab], selectedID: nil), github)
        XCTAssertEqual(selectedNewProjectPublishTarget([github, gitlab], selectedID: "forgejo"), github)
        XCTAssertNil(selectedNewProjectPublishTarget([], selectedID: "github"))
    }

    func testRepositoryNameIsOwnerSlashFolder() {
        XCTAssertEqual(newProjectRepositoryName(owner: "acme", workspaceRoot: "/Users/me/src/new-app"), "acme/new-app")
        XCTAssertEqual(newProjectRepositoryName(owner: nil, workspaceRoot: "/Users/me/src/new-app/"), "new-app")
        XCTAssertEqual(newProjectRepositoryName(owner: "acme", workspaceRoot: #"C:\src\app"#), "acme/app")
    }

    func testCreateOpensTheDraftAfterTheProjectArrives() async {
        let client = NewProjectClient()
        let vm = ProjectsManagerViewModel(client: client)
        let outcome = await vm.submitNewProject(environmentID: "env-1", name: "  new-app ", publishTarget: nil)
        XCTAssertEqual(outcome, .opened(projectID: "p1", title: "new-app"))
        let waits = await client.waitCalls()
        XCTAssertEqual(waits.first?.0, "env-1")
        XCTAssertEqual(waits.first?.1, "p1")
        XCTAssertEqual(waits.first?.2, 15_000)
        XCTAssertFalse(vm.isCreatingProject)
        XCTAssertNil(vm.alert)
    }

    func testCommitErrorAlertsAndStillOpens() async {
        let client = NewProjectClient()
        await client.configure(commitError: "git commit failed")
        let vm = ProjectsManagerViewModel(client: client)
        let outcome = await vm.submitNewProject(environmentID: "env-1", name: "new-app", publishTarget: nil)
        XCTAssertEqual(outcome, .opened(projectID: "p1", title: "new-app"))
        XCTAssertEqual(vm.alert, UserVisibleAlert(title: "Created without a first commit", message: "git commit failed"))
    }

    func testPublishFailureAlertQueuesBehindTheCommitAlert() async {
        let client = NewProjectClient()
        await client.configure(commitError: "git commit failed", publishFailure: "quota exceeded")
        let vm = ProjectsManagerViewModel(client: client)
        _ = await vm.submitNewProject(environmentID: "env-1", name: "new-app", publishTarget: github)
        await vm.pendingPublish?.value
        let publishes = await client.publishCalls()
        XCTAssertEqual(publishes.count, 1)
        XCTAssertEqual(publishes.first?.1, "/Users/me/src/new-app")
        XCTAssertEqual(publishes.first?.2, "github")
        XCTAssertEqual(publishes.first?.3, "acme/new-app")
        XCTAssertEqual(vm.alert?.title, "Created without a first commit")
        vm.dismissAlert()
        XCTAssertEqual(vm.alert, UserVisibleAlert(title: "Could not create the GitHub repository", message: "quota exceeded"))
        vm.dismissAlert()
        XCTAssertNil(vm.alert)
    }

    func testNoPublishWithoutATarget() async {
        let client = NewProjectClient()
        let vm = ProjectsManagerViewModel(client: client)
        _ = await vm.submitNewProject(environmentID: "env-1", name: "new-app", publishTarget: nil)
        await vm.pendingPublish?.value
        let publishes = await client.publishCalls()
        XCTAssertTrue(publishes.isEmpty)
    }

    func testProjectThatNeverArrivesShowsTheCatchUpNotice() async {
        let client = NewProjectClient()
        await client.configure(arrives: false)
        let vm = ProjectsManagerViewModel(client: client)
        let outcome = await vm.submitNewProject(environmentID: "env-1", name: "new-app", publishTarget: nil)
        XCTAssertEqual(outcome, .notReached)
        XCTAssertEqual(
            NewProjectCopy.notReachedYet,
            "The project was created but has not reached this device yet. It will appear in the project list once the connection catches up."
        )
    }

    func testCreateFailureReturnsItsMessage() async {
        let client = NewProjectClient()
        await client.configure(createFailure: "Folder already exists")
        let vm = ProjectsManagerViewModel(client: client)
        let outcome = await vm.submitNewProject(environmentID: "env-1", name: "new-app", publishTarget: nil)
        XCTAssertEqual(outcome, .failed("Folder already exists"))
        let waits = await client.waitCalls()
        XCTAssertTrue(waits.isEmpty)
        XCTAssertFalse(vm.isCreatingProject)
    }

    func testSecondSubmitWhileCreatingIsIgnored() async {
        let client = NewProjectClient()
        await client.configure(holdCreate: true)
        let vm = ProjectsManagerViewModel(client: client)
        let first = Task {
            let outcome = await vm.submitNewProject(environmentID: "env-1", name: "new-app", publishTarget: nil)
            await client.markFinished()
            return outcome
        }
        await client.waitUntilCreateEnteredOrFinished()
        let second = await vm.submitNewProject(environmentID: "env-1", name: "other", publishTarget: nil)
        XCTAssertEqual(second, .ignored)
        await client.release()
        let firstOutcome = await first.value
        XCTAssertEqual(firstOutcome, .opened(projectID: "p1", title: "new-app"))
        let creates = await client.createCount()
        XCTAssertEqual(creates, 1)
    }
}

