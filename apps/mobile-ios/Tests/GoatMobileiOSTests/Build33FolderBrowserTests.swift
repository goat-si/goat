import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// A Mac's folders, answered by the rules of `crates/goat2-host-assets/src/files/browse.rs`: `~` is expanded, a path that ends in a
/// separator is listed, any other one lists its parent by prefix, and the case that was typed stays in the answer.
private actor MacFolders: ProjectFolderBrowsingClient {
    private static let home = "/Users/jun"
    private var tree: [String: [String]] = [
        "/": ["Applications", "Users"], "/Users": ["jun", "Shared"],
        "/Users/jun": [".ssh", "Desktop", "Developer", "Documents"],
        "/Users/jun/Developer": ["goat2", "new"], "/Users/jun/Developer/goat2": [],
        "/Users/jun/Developer/new": ["600_notes", "700_projects"],
        "/Users/jun/Developer/new/700_projects": ["cli-jaw", "CLI-tools", "website"],
        "/Users/jun/Developer/new/700_projects/cli-jaw": ["src"],
    ]
    private var failure: (any Error)?
    private var createRefusal: ProjectFolderHostRefusal?
    private var heldPath: String?
    private var gate: CheckedContinuation<Void, Never>?
    private var reached: CheckedContinuation<Void, Never>?
    private var isReached = false
    private(set) var asked: [String] = []

    func fail(_ error: (any Error)?) { failure = error }
    func refuseCreate(_ reason: String) { createRefusal = ProjectFolderHostRefusal(reason: reason) }
    func remove(_ path: String) { tree[path] = nil }
    func hold(_ path: String) { heldPath = path }
    func waitUntilHeld() async { if !isReached { await withCheckedContinuation { reached = $0 } } }
    func release() { gate?.resume(); gate = nil }
    func log() -> [String] { asked }

    func browse(environmentID: String, partialPath: String) async throws -> ProjectFolderListing {
        asked.append(partialPath)
        if partialPath == heldPath {
            heldPath = nil
            isReached = true
            reached?.resume()
            reached = nil
            await withCheckedContinuation { gate = $0 }
        }
        if let failure { throw failure }
        let path = partialPath == "~" ? Self.home : partialPath.hasPrefix("~/") ? Self.home + partialPath.dropFirst() : partialPath
        guard path.hasPrefix("/") else { throw ProjectFolderBrowseFailure(failure: "current_project_required", pathMissing: false, message: "") }
        let lists = partialPath == "~" || path.hasSuffix("/")
        let parts = path.split(separator: "/").map(String.init)
        let folder = "/" + (lists ? parts : parts.dropLast()).joined(separator: "/")
        guard let names = tree.first(where: { $0.key.lowercased() == folder.lowercased() })?.value else {
            throw ProjectFolderBrowseFailure(failure: "read_directory_failed", pathMissing: true, message: "The folder does not exist.")
        }
        let prefix = lists ? "" : (parts.last ?? "").lowercased()
        let entries = names.filter { $0.lowercased().hasPrefix(prefix) && (lists || prefix.hasPrefix(".") || !$0.hasPrefix(".")) }
        return ProjectFolderListing(parentPath: folder, entries: entries.map {
            ProjectFolderBrowseEntry(name: $0, fullPath: folder == "/" ? "/" + $0 : folder + "/" + $0)
        })
    }

    func createFolder(environmentID: String, parentPath: String, name: String) async throws -> String {
        if let createRefusal { throw createRefusal }
        tree[parentPath, default: []].append(name)
        tree[parentPath + "/" + name] = []
        return name
    }
}

/// A Linux computer where the link `/srv/app` is missing from the list, as `browse.rs` leaves out links it had no time to check.
private struct LinuxFolders: ProjectFolderBrowsingClient {
    func browse(environmentID: String, partialPath: String) async throws -> ProjectFolderListing {
        switch partialPath {
        case "/srv/app/": ProjectFolderListing(parentPath: "/srv/app", entries: [])
        case "/srv": ProjectFolderListing(parentPath: "/", entries: [ProjectFolderBrowseEntry(name: "srv", fullPath: "/srv")])
        case "/srv/app": ProjectFolderListing(parentPath: "/srv", entries: [ProjectFolderBrowseEntry(name: "App", fullPath: "/srv/App")])
        default: throw ProjectFolderBrowseFailure(failure: "read_directory_failed", pathMissing: true, message: "")
        }
    }

