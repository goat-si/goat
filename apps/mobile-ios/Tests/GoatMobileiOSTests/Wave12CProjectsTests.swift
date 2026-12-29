import XCTest
@testable import GoatMobileiOSCore

final class Wave12CProjectsTests: XCTestCase {
    func testRemovalPlanSingleCheckoutExcludesSubagentAndSideChat() {
        let single = planProjectRemoval(
            members: [member("App", path: "/src/app")],
            groupMemberCount: 2,
            hasOtherMembers: true,
            displayName: "App",
            threads: [
                ProjectRemovalThread(environmentID: "e1", projectID: "p1"),
                ProjectRemovalThread(environmentID: "e1", projectID: "p1", isSubagent: true),
                ProjectRemovalThread(environmentID: "e1", projectID: "p1", isSideChat: true),
                ProjectRemovalThread(environmentID: "other", projectID: "p1"),
            ],
            unloadedThreadCount: .known(0)
        )
        XCTAssertEqual(single.targetKind, .checkout)
        XCTAssertEqual(single.threadCount, 1)
        XCTAssertEqual(single.confirmationMessage, [
            "Remove checkout \"App\" and delete its 1 thread?",
            "Path: /src/app",
            "Environment: Mac Studio",
            "Those threads and any archived threads are deleted from GOAT. Provider sessions are kept.",
            "Other entries in this grouped project are unaffected.",
            "This action cannot be undone.",
        ].joined(separator: "\n"))
    }

    func testRemovalPlanWholeGroup() {
        let whole = planProjectRemoval(
            members: [member("Left", project: "pL", path: "/left", label: nil), member("Right", env: "e2", project: "pR", path: "/right", label: nil)],
            groupMemberCount: 2,
            hasOtherMembers: false,
            displayName: "App",
            threads: [],
            unloadedThreadCount: .known(0)
        )
        XCTAssertEqual(whole.confirmationMessage, [
            "Remove project \"App\"?",
            "This removes 2 grouped project entries.",
            "Any archived threads are deleted from GOAT. Provider sessions are kept.",
            "This removes only the project entries, not the files on disk.",
            "This action cannot be undone.",
        ].joined(separator: "\n"))
    }

    func testRemovalPlanUnknownCount() {
        let unknown = planProjectRemoval(
            members: [member("Solo", path: "/solo", label: nil)],
            groupMemberCount: 1,
            hasOtherMembers: false,
            displayName: "ignored",
            threads: [],
            unloadedThreadCount: .unknown
        )
        XCTAssertNil(unknown.threadCount)
        XCTAssertTrue(unknown.confirmationMessage.hasPrefix("Remove project \"Solo\" and delete its threads?"))
    }

    func testRemovalPlanZeroThreadsAfterExclusions() {
        let quiet = planProjectRemoval(
            members: [member("Quiet", path: "/quiet")],
            groupMemberCount: 1,
            hasOtherMembers: false,
            displayName: "Quiet",
            threads: [
                ProjectRemovalThread(environmentID: "e1", projectID: "p1", isSubagent: true),
                ProjectRemovalThread(environmentID: "e1", projectID: "p1", isSideChat: true),
            ]
        )
        XCTAssertEqual(quiet.threadCount, 0)
        XCTAssertTrue(quiet.confirmationMessage.hasPrefix("Remove project \"Quiet\"?"))
        XCTAssertFalse(quiet.confirmationMessage.contains("delete its"))
    }

    func testAddProjectPathValidationThreeErrors() {
        XCTAssertEqual(resolveAddProjectPath("  ", isWindowsHost: false, activeProjectRoot: nil), .invalid("Enter a project path."))
        XCTAssertEqual(resolveAddProjectPath("C:\\repo", isWindowsHost: false, activeProjectRoot: nil), .invalid("Windows-style paths are only supported on Windows environments."))
        XCTAssertEqual(resolveAddProjectPath("./rel", isWindowsHost: false, activeProjectRoot: nil), .invalid("Relative paths require an active project in this environment."))
        XCTAssertEqual(resolveAddProjectPath("/abs/", isWindowsHost: false, activeProjectRoot: nil), .valid("/abs"))
        XCTAssertEqual(resolveAddProjectPath("./src", isWindowsHost: false, activeProjectRoot: "/work"), .valid("/work/src"))
    }

    @MainActor
    func testRemovalSecondDangerTapWhileLockedShowsNoSecondConfirmation() async {
        let vm = await removalVM()
        vm.requestRemoval(groupID: "lock", threads: [])
        XCTAssertEqual(vm.removalPresentationCount, 1)
        XCTAssertTrue(vm.removalPending)
        vm.requestRemoval(groupID: "lock", threads: [])
        XCTAssertEqual(vm.removalPresentationCount, 1)
    }

    @MainActor
    func testRemovalCancelReleasesLockWithNoCall() async {
        let client = RecProjects(projects: [sampleGroup(id: "lock", title: "Lock", root: "/src/lock", environmentID: "env")])
        let vm = ProjectsManagerViewModel(client: client, now: { 0 })
        await vm.refresh()
        vm.requestRemoval(groupID: "lock", threads: [])
        vm.cancelRemoval()
        XCTAssertFalse(vm.removalPending)
        let removed = await client.removed.count
        XCTAssertEqual(removed, 0)
    }

