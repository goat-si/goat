import XCTest
@testable import GoatMobileiOSCore

actor FolderBrowsingFake: ProjectFolderBrowsingClient {
    var listings: [String: ProjectFolderListing] = [:]
    var browseFailures: [String: ProjectFolderBrowseFailure] = [:]
    var createRefusal: ProjectFolderHostRefusal?
    var holdCreate = false
    private(set) var browsed: [String] = []
    private(set) var created: [(String, String)] = []
    private var gate: CheckedContinuation<Void, Never>?
    private var entered: CheckedContinuation<Void, Never>?
    private var callFinished = false
    private var heldBrowsePath: String?
    private var browseGate: CheckedContinuation<Void, Never>?
    private var browseEntered: CheckedContinuation<Void, Never>?
    private var heldBrowseReached = false

    func holdBrowse(_ path: String) { heldBrowsePath = path }
    func releaseBrowse() { browseGate?.resume(); browseGate = nil }
    func waitUntilHeldBrowseReachedOrCallFinished() async {
        if heldBrowseReached || callFinished { return }
        await withCheckedContinuation { browseEntered = $0 }
    }

    func set(_ path: String, _ names: [String]) {
        listings[path] = ProjectFolderListing(parentPath: path, entries: names.map { ProjectFolderBrowseEntry(name: $0, fullPath: path + $0) })
    }
    func fail(_ path: String, _ failure: ProjectFolderBrowseFailure) { browseFailures[path] = failure }
    func refuse(_ refusal: ProjectFolderHostRefusal?) { createRefusal = refusal }
    func hold() { holdCreate = true }
    func release() { gate?.resume(); gate = nil }
    /// Resumes once the create reached the client, or once the caller finished without reaching it.
    func waitUntilCreateEnteredOrCallFinished() async {
        if !created.isEmpty || callFinished { return }
        await withCheckedContinuation { entered = $0 }
    }
    func markCallFinished() {
        callFinished = true
        entered?.resume()
        entered = nil
        browseEntered?.resume()
        browseEntered = nil
    }
    func browseLog() -> [String] { browsed }
    func createLog() -> [(String, String)] { created }

    func browse(environmentID: String, partialPath: String) async throws -> ProjectFolderListing {
        browsed.append(partialPath)
        if partialPath == heldBrowsePath {
            heldBrowsePath = nil
            heldBrowseReached = true
            browseEntered?.resume()
            browseEntered = nil
            await withCheckedContinuation { browseGate = $0 }
        }
        if let failure = browseFailures[partialPath] { throw failure }
        return listings[partialPath] ?? ProjectFolderListing(parentPath: partialPath, entries: [])
    }
    func createFolder(environmentID: String, parentPath: String, name: String) async throws -> String {
        created.append((parentPath, name))
        entered?.resume()
        entered = nil
        if holdCreate {
            holdCreate = false
            await withCheckedContinuation { gate = $0 }
        }
        if let createRefusal { throw createRefusal }
        return name
    }
}

@MainActor
final class Wave12CFolderBrowserViewModelTests: XCTestCase {
    private func makeVM(
        _ fake: FolderBrowsingFake?,
        read: Bool = true,
        write: Bool = true,
        connected: Bool = true,
        pinned: String = "",
        cloning: Bool = false
    ) -> ProjectFolderBrowserViewModel {
        ProjectFolderBrowserViewModel(
            client: fake,
            environmentID: "env-1",
            isWindows: false,
            canReadFiles: read,
            canWriteFiles: write,
            isConnected: connected,
            pinnedDirectoryName: pinned,
            cloning: cloning
        )
    }

    func testListsTheTypedDirectoryAndFiltersByTheLeaf() async {
        let fake = FolderBrowsingFake()
        await fake.set("/src/", ["goat", "notes", ".git", "go-tools"])
        let vm = makeVM(fake)
        await vm.load(pathInput: "/src/go")
        XCTAssertEqual(vm.visibleEntries(pathInput: "/src/go").map(\.name), ["goat", "go-tools"])
        XCTAssertTrue(vm.canOpenNewFolder(pathInput: "/src/go"))
        XCTAssertNil(vm.accessError)
    }

    func testNoAccessShowsTheRefusalAndNeverBrowses() async {
        let fake = FolderBrowsingFake()
        let denied = makeVM(fake, read: false)
        await denied.load(pathInput: "/src/")
        XCTAssertEqual(denied.accessError, "This connection cannot browse host folders.")
        let offline = makeVM(fake, connected: false)
        await offline.load(pathInput: "/src/")
        XCTAssertEqual(offline.accessError, "This environment is not connected.")
        let unwired = makeVM(nil)
        await unwired.load(pathInput: "/src/")
        XCTAssertEqual(unwired.accessError, "This connection cannot browse host folders.")
        let browsed = await fake.browseLog()
        XCTAssertTrue(browsed.isEmpty)
    }