    func createFolder(environmentID: String, parentPath: String, name: String) async throws -> String { name }
}

/// Build 33: Choose project > Folder path shows the folders of the computer.
@MainActor
final class Build33FolderBrowserTests: XCTestCase {
    private let mac = MacFolders()
    private static let projects = "/Users/jun/Developer/new/700_projects"

    private func browser(isListed: Bool = true) -> NewTaskFolderBrowserModel {
        NewTaskFolderBrowserModel(client: mac, environmentID: "env", machine: "Mac Studio", isListed: isListed, debounce: .zero)
    }

    private func opened(_ path: String = "~") async -> NewTaskFolderBrowserModel {
        let model = browser()
        await model.start()
        if path != "~" { await model.open(path) }
        return model
    }

    private func type(_ text: String, in model: NewTaskFolderBrowserModel) async {
        model.query = text
        await model.lookup?.value
    }

    // MARK: - Folders

    func testItOpensInTheHomeFolder() async {
        let model = await opened()
        XCTAssertEqual(model.current?.parentPath, "/Users/jun")
        XCTAssertEqual(model.folders.map(\.name), ["Desktop", "Developer", "Documents"], "hidden folders stay hidden")
        XCTAssertEqual(model.crumbs.map(\.name), ["~"])
        XCTAssertEqual(model.place?.name, "jun")
        XCTAssertNil(model.problem)
    }

    func testAFolderOpensAndTheParentGoesBack() async {
        let model = await opened()
        await model.open(model.folders[1].fullPath)
        XCTAssertEqual(model.current?.parentPath, "/Users/jun/Developer")
        await model.open("/Users/jun/Developer/new")
        XCTAssertEqual(model.crumbs.map(\.name), ["~", "Developer", "new"])
        XCTAssertEqual(model.crumbs.map(\.path), ["/Users/jun", "/Users/jun/Developer", "/Users/jun/Developer/new"])
        for expected in ["/Users/jun/Developer", "/Users/jun", "/Users", "/"] {
            guard let parent = model.parent else { return XCTFail("no parent above \(expected)") }
            await model.open(parent)
            XCTAssertEqual(model.current?.parentPath, expected)
        }
        XCTAssertNil(model.parent)
        XCTAssertEqual(model.crumbs.map(\.name), ["/"])
    }

    func testTheLastFolderTappedWins() async {
        let model = await opened()
        await mac.hold("/Users/jun/Desktop/")
        let slow = Task { await model.open("/Users/jun/Desktop") }
        await mac.waitUntilHeld()
        await model.open("/Users/jun/Developer")
        await mac.release()
        await slow.value
        XCTAssertEqual(model.current?.parentPath, "/Users/jun/Developer")
        XCTAssertNil(model.problem)
        XCTAssertFalse(model.isLoading)
    }

    func testTextTypedWhileAFolderOpensStays() async {
        let model = browser()
        await mac.hold("~/")
        let start = Task { await model.start() }
        await mac.waitUntilHeld()
        model.query = "dev"
        await mac.release()
        await start.value
        XCTAssertEqual(model.query, "dev")
        XCTAssertEqual(model.folders.map(\.name), ["Developer"])
    }

    // MARK: - Search

    func testANameFiltersTheOpenFolderInAnyCase() async {
        let model = await opened(Self.projects)
        let before = await mac.log().count
        await type("CLI-J", in: model)
        XCTAssertEqual(model.folders.map(\.name), ["cli-jaw"])
        await type("cli", in: model)
        XCTAssertEqual(Set(model.folders.map(\.name)), ["cli-jaw", "CLI-tools"])
        XCTAssertEqual(model.place?.path, Self.projects, "a filter does not choose a folder")
        let after = await mac.log().count
        XCTAssertEqual(after, before, "the open folder is searched on the phone")
        await type("nothing", in: model)
        XCTAssertEqual(model.absence, .noMatch("nothing"))
    }