    @MainActor
    func testRemovalConfirmWhenCannotOperateReleasesLockWithNoCall() async {
        let client = RecProjects(projects: [sampleGroup(id: "lock", title: "Lock", root: "/src/lock", environmentID: "env")])
        let vm = ProjectsManagerViewModel(client: client, now: { 0 })
        await vm.refresh()
        vm.requestRemoval(groupID: "lock", threads: [])
        await client.setOperate("lock", false)
        await vm.refresh()
        await vm.confirmRemoval()
        let removed = await client.removed.count
        XCTAssertEqual(removed, 0)
        XCTAssertFalse(vm.removalPending)
    }

    @MainActor
    func testRemovalConfirmCallsClientOnceAndReleasesLock() async {
        let client = RecProjects(projects: [sampleGroup(id: "lock", title: "Lock", root: "/src/lock", environmentID: "env")])
        let vm = ProjectsManagerViewModel(client: client, now: { 0 })
        await vm.refresh()
        vm.requestRemoval(groupID: "lock", threads: [])
        await vm.confirmRemoval()
        let removed = await client.removed
        XCTAssertEqual(removed, ["lock"])
        XCTAssertFalse(vm.removalPending)
    }

    @MainActor
    func testExistingArchivedPathUnarchivesWithoutCreate() async {
        let client = RecProjects(projects: [sampleGroup(id: "old", title: "Old", root: "/src/old", environmentID: "env", archived: true, canonical: "same")], environments: [connectedEnv()])
        let vm = ProjectsManagerViewModel(client: client, now: { 0 })
        await vm.refresh()
        await vm.addLocalProject(environmentID: "env", rawPath: "/src/old")
        let added = await client.added.count
        XCTAssertEqual(added, 0)
        let archived = await client.archived
        XCTAssertEqual(archived.count, 1)
        XCTAssertEqual(archived.first?.0, "old")
        XCTAssertEqual(archived.first?.1, false)
        XCTAssertEqual(vm.alert?.title, "Project already exists")
        XCTAssertEqual(vm.alert?.message, "Old")
    }

    @MainActor
    func testExistingLivePathReportsAlreadyExistsWithoutCreate() async {
        let client = RecProjects(projects: [sampleGroup(id: "live", title: "Live", root: "/src/live", environmentID: "env")], environments: [connectedEnv()])
        let vm = ProjectsManagerViewModel(client: client, now: { 0 })
        await vm.refresh()
        await vm.addLocalProject(environmentID: "env", rawPath: "/src/live")
        let added = await client.added.count
        XCTAssertEqual(added, 0)
        let archived = await client.archived.count
        XCTAssertEqual(archived, 0)
        XCTAssertEqual(vm.alert?.title, "Project already exists")
        XCTAssertEqual(vm.alert?.message, "Live")
    }

    @MainActor
    func testExistingArchivedUnarchiveFailureStaysArchived() async {
        let client = RecProjects(projects: [], environments: [connectedEnv()])
        await client.failNextUnarchive()
        await client.insert(sampleGroup(id: "stuck", title: "Stuck", root: "/src/stuck", environmentID: "env", archived: true, canonical: "same"))
        let vm = ProjectsManagerViewModel(client: client, now: { 0 })
        await vm.refresh()
        await vm.addLocalProject(environmentID: "env", rawPath: "/src/stuck")
        XCTAssertEqual(vm.alert?.message, "Stuck is still archived. Try again later.")
        let added = await client.added.count
        XCTAssertEqual(added, 0)
    }

    @MainActor
    func testCloneIdentityMismatchSkipsExistingShortcut() async {
        let client = RecProjects(projects: [sampleGroup(id: "other", title: "Other", root: "/src/other", environmentID: "env", archived: true, canonical: "other-key")], environments: [connectedEnv()])
        let vm = ProjectsManagerViewModel(client: client, now: { 0 })
        await vm.refresh()
        await vm.cloneRepository(environmentID: "env", remoteURL: "https://example.dev/other.git", destinationPath: "/src/other", repositoryCanonicalKey: "this-key")
        let cloned = await client.cloned
        XCTAssertEqual(cloned, ["https://example.dev/other.git"])
    }

    private func connectedEnv() -> AddProjectEnvironment {
        AddProjectEnvironment(
            id: "env",
            label: "Mac Studio",
            isConnected: true,
            newProjectsRoot: "/src",
            canOperate: true,
            canWriteSourceControl: true,
            providers: [AddProjectProviderOption(id: "github", label: "GitHub", hint: "owner/repository", isReady: true)],
            activeProjectRoot: "/src/goat"
        )
    }

    @MainActor
    private func removalVM() async -> ProjectsManagerViewModel {
        let client = RecProjects(projects: [sampleGroup(id: "lock", title: "Lock", root: "/src/lock", environmentID: "env")])
        let vm = ProjectsManagerViewModel(client: client, now: { 0 })
        await vm.refresh()
        return vm
    }
}