    func testMissingCloneParentIsANoticeNotAnError() async {
        let fake = FolderBrowsingFake()
        await fake.fail("/new/", ProjectFolderBrowseFailure(failure: "read_directory_failed", pathMissing: true, message: "ENOENT"))
        let cloning = makeVM(fake, pinned: "goat", cloning: true)
        await cloning.load(pathInput: "/new/goat")
        XCTAssertEqual(cloning.browseNotice, "This folder does not exist yet. Cloning creates it.")
        XCTAssertNil(cloning.browseErrorMessage)
        let local = makeVM(fake)
        await local.load(pathInput: "/new/")
        XCTAssertEqual(local.browseErrorMessage, "ENOENT")
        XCTAssertNil(local.browseNotice)
    }

    func testPinnedRepositoryNameDoesNotFilterAndStaysLast() async {
        let fake = FolderBrowsingFake()
        await fake.set("/src/", ["work", "notes"])
        let vm = makeVM(fake, pinned: "goat", cloning: true)
        await vm.load(pathInput: "/src/goat")
        XCTAssertEqual(vm.visibleEntries(pathInput: "/src/goat").map(\.name), ["work", "notes"])
        let next = await vm.navigate(browseDirectoryPath: "/src/", selectedDirectoryName: "work")
        XCTAssertEqual(next, "/src/work/goat")
        let up = await vm.navigate(browseDirectoryPath: "/", selectedDirectoryName: nil)
        XCTAssertEqual(up, "/goat")
    }

    func testTypingInvalidatesAnInFlightNavigation() async {
        let fake = FolderBrowsingFake()
        await fake.set("/src/", ["work"])
        let vm = makeVM(fake)
        await vm.load(pathInput: "/src/")
        await fake.holdBrowse("/src/work/")
        let navigation = Task {
            let next = await vm.navigate(browseDirectoryPath: "/src/", selectedDirectoryName: "work")
            await fake.markCallFinished()
            return next
        }
        await fake.waitUntilHeldBrowseReachedOrCallFinished()
        vm.invalidateNavigation()
        await fake.releaseBrowse()
        let next = await navigation.value
        XCTAssertNil(next)
    }

    func testNewFolderStartsWithTheTypedNameUnlessTakenAndRequiresWriteAccess() async {
        let fake = FolderBrowsingFake()
        await fake.set("/src/", ["goat"])
        let vm = makeVM(fake)
        await vm.load(pathInput: "/src/new-app")
        vm.openNewFolder(pathInput: "/src/new-app")
        XCTAssertEqual(vm.newFolderDraft?.initialName, "new-app")
        XCTAssertEqual(vm.newFolderDraft?.parentPath, "/src/")
        vm.closeNewFolder()
        vm.openNewFolder(pathInput: "/src/goat")
        XCTAssertEqual(vm.newFolderDraft?.initialName, "")
        let readOnly = makeVM(fake, write: false)
        await readOnly.load(pathInput: "/src/")
        XCTAssertFalse(readOnly.canOpenNewFolder(pathInput: "/src/"))
    }

    func testCreateEntersTheNewFolderAndRefusalsShowTheHostSentence() async {
        let fake = FolderBrowsingFake()
        await fake.set("/src/", [])
        let vm = makeVM(fake)
        await vm.load(pathInput: "/src/")
        vm.openNewFolder(pathInput: "/src/")
        let invalid = await vm.submitNewFolder(name: "a/b")
        XCTAssertNil(invalid)
        XCTAssertEqual(vm.newFolderError, ProjectFolderCopy.invalidName)
        await fake.refuse(ProjectFolderHostRefusal(reason: "already_exists"))
        let refused = await vm.submitNewFolder(name: "app")
        XCTAssertNil(refused)
        XCTAssertEqual(vm.newFolderError, "A file or folder with this name already exists.")
        XCTAssertNotNil(vm.newFolderDraft)
        await fake.refuse(nil)
        let next = await vm.submitNewFolder(name: " app ")
        XCTAssertEqual(next, "/src/app/")
        XCTAssertNil(vm.newFolderDraft)
        let created = await fake.createLog()
        XCTAssertEqual(created.last?.0, "/src/")
        XCTAssertEqual(created.last?.1, "app")
    }

    func testADismissedSheetsAnswerDoesNotCloseANewerSheet() async {
        let fake = FolderBrowsingFake()
        await fake.set("/src/", [])
        await fake.hold()
        let vm = makeVM(fake)
        await vm.load(pathInput: "/src/")
        vm.openNewFolder(pathInput: "/src/")
        let first = Task {
            let next = await vm.submitNewFolder(name: "one")
            await fake.markCallFinished()
            return next
        }
        await fake.waitUntilCreateEnteredOrCallFinished()
        vm.closeNewFolder()
        vm.openNewFolder(pathInput: "/src/")
        let reopened = vm.newFolderDraft?.generation
        await fake.release()
        _ = await first.value
        XCTAssertNotNil(vm.newFolderDraft)
        XCTAssertEqual(vm.newFolderDraft?.generation, reopened)
    }
}