    func testReturnOpensTheOnlyMatch() async {
        let model = await opened(Self.projects)
        await type("jaw", in: model)
        await model.submit()
        XCTAssertEqual(model.current?.parentPath, Self.projects + "/cli-jaw")
        XCTAssertEqual(model.query, "")
        await model.open(Self.projects)
        await type("cli", in: model)
        await model.submit()
        XCTAssertEqual(model.current?.parentPath, Self.projects, "two folders match")
    }

    // MARK: - Paths

    func testAPathSuggestsItsFoldersInAnyCase() async {
        let model = await opened()
        for (typed, names) in [
            ("~/dev", ["Developer"]), ("/users/JUN/Dev", ["Developer"]), ("~/Developer/new/", ["600_notes", "700_projects"]),
            ("~", ["Desktop", "Developer", "Documents"]), ("Developer/ne", ["new"]), ("~/.s", [".ssh"]),
        ] {
            await type(typed, in: model)
            XCTAssertEqual(model.folders.map(\.name), names, typed)
            XCTAssertNil(model.problem, typed)
            XCTAssertNil(model.parent, "the list shows another folder than the open one")
        }
    }

    func testMoreLettersInOneFolderAskOnce() async {
        let model = await opened()
        let before = await mac.log().count
        for typed in ["~/Developer/new/7", "~/Developer/new/70", "~/Developer/new/700"] { await type(typed, in: model) }
        XCTAssertEqual(model.folders.map(\.name), ["700_projects"])
        let after = await mac.log().count
        XCTAssertEqual(after - before, 1)
    }

    func testASuggestionOpensItsFolder() async {
        let model = await opened()
        await type("~/developer/new/700", in: model)
        await model.open(model.folders[0].fullPath)
        XCTAssertEqual(model.query, "")
        XCTAssertEqual(model.folders.map(\.name), ["cli-jaw", "CLI-tools", "website"])
    }

    func testThePathOfTheOpenFolderCanBeEdited() async {
        let model = await opened("/Users/jun/Developer")
        model.editPath()
        await model.lookup?.value
        XCTAssertEqual(model.query, "/Users/jun/Developer/")
        XCTAssertEqual(model.folders.map(\.name), ["goat2", "new"])
        XCTAssertEqual(model.place?.path, "/Users/jun/Developer")
    }

    func testAPathBelowAMissingFolderSaysSo() async {
        let model = await opened()
        await type("~/Nope/x", in: model)
        XCTAssertEqual(model.problem, .missing("~/Nope"))
        XCTAssertNil(model.absence, "the message is enough")
        await type("~/Dev", in: model)
        XCTAssertNil(model.problem)
    }

    // MARK: - Start here

    func testTheOwnersPathStartsUnderItsRealName() async {
        let model = await opened()
        await type("~/developer/new/700_projects/cli-jaw", in: model)
        XCTAssertEqual(model.place?.name, "cli-jaw")
        let path = await model.confirm()
        XCTAssertEqual(path, Self.projects + "/cli-jaw")
        XCTAssertNil(model.problem)
    }

    func testTheOpenFolderStarts() async {
        let model = await opened(Self.projects)
        let path = await model.confirm()
        XCTAssertEqual(path, Self.projects)
    }

    /// Start here can be tapped before the suggestions arrive.
    func testAPathStartsWithoutItsSuggestions() async {
        let model = await opened()
        model.query = "~/Developer/goat2/"
        let path = await model.confirm()
        XCTAssertEqual(path, "/Users/jun/Developer/goat2")
    }

    func testAMissingFolderIsNotAccepted() async {
        let model = await opened()
        await type("~/Developer/cli-jaw", in: model)
        let path = await model.confirm()
        XCTAssertNil(path)
        XCTAssertEqual(model.problem, .missing("~/Developer/cli-jaw"))
        XCTAssertNil(model.absence, "it is said once")
        XCTAssertFalse(model.isConfirming)
        model.query = "~/Developer/goat2"
        XCTAssertNil(model.problem, "typing clears the message")
    }

