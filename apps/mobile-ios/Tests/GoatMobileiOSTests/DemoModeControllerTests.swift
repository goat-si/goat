import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class DemoModeControllerTests: XCTestCase {
    private var support: URL!
    private var suite: String!
    private var defaults: UserDefaults!

    override func setUp() async throws {
        suite = "demo-mode-controller-\(UUID().uuidString)"
        defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        support = FileManager.default.temporaryDirectory.appendingPathComponent(suite, isDirectory: true)
        try FileManager.default.createDirectory(at: support, withIntermediateDirectories: true)
    }

    override func tearDown() async throws {
        defaults.removePersistentDomain(forName: suite)
        try? FileManager.default.removeItem(at: support)
    }

    private var storage: DemoModeStorageGuard { DemoModeStorageGuard(defaults: defaults, domain: suite, support: support) }

    private func makeController(
        released: @escaping @MainActor (Set<String>) async -> Void = { _ in }, reload: @escaping @MainActor () -> Void = {}
    ) -> DemoModeController {
        DemoModeController(storage: storage, stores: DemoModeSharedStores(release: released, reload: reload), retryDelay: .zero)
    }

    func testTheWayOutRestoresTheStorageAndOpensPairingOnce() async throws {
        var released: Set<String> = [], hadDemoValueAtReload: Bool?
        let defaults = try XCTUnwrap(defaults)
        let controller = makeController(released: { released = $0 }, reload: { hadDemoValueAtReload = defaults.object(forKey: "goat.demo-only") != nil })
        XCTAssertTrue(controller.enter())
        XCTAssertEqual(controller.phase, .active)
        defaults.set("demo", forKey: "goat.demo-only")

        controller.exit()
        XCTAssertEqual(controller.phase, .leaving, "the storage waits until the demo's screens are gone")
        XCTAssertNotNil(defaults.object(forKey: "goat.demo-only"))
        await controller.finishLeaving()

        XCTAssertEqual(controller.phase, .off)
        XCTAssertNil(controller.client)
        XCTAssertNil(defaults.object(forKey: "goat.demo-only"))
        XCTAssertEqual(released, DemoModeFixtures.machineIDs)
        XCTAssertEqual(hadDemoValueAtReload, false, "the stores read the storage after it was put back")
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: support.path), [])
        XCTAssertTrue(controller.takePairingRequest())
        XCTAssertFalse(controller.takePairingRequest())
    }

    func testAPairingLinkDuringTheDemoIsKeptForTheRealShell() async throws {
        let controller = makeController(), link = try XCTUnwrap(URL(string: "goat2-native://pair/x"))
        controller.enter()
        controller.exit(link: link)
        await controller.finishLeaving()
        XCTAssertFalse(controller.takePairingRequest(), "the link opens its own page")
        XCTAssertEqual(controller.takePendingLink(), link)
        XCTAssertNil(controller.takePendingLink())
    }

    func testWithoutACopyOfTheStorageTheDemoDoesNotStart() {
        let controller = DemoModeController(storage: nil)
        XCTAssertFalse(controller.enter())
        XCTAssertEqual(controller.phase, .off)
    }

    /// The real app must not go on over the demo's storage: a later restore would replace what the person did in between.
    func testAFailedRestoreHoldsTheRealAppUntilItWorks() async throws {
        defaults.set("real", forKey: "goat.value")
        let controller = makeController()
        controller.enter()
        defaults.set("demo", forKey: "goat.value")
        let copy = storage.session.appendingPathComponent("defaults.plist"), moved = support.appendingPathComponent("moved.plist")
        try FileManager.default.moveItem(at: copy, to: moved)
        controller.exit()
        await controller.finishLeaving()
        XCTAssertEqual(controller.phase, .leaving)
        XCTAssertTrue(controller.restoreFailed)
        XCTAssertFalse(controller.takePairingRequest())
        XCTAssertFalse(controller.enter())

        let nextLaunch = makeController()
        nextLaunch.recoverAtLaunch()
        XCTAssertEqual(nextLaunch.phase, .leaving, "also after a restart")

        try FileManager.default.moveItem(at: moved, to: copy)
        await controller.finishLeaving()
        XCTAssertEqual(controller.phase, .off)
        XCTAssertFalse(controller.restoreFailed)
        XCTAssertEqual(defaults.string(forKey: "goat.value"), "real")
    }

    /// Each window asks for the end of the demo, and it happens once.
    func testSeveralWindowsLeaveOnce() async throws {
        var releases = 0, reloads = 0
        let controller = makeController(released: { _ in releases += 1; await Task.yield() }, reload: { reloads += 1 })
        controller.enter()
        controller.exit(link: try XCTUnwrap(URL(string: "goat2-native://pair/x")))
        async let first: Void = controller.finishLeaving()
        async let second: Void = controller.finishLeaving()
        _ = await (first, second)
        XCTAssertEqual([releases, reloads], [1, 1])
        XCTAssertNotNil(controller.takePendingLink())
        XCTAssertFalse(controller.takePairingRequest(), "a second window does not open pairing")
    }

    /// The stores that write later on their own, around a real restore of their files.
    func testTheDraftStoresNeverWriteTheDemoAgain() async throws {
        let threads = support.appendingPathComponent("composer-drafts/drafts.json"), tasks = support.appendingPathComponent("new-task-drafts/drafts.json")
        let composer = ComposerDraftStore(fileURL: threads, scheduler: { _, _ in }), newTask = NewTaskDraftStore(fileURL: tasks, scheduler: { _, _ in })
        let real = ComposerDraftStore.key(environmentID: "real", threadID: "t"), demo = ComposerDraftStore.key(environmentID: DemoModeFixtures.studioID, threadID: "t")
        composer.setDraft("real", attachments: [], for: real)
        composer.flush()
        newTask.setLastThreadProject(NewTaskProjectRef(environmentId: "real", projectId: "p"))
        newTask.flush()

        let controller = makeController(
            released: { _ in composer.pauseWrites(); newTask.pauseWrites(); composer.flush(); newTask.flush() },
            reload: { composer.reloadAndResumeWrites(); newTask.reloadAndResumeWrites() }
        )
        controller.enter()
        composer.setDraft("demo", attachments: [], for: demo)
        composer.flush()
        newTask.setLastThreadProject(NewTaskProjectRef(environmentId: DemoModeFixtures.studioID, projectId: "demo"))
        controller.exit()
        await controller.finishLeaving()

        composer.flush()
        newTask.flush()
        XCTAssertEqual(composer.draft(for: real)?.text, "real")
        XCTAssertNil(composer.draft(for: demo))
        XCTAssertEqual(newTask.lastThreadProject?.environmentId, "real")
        for file in [threads, tasks] { XCTAssertFalse(try String(contentsOf: file, encoding: .utf8).contains(DemoModeFixtures.studioID)) }
    }

    /// What was typed a moment before the demo is part of the copy.
    func testUnsavedDraftsAreSavedBeforeTheCopy() async throws {
        let file = support.appendingPathComponent("composer-drafts/drafts.json")
        let composer = ComposerDraftStore(fileURL: file, scheduler: { _, _ in }), key = ComposerDraftStore.key(environmentID: "real", threadID: "t")
        composer.setDraft("typed just now", attachments: [], for: key)
        let stores = DemoModeSharedStores(
            save: { composer.flushAndWait() }, release: { _ in composer.pauseWrites() }, reload: { composer.reloadAndResumeWrites() }
        )
        let controller = DemoModeController(storage: storage, stores: stores, retryDelay: .zero)
        controller.enter()
        controller.exit()
        await controller.finishLeaving()
        XCTAssertEqual(composer.draft(for: key)?.text, "typed just now")
    }
}
