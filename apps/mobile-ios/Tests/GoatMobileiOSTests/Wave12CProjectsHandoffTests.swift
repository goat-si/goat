import XCTest
@testable import GoatMobileiOSCore

/// Every successful Add project path opens the new task draft with its environment (RN use-create-project.ts:126-185,
/// :193-251; AddProjectScreen.tsx:800-826, :1091-1143).
@MainActor
final class Wave12CProjectsHandoffTests: XCTestCase {
    private func environment(tracking: Bool = false) -> AddProjectEnvironment {
        AddProjectEnvironment(
            id: "env-1",
            label: "Mac Studio",
            isConnected: true,
            newProjectsRoot: "/src",
            canOperate: true,
            canWriteSourceControl: true,
            supportsCloneTracking: tracking
        )
    }

    private func model(_ client: RecProjects) async -> ProjectsManagerViewModel {
        let vm = ProjectsManagerViewModel(client: client)
        await vm.refresh()
        vm.selectedEnvironmentID = "env-1"
        return vm
    }

    func testExistingProjectAlertsAndOpensItsDraft() async {
        let client = RecProjects(projects: [sampleGroup(id: "grp", title: "goat", root: "/src/goat", environmentID: "env-1")], environments: [environment()])
        let vm = await model(client)
        await vm.addLocalProject(environmentID: "env-1", rawPath: "/src/goat")
        XCTAssertEqual(vm.alert?.title, "Project already exists")
        XCTAssertEqual(vm.draftHandoff, NewTaskDraftHandoff(environmentID: "env-1", projectID: "grp-p", title: "goat"))
        let added = await client.addedLog()
        XCTAssertTrue(added.isEmpty)
    }

    func testLocalAddOpensTheDraftOnceTheProjectArrives() async {
        let client = RecProjects(projects: [], environments: [environment()])
        let vm = await model(client)
        await vm.addLocalProject(environmentID: "env-1", rawPath: "/src/app")
        XCTAssertEqual(vm.draftHandoff?.environmentID, "env-1")
        XCTAssertEqual(vm.draftHandoff?.projectID, "added-p")
        XCTAssertNil(vm.alert)
        vm.consumeDraftHandoff()
        XCTAssertNil(vm.draftHandoff)
    }

    func testLocalAddThatNeverArrivesSaysProjectAdded() async {
        let client = RecProjects(projects: [], environments: [environment()])
        await client.setArrives(false)
        let vm = await model(client)
        await vm.addLocalProject(environmentID: "env-1", rawPath: "/src/app")
        XCTAssertNil(vm.draftHandoff)
        XCTAssertEqual(vm.alert, UserVisibleAlert(title: "Project added", message: NewProjectCopy.notReachedYet))
    }

    func testTrackedCloneStartsOnTheHostAndOpensACloningDraft() async {
        let client = RecProjects(projects: [], environments: [environment(tracking: true)])
        let vm = await model(client)
        await vm.cloneRepository(environmentID: "env-1", remoteURL: "https://github.com/acme/goat.git", destinationPath: "/src/goat", repositoryCanonicalKey: "github.com/acme/goat")
        let tracked = await client.trackedCloneLog()
        XCTAssertEqual(tracked.count, 1)
        XCTAssertEqual(tracked.first?.1, "goat")
        XCTAssertEqual(tracked.first?.2, "https://github.com/acme/goat.git")
        XCTAssertEqual(tracked.first?.3, "/src/goat")
        XCTAssertFalse(tracked.first?.0.isEmpty ?? true)
        let legacy = await client.cloneLog()
        XCTAssertTrue(legacy.isEmpty)
        XCTAssertEqual(vm.draftHandoff, NewTaskDraftHandoff(environmentID: "env-1", projectID: "tracked-1", title: "goat", cloning: true))
    }

    func testTrackedCloneThatNeverArrivesShowsTheNoticeInline() async {
        let client = RecProjects(projects: [], environments: [environment(tracking: true)])
        await client.setArrives(false)
        let vm = await model(client)
        await vm.cloneRepository(environmentID: "env-1", remoteURL: "https://github.com/acme/goat.git", destinationPath: "/src/goat", repositoryCanonicalKey: nil)
        XCTAssertNil(vm.draftHandoff)
        XCTAssertEqual(vm.pathError, NewProjectCopy.notReachedYet)
    }

    func testUntrackedCloneOpensTheDraftAfterTheClone() async {
        let client = RecProjects(projects: [], environments: [environment()])
        let vm = await model(client)
        await vm.cloneRepository(environmentID: "env-1", remoteURL: "https://github.com/acme/goat.git", destinationPath: "/src/goat", repositoryCanonicalKey: nil)
        let legacy = await client.cloneLog()
        XCTAssertEqual(legacy, ["https://github.com/acme/goat.git"])
        XCTAssertEqual(vm.draftHandoff?.projectID, "cloned-p")
        XCTAssertEqual(vm.draftHandoff?.cloning, false)
    }

    func testNewProjectHandoffCarriesTheEnvironment() async {
        let client = RecProjects(projects: [], environments: [environment()])
        let vm = await model(client)
        let outcome = await vm.submitNewProject(environmentID: "env-1", name: "app", publishTarget: nil)
        XCTAssertEqual(outcome, .opened(projectID: "created", title: "app"))
        XCTAssertEqual(vm.draftHandoff, NewTaskDraftHandoff(environmentID: "env-1", projectID: "created", title: "app"))
    }
}