    func testAFolderThatIsGoneIsNoticed() async {
        let model = await opened("/Users/jun/Developer/goat2")
        await mac.remove("/Users/jun/Developer/goat2")
        let path = await model.confirm()
        XCTAssertNil(path)
        XCTAssertEqual(model.problem, .missing("/Users/jun/Developer/goat2"))
    }

    func testACaseSensitiveComputerKeepsTheFolderThatWasTyped() async {
        let model = NewTaskFolderBrowserModel(client: LinuxFolders(), environmentID: "env", machine: "Linux", debounce: .zero)
        model.query = "/srv/app"
        let path = await model.confirm()
        XCTAssertEqual(path, "/srv/app")
    }

    /// The folder below the button cannot change while the computer checks it.
    func testNothingMovesWhileTheFolderIsChecked() async {
        let model = await opened(Self.projects)
        await mac.hold(Self.projects + "/")
        let check = Task { await model.confirm() }
        await mac.waitUntilHeld()
        XCTAssertFalse(model.canCreateFolder)
        await model.open("/Users/jun")
        model.editPath()
        XCTAssertEqual(model.place?.path, Self.projects)
        XCTAssertEqual(model.query, "")
        await mac.release()
        let path = await check.value
        XCTAssertEqual(path, Self.projects)
    }

    func testTwoNamesThatDifferOnlyInCaseAreKeptApart() {
        let entries = ["Goat", "goat"].map { ProjectFolderBrowseEntry(name: $0, fullPath: "/" + $0) }
        XCTAssertEqual(NewTaskFolderBrowserModel.entry(named: "goat", in: entries)?.name, "goat")
        XCTAssertNil(NewTaskFolderBrowserModel.entry(named: "GOAT", in: entries))
    }

    // MARK: - A computer that is away, or shows nothing

    func testAnOfflineComputerCanBeTriedAgain() async {
        await mac.fail(GoatCoreError.environmentOffline(environmentID: "env"))
        let model = await opened()
        XCTAssertEqual(model.problem, .offline)
        XCTAssertEqual(model.absence, .notReached)
        XCTAssertNil(model.place)
        await mac.fail(nil)
        await model.tryAgain()
        XCTAssertNil(model.problem)
        XCTAssertEqual(model.crumbs.map(\.name), ["~"])
    }

    func testTryAgainKeepsTheTypedPath() async {
        let model = await opened()
        await mac.fail(GoatCoreError.environmentOffline(environmentID: "env"))
        await type("~/Developer/new/7", in: model)
        XCTAssertEqual(model.absence, .notReached)
        await mac.fail(nil)
        await model.tryAgain()
        XCTAssertEqual(model.query, "~/Developer/new/7")
        XCTAssertEqual(model.folders.map(\.name), ["700_projects"])
        XCTAssertNil(model.problem)
    }

    func testAComputerThatShowsNoFoldersTakesAFullPath() async {
        let model = browser(isListed: false)
        await model.start()
        for (typed, expected, problem) in [
            ("/srv/cli-jaw/", "/srv/cli-jaw", nil), ("~/cli-jaw", "~/cli-jaw", nil), ("cli-jaw", nil, .notAbsolute),
        ] as [(String, String?, NewTaskFolderBrowserModel.Problem?)] {
            model.query = typed
            let path = await model.confirm()
            XCTAssertEqual(path, expected, typed)
            XCTAssertEqual(model.problem, problem, typed)
        }
        let asked = await mac.log()
        XCTAssertEqual(asked, [])
    }

    func testAPhoneThatMayNotReadFoldersFallsBackToAPath() async {
        await mac.fail(ProjectFolderBrowseFailure(failure: "not_authorized", pathMissing: false, message: ""))
        let model = await opened()
        XCTAssertFalse(model.isListed)
        XCTAssertNil(model.problem)
    }

