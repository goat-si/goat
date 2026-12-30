import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Ways the app could end itself: a main-actor check on a background thread, an isolated deinit outside a task, a row index the model
/// no longer has, and a key that a computer sends twice.
@MainActor
final class CrashClassSweepTests: XCTestCase {
    private nonisolated static let env = "env-sweep"

    // MARK: - Released outside a task

    /// Lets go of the object in a plain main queue turn, as UIKit and SwiftUI do. An isolated deinit aborts there on iOS 26.0.
    private func releaseOutsideATask(_ make: @escaping @MainActor () -> AnyObject) {
        let released = expectation(description: "released")
        let watched = Watched()
        DispatchQueue.main.async {
            autoreleasepool { watched.object = make() }
            watched.waitUntilGone(turns: 50) { released.fulfill() }
        }
        wait(for: [released], timeout: 10)
        XCTAssertNil(watched.object, "nothing else may keep it")
    }

    @MainActor
    private final class Watched {
        weak var object: AnyObject?

        func waitUntilGone(turns: Int, then done: @escaping @MainActor () -> Void) {
            guard object != nil, turns > 0 else { return done() }
            DispatchQueue.main.async { self.waitUntilGone(turns: turns - 1, then: done) }
        }
    }

    func testTheReplayControlCanBeReleasedOutsideATask() {
        releaseOutsideATask { TerminalReplayControl { _ in } }
    }

    func testThePendingDraftListCanBeReleasedOutsideATask() {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        let store = NewTaskDraftStore(fileURL: folder.appendingPathComponent("drafts.json"))
        releaseOutsideATask { NewTaskPendingDraftList(store: store, open: { _ in }) }
        NotificationCenter.default.post(name: NewTaskDraftStore.errorDidChangeNotification, object: store)
    }

    #if os(iOS)
    func testTheWatchDriverCanBeReleasedOutsideATask() {
        releaseOutsideATask { WatchConnectivitySessionDriver() }
    }

    /// With a running surface, so the deinit has something to free.
    func testTheTerminalViewCanBeReleasedOutsideATask() {
        releaseOutsideATask {
            let view = GoatTerminalCoreView(frame: CGRect(x: 0, y: 0, width: 390, height: 300))
            view.autoFocus = false
            view.layoutIfNeeded()
            XCTAssertNotNil(view.surface)
            return view
        }
    }
    #endif

    // MARK: - Rows the model no longer has

    func testARowPastTheEndOfItsListIsAnswered() {
        let folders = ["a", "a", "b"]
        XCTAssertEqual(folders.indices.map { folders.startsGroup(at: $0) { $0 } }, [true, false, true])
        XCTAssertFalse(folders.startsGroup(at: 3) { $0 })
        XCTAssertFalse(folders.startsGroup(at: 40) { $0 })
        XCTAssertTrue([String]().startsGroup(at: 0) { $0 })
    }

    // MARK: - A key sent twice

    private nonisolated static let twoOfOneMember = #"[{"memberId":"m1","alias":"old","active":true},{"memberId":"m1","alias":"new","active":true}]"#

    func testABoardThatNamesAMemberTwiceIsReadAndUpdated() throws {
        let read = try XCTUnwrap(MobileWireBoardProjector.projectBoardReadResult(
            rawJSON: #"{"boardId":"brd_1","epoch":"e","highWater":1,"events":[{"eventId":"ev1","seq":1,"kind":"progress","text":"Hi","author":{"kind":"member","memberId":"m1"}}],"members":\#(Self.twoOfOneMember)}"#,
            threadID: "thr"
        ))
        XCTAssertEqual(read.snapshot.posts.map(\.authorName), ["@new"])
        XCTAssertEqual(read.snapshot.members.map(\.alias), ["new"])

        let broker = LiveBoardEventBroker()
        broker.recordSnapshot(environmentID: Self.env, snapshot: read.snapshot.with(members: [
            ThreadBoardMember(id: "m1", alias: "old"), ThreadBoardMember(id: "m1", alias: "new"),
        ]))
        broker.recordBoardUpdate(
            environmentID: Self.env,
            rawJSON: #"{"type":"board_update","boardId":"brd_1","update":{"type":"event","event":{"eventId":"ev2","seq":2,"kind":"done","text":"Done","author":{"kind":"member","memberId":"m1"}}}}"#
        )
        let updated = try XCTUnwrap(broker.cachedSnapshot(environmentID: Self.env, boardID: "brd_1"))
        XCTAssertEqual(updated.posts.last?.id, "ev2")
        XCTAssertEqual(updated.posts.last?.authorName, "@new")
    }

