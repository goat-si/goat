import XCTest
@testable import GoatMobileiOSCore

/// Provider repository lookup (RN AddProjectScreen.tsx:457-510): one lookup at a time, GitHub `owner/` refused
/// locally, failures shown inline, success hands the clone URL and title to the destination step.
actor LookupProjectsClient: ProjectsManagerClient {
    private(set) var lookups: [(String, String, String)] = []
    private var gate: CheckedContinuation<Void, Never>?
    private var entered: CheckedContinuation<Void, Never>?
    private var firstCallFinished = false
    var holdNextLookup = false
    var failWith: String?

    func setHold(_ hold: Bool) { holdNextLookup = hold }
    func setFailure(_ message: String?) { failWith = message }
    func lookupCount() -> Int { lookups.count }
    func lastLookup() -> (String, String, String)? { lookups.last }

    /// Resumes when the client is entered, or when the caller finished without entering it (so a wrong
    /// implementation fails the assertions instead of waiting forever).
    func waitUntilLookupEnteredOrCallFinished() async {
        if !lookups.isEmpty || firstCallFinished { return }
        await withCheckedContinuation { entered = $0 }
    }

    func markFirstCallFinished() {
        firstCallFinished = true
        entered?.resume()
        entered = nil
    }

    func releaseLookup() {
        gate?.resume()
        gate = nil
    }

    func lookupRepository(environmentID: String, providerID: String, query: String) async throws -> AddProjectRepositoryRef {
        lookups.append((environmentID, providerID, query))
        entered?.resume()
        entered = nil
        if holdNextLookup {
            holdNextLookup = false
            await withCheckedContinuation { gate = $0 }
        }
        if let failWith { throw Boom(message: failWith) }
        return AddProjectRepositoryRef(title: "octo/hello", remoteURL: "https://github.com/octo/hello.git")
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
    func addLocalProject(environmentID: String, path: String) async throws -> ManagedProjectGroup {
        throw Boom(message: "unused")
    }
    func createNewProject(environmentID: String, name: String) async throws -> NewProjectCreation {
        throw Boom(message: "unused")
    }
    func publishRepository(environmentID: String, cwd: String, providerID: String, repository: String) async throws {}
    func startProjectClone(environmentID: String, projectID: String, title: String, remoteURL: String, destinationPath: String) async throws -> String { projectID }
    func waitForProject(environmentID: String, projectID: String, timeoutMs: Int) async -> ManagedProjectGroup? { nil }
    func cloneRepository(environmentID: String, remoteURL: String, destinationPath: String) async throws -> ManagedProjectGroup {
        throw Boom(message: "unused")
    }
}

@MainActor
final class Wave12CProjectsLookupTests: XCTestCase {
    func testProviderLookupReturnsRepositoryWithTrimmedQuery() async {
        let client = LookupProjectsClient()
        let vm = ProjectsManagerViewModel(client: client)
        let outcome = await vm.lookupRepository(environmentID: "env-1", providerID: "github", query: "  octo/hello  ")
        XCTAssertEqual(outcome, .found(AddProjectRepositoryRef(title: "octo/hello", remoteURL: "https://github.com/octo/hello.git")))
        let last = await client.lastLookup()
        XCTAssertEqual(last?.0, "env-1")
        XCTAssertEqual(last?.1, "github")
        XCTAssertEqual(last?.2, "octo/hello")
        XCTAssertFalse(vm.isLookingUpRepository)
    }

    func testProviderLookupFailureShowsErrorAndClearsBusy() async {
        let client = LookupProjectsClient()
        await client.setFailure("Repository not found")
        let vm = ProjectsManagerViewModel(client: client)
        let outcome = await vm.lookupRepository(environmentID: "env-1", providerID: "gitlab", query: "group/app")
        XCTAssertEqual(outcome, .failed("Repository not found"))
        XCTAssertFalse(vm.isLookingUpRepository)
    }

    func testGitHubIncompleteOwnerIsRefusedWithoutLookup() async {
        let client = LookupProjectsClient()
        let vm = ProjectsManagerViewModel(client: client)
        let outcome = await vm.lookupRepository(environmentID: "env-1", providerID: "github", query: "octo/")
        XCTAssertEqual(outcome, .failed("Enter the full owner/repository name."))
        let count = await client.lookupCount()
        XCTAssertEqual(count, 0)
    }

    func testSecondLookupWhileOneIsPendingIsIgnored() async {
        let client = LookupProjectsClient()
        await client.setHold(true)
        let vm = ProjectsManagerViewModel(client: client)
        let first = Task {
            let outcome = await vm.lookupRepository(environmentID: "env-1", providerID: "github", query: "octo/hello")
            await client.markFirstCallFinished()
            return outcome
        }
        await client.waitUntilLookupEnteredOrCallFinished()
        XCTAssertTrue(vm.isLookingUpRepository)
        let second = await vm.lookupRepository(environmentID: "env-1", providerID: "github", query: "octo/other")
        XCTAssertEqual(second, .ignored)
        await client.releaseLookup()
        let firstOutcome = await first.value
        XCTAssertEqual(firstOutcome, .found(AddProjectRepositoryRef(title: "octo/hello", remoteURL: "https://github.com/octo/hello.git")))
        let count = await client.lookupCount()
        XCTAssertEqual(count, 1)
    }
}