    // MARK: - New folder

    func testANewFolderIsMadeAndOpened() async {
        let model = await opened(Self.projects)
        await type("rocket", in: model)
        XCTAssertEqual(model.suggestedFolderName, "rocket")
        await model.createFolder(named: " rocket ")
        XCTAssertEqual(model.current?.parentPath, Self.projects + "/rocket")
        XCTAssertEqual(model.absence, .empty)
        let path = await model.confirm()
        XCTAssertEqual(path, Self.projects + "/rocket")
    }

    func testARefusedNewFolderSaysWhy() async {
        let model = await opened(Self.projects)
        await model.createFolder(named: "a/b")
        XCTAssertEqual(model.problem, .notCreated("invalid_name"))
        await mac.refuseCreate("protected_location")
        await model.createFolder(named: "x")
        XCTAssertEqual(model.problem, .notCreated("protected_location"))
        XCTAssertEqual(model.current?.parentPath, Self.projects)
    }

    // MARK: - The host's answers

    func testTheHostsReasonsReachTheBrowser() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: "env", nodeID: "node-env", displayName: "Studio", remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
            relays: [], direct: [], hostAddress: "", routeKindRaw: "tailscale_direct"
        )])
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        client.lock.withLock { client.socketIDByEnv["env"] = "sock"; client.connectionStatusByEnv["env"] = .online }
        bridge.rpcStructuredResponder = { method, _ in
            method == "browse_directory" ? (false, nil, "path_missing", "The folder does not exist.") : (false, nil, "already_exists", "")
        }
        let folders = LiveProjectFolderBrowsingClient(client: client)
        do {
            _ = try await folders.browse(environmentID: "env", partialPath: "~/gone/")
            XCTFail("no refusal")
        } catch let failure as ProjectFolderBrowseFailure {
            XCTAssertTrue(failure.pathMissing)
            XCTAssertEqual(failure.message, "The folder does not exist.")
        }
        do {
            _ = try await folders.createFolder(environmentID: "env", parentPath: "/w", name: "x")
            XCTFail("no refusal")
        } catch let refusal as ProjectFolderHostRefusal { XCTAssertEqual(refusal.reason, "already_exists") }
        bridge.rpcStructuredResponder = { _, _ in (true, #"{"directoryCreated":{"fullPath":"C:\\Users\\jun\\x"}}"#, nil, nil) }
        let created = try await folders.createFolder(environmentID: "env", parentPath: "C:\\Users\\jun", name: "x")
        XCTAssertEqual(created, "x")
    }

    // MARK: - The draft

    func testTheChosenFolderIsTheDraftsFolder() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("b33-browser-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let flow = NewTaskFlowStore(
            client: PreviewGoatCoreClient(), store: NewTaskDraftStore(fileURL: folder.appendingPathComponent("drafts.json"), scheduler: { _, work in work() })
        )
        await flow.loadContext()
        let outcome = await flow.startFromFolder(path: Self.projects + "/cli-jaw", environmentId: "mac-studio")
        guard case .opened(.thread(.draft(let draft))) = outcome else { return XCTFail("\(outcome)") }
        let record = try XCTUnwrap(flow.store.record(NewTaskFlowStore.draftID(for: draft)))
        XCTAssertEqual(flow.project(for: record)?.title, "cli-jaw")
        XCTAssertEqual(flow.project(for: record)?.workspaceRoot, Self.projects + "/cli-jaw")
    }

    // MARK: - Text

    func testEveryTextIsWrittenInEveryLanguage() {
        typealias L = NewTaskFolderBrowserL10n
        let plain: [(Locale?) -> String] = [
            L.title, L.placeholder, L.pathPlaceholder, L.clear, L.cancel, L.startHere, L.editPath, L.home, L.parentFolder, L.newFolder, L.folderName, L.create,
            L.loading,
            L.tryAgain, L.empty, L.emptyHint, L.noMatchHint, L.unreadable, L.offline, L.notAbsolute, L.folderExists, L.invalidName,
            L.protectedLocation, L.permissionDenied, L.folderNotCreated,
        ]
        let named: [(Locale?) -> String] = [
            { L.newFolderIn("jaw", locale: $0) }, { L.noMatch("jaw", locale: $0) }, { L.missing("jaw", locale: $0) }, { L.unlisted("jaw", locale: $0) },
        ]
        let languages = GoatSupportedLocale.allCases.filter { $0 != .en }.map(\.rawValue) + ["zh-Hant", "zh-TW"]
        for (index, text) in (plain + named).enumerated() {
            let english = text(Locale(identifier: "en"))
            for language in languages {
                let translated = text(Locale(identifier: language))
                XCTAssertFalse(translated.isEmpty)
                XCTAssertNotEqual(translated, english, language)
                if index >= plain.count { XCTAssertTrue(translated.contains("jaw"), "\(language): \(translated)") }
            }
        }
        XCTAssertEqual(L.startHere(locale: Locale(identifier: "ko")), "여기서 시작")
        XCTAssertEqual(L.title(locale: Locale(identifier: "zh-Hans")), "选择文件夹")
        XCTAssertEqual(L.title(locale: Locale(identifier: "zh-Hant")), "選擇資料夾")
        XCTAssertEqual(L.title(locale: Locale(identifier: "zh-HK")), "選擇資料夾")
    }

    // MARK: - Pictures

    func testWriteFolderBrowserSnapshots() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        #if canImport(UIKit)
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let language = GoatL10n.activeLocale
        defer { GoatL10n.setActiveLocale(language) }
        let home = await opened(), projects = await opened(Self.projects), filter = await opened(Self.projects), suggestions = await opened()
        let missing = await opened(), empty = await opened("/Users/jun/Developer/goat2"), unlisted = browser(isListed: false)
        await type("cli", in: filter)
        await type("~/de", in: suggestions)
        await type("~/Developer/cli-jaw", in: missing)
        _ = await missing.confirm()
        let states = [("home", home), ("projects", projects), ("filter", filter), ("path", suggestions), ("missing", missing), ("empty", empty), ("unlisted", unlisted)]
        let phone = CGSize(width: 393, height: 780)
        for code in ["en", "ko"] {
            GoatL10n.setActiveLocale(Locale(identifier: code))
            for (scheme, palette) in [(ColorScheme.light, GoatColorPalette.light), (.dark, .dark)] {
                for (name, model) in states {
                    try write(model, "\(name)-\(code)-\(scheme == .dark ? "dark" : "light")", phone, scheme, palette, to: directory)
                }
            }
        }
        try write(projects, "projects-ko-narrow", CGSize(width: 320, height: 568), .light, .light, to: directory)
        try write(projects, "projects-ko-ipad", CGSize(width: 704, height: 900), .dark, .dark, to: directory)
        try write(missing, "missing-ko-large-text", phone, .light, .light, textSize: .accessibility3, to: directory)
        #else
        throw XCTSkip("Snapshot rendering needs UIKit (run on an iOS Simulator)")
        #endif
    }

    #if canImport(UIKit)
    private func write(
        _ model: NewTaskFolderBrowserModel, _ name: String, _ size: CGSize, _ scheme: ColorScheme, _ palette: GoatColorPalette,
        textSize: DynamicTypeSize = .large, to directory: URL
    ) throws {
        let view = NewTaskFolderBrowserSheet(model: model, onCancel: {}, onStart: { _ in })
            .environment(\.goatPalette, palette).environment(\.colorScheme, scheme).environment(\.dynamicTypeSize, textSize)
        let controller = UIHostingController(rootView: view)
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        window.rootViewController = controller
        window.makeKeyAndVisible()
        defer { window.isHidden = true }
        controller.view.frame = window.bounds
        controller.view.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.4))
        // A window without a scene is black in drawHierarchy.
        let image = UIGraphicsImageRenderer(size: size).image { window.layer.render(in: $0.cgContext) }
        try XCTUnwrap(image.pngData()).write(to: directory.appendingPathComponent("b33-folder-\(name).png"))
    }
    #endif
}