    /// The stateful projector refuses these short events and members, so the wire projector reads the board.
    func testABoardThatNamesAMemberTwiceIsFetched() async throws {
        let wire = try await Build22BoardAndTerminalParityTests().makeWire { name, _ in
            let result: String? = switch name {
            case "members": #"{"boardId":"brd_thr-owner","members":\#(Self.twoOfOneMember)}"#
            case "read": #"{"boardId":"brd_thr-owner","epoch":"e","highWater":1,"events":[{"eventId":"ev1","seq":1,"kind":"progress","text":"Hi","author":{"kind":"member","memberId":"m1"}}]}"#
            default: nil
            }
            return result.map { (true, #"{"boardAction":{"action":"\#(name)","result":\#($0)}}"#, nil, nil) }
        }
        let board = try await wire.service.fetchBoard(
            threadID: HostScopedThreadID.format(environmentID: Build22BoardAndTerminalParityTests.env, threadID: "thr-owner")
        )
        XCTAssertEqual(board.posts.map(\.authorName), ["@new"])
        XCTAssertEqual(board.members.map(\.alias), ["new"], "a later post takes its name from here")
    }

    func testAMachineListedTwiceTakesTheNextChange() throws {
        let machine: [String: Any] = ["nodeId": "n1", "name": "Old", "status": ["state": "online"]]
        var renamed = machine
        renamed["name"] = "New"
        let listed = try XCTUnwrap(LiveGoatCoreClientBotSettingsStore.parseFleetPeers(
            from: ["type": "fleet", "snapshot": ["machines": [machine, renamed]]], existing: []
        ))
        let changed = LiveGoatCoreClientBotSettingsStore.parseFleetPeers(from: ["type": "fleet_delta", "updated": [], "removed": []], existing: listed)
        XCTAssertEqual(changed?.map(\.name), ["New"])
    }

    func testADeviceListedTwiceKeepsTheLatest() {
        let broker = LivePreviewRelayBroker()
        broker.recordDeviceSnapshot(environmentID: Self.env, devices: ["Old", "New"].map {
            DeviceSummaryRecord(hostId: "h", id: "d", platform: .ios, name: $0, version: "26", booted: true, physical: false)
        })
        let key = ThreadDevicePreviews.key(hostId: "h", deviceId: "d")
        XCTAssertEqual(broker.cachedDevice(environmentID: Self.env, deviceKey: key)?.name, "New")
    }

    func testAMemoryFileListedTwiceKeepsOne() {
        let store = GoatMemoryRustStore(environmentID: Self.env)
        store.hydrate(files: [1, 2].map { HostMemoryFileEntry(path: "a.md", bytes: $0) }, incomplete: false, incompleteReason: nil)
        XCTAssertEqual(store.cachedEntryCount, 1)
    }

    // MARK: - A number that is too large

    /// 2^63 is a whole number that Double(Int.max) equals and Int cannot hold.
    func testAnArtifactVersionPastTheLargestIntIsNone() throws {
        let output = #"{"artifact":{"artifactId":"art_1","title":"A"},"version":{"version":9223372036854775808}}"#
        let result = try XCTUnwrap(GoatTurnArtifactProjector.parseArtifactResult(from: output))
        XCTAssertEqual(result.artifactId, "art_1")
        XCTAssertNil(result.version)
    }

    /// The version after the expected one is shown while the output does not say which it became.
    func testAnExpectedArtifactVersionWithoutANextOneIsNone() throws {
        let items = GoatTurnArtifactProjector.collectByRun(activities: [GoatTurnToolActivity(
            sourceItemId: "i1", runId: "r1", toolName: "goat_artifact_update",
            inputJSON: #"{"artifactId":"art_1","expectedVersion":9223372036854775807}"#, outputJSON: #""{\"isError\":true}""#
        )])
        XCTAssertNil(try XCTUnwrap(items["r1"]?.first).version)
    }

    func testANumberInTextFitsAnIntOrIsNone() {
        XCTAssertEqual(LiveGoatCoreClientProjections.uint64Value("9223372036854775807").map { Int($0) }, Int.max)
        XCTAssertNil(LiveGoatCoreClientProjections.uint64Value("9223372036854775808").map { Int($0) })
    }

    /// The Swift path, which reads a frame that the Rust projection refuses.
    func testAFoldedTurnNumberPastItsRangeIsZero() throws {
        let frame = #"{"type":"thread_caught_up","threadId":"t","foldedTurns":[{"runId":"r","turnIndex":4294967296,"omittedItems":4294967296}]}"#
        let turn = try XCTUnwrap(MobileWireFeedBridge.projectThreadCaughtUp(rawJSON: frame)?.foldedTurns.first)
        XCTAssertEqual(turn.turnIndex, 0)
        XCTAssertEqual(turn.omittedItems, 0)
    }

    /// The host sends these two as text, over the whole UInt64 range.
    func testAPoolOwnerKeepsItsLargeCounters() {
        let store = LiveHostCatalogStore()
        let owner = ["phase": "ready", "nodeId": "n", "generation": "18446744073709551615", "rosterRevision": "18446744073709551614"]
        XCTAssertTrue(store.updatePoolOwner(from: ["poolOwner": owner], environmentID: Self.env))
        XCTAssertEqual(store.poolOwner(for: Self.env)?.generation, .max)
        XCTAssertEqual(store.poolOwner(for: Self.env)?.rosterRevision, .max - 1)
    }

    // MARK: - Kept that way

    /// SwiftUI may run the transform off the main thread, where a closure that belongs to the main actor ends the app. The compiler
    /// does not say so, because the parameter is not declared Sendable. The thread feed has its own change and its own test.
    func testScrollTransformsAndDeinitsStayOffTheMainActor() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources")
        let files = try XCTUnwrap(FileManager.default.enumerator(at: root, includingPropertiesForKeys: nil))
        var transforms = 0
        for case let file as URL in files where file.pathExtension == "swift" && file.lastPathComponent != "ThreadFeedScrollView.swift" {
            for line in try String(contentsOf: file, encoding: .utf8).split(separator: "\n") {
                let code = line.drop { $0 == " " }
                guard !code.hasPrefix("//") else { continue }
                XCTAssertFalse(code.hasPrefix("isolated deinit"), file.lastPathComponent)
                guard code.contains("onScrollGeometryChange(for:") else { continue }
                transforms += 1
                XCTAssertTrue(code.contains("{ @Sendable "), "\(file.lastPathComponent): \(code)")
            }
        }
        XCTAssertGreaterThanOrEqual(transforms, 5)
    }

    /// The system calls these off the main thread too, or does not say that it will not.
    func testSystemCallbacksStayOffTheMainActor() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/Features")
        for (path, call) in [
            ("Library/Projects/MobileLoginBrowser.swift", "ASWebAuthenticationSession(url:"),
            ("Settings/Bot/SettingsChannelAuthorization.swift", "ASWebAuthenticationSession(url:"),
            ("Threads/Detail/ThreadOpenViews.swift", ".containerRelativeFrame("),
            ("Adaptive/SceneState.swift", "activateSceneSession(for:"),
        ] {
            let lines = try String(contentsOf: root.appendingPathComponent(path), encoding: .utf8).split(separator: "\n")
                .filter { $0.contains(call) && $0.contains("{") }
            XCTAssertFalse(lines.isEmpty, path)
            for line in lines { XCTAssertTrue(line.contains("{ @Sendable "), "\(path): \(line)") }
        }
    }
}
