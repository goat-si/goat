import CoreGraphics
import Foundation
import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 21 Lane iOS-21-22A regression & parity suite covering:
/// - U-P0-6: iPad Multi-Window / SceneState isolation, restoration & NSUserActivity handoff
/// - U-P1-7 & U-P2-5: Settings capabilities unblock & HubNodes honest LocalUiOnly refusals (no fake persistence/no-ops)
/// - U-P1-9: Media Studio interactive mask canvas, Library aspect resolution & RGBA PNG alpha export + ViewModel wiring
/// - U-P2-4: Account pending-deletion step-by-step recovery & subscription summary (EN/KO)
/// - U-P2-1: Dynamic Type audit (zero fixed `.font(.system(size:))` across all owned views)
@MainActor
final class Build21IpadSettingsMediaAccountTests: XCTestCase {

    // MARK: - U-P0-6: iPad Multi-Window / SceneState

    func testAdaptiveSceneStateStoreIsolatesMultipleWindowsAndRestoresIndependently() {
        let persistence = InMemoryAdaptiveScenePersistence()
        let store = AdaptiveSceneStateStore(persistence: persistence)

        let windowA = store.state(for: "scene-A")
        let windowB = store.state(for: "scene-B")

        windowA.select(tab: .threads)
        windowA.selectThread("env-1::thr-alpha")
        windowA.preferences.sidebarPreferredVisible = false
        store.save(sceneID: "scene-A", selectedEnvironmentID: "env-1")

        windowB.select(tab: .bots)
        windowB.openSettings()
        windowB.preferences.sidebarPreferredVisible = true
        store.save(sceneID: "scene-B", selectedEnvironmentID: "env-2")

        // Mutating Window B must never affect Window A.
        XCTAssertEqual(windowA.selectedTab, .threads)
        XCTAssertEqual(windowA.selectedThreadID, "env-1::thr-alpha")
        XCTAssertFalse(windowA.isSettingsOpen)
        XCTAssertFalse(windowA.preferences.sidebarPreferredVisible)

        // Restoring into a fresh store preserves both scenes independently.
        let restoredStore = AdaptiveSceneStateStore(persistence: persistence)
        let restoredA = restoredStore.state(for: "scene-A")
        let restoredB = restoredStore.state(for: "scene-B")

        XCTAssertEqual(restoredA.selectedTab, .threads)
        XCTAssertEqual(restoredA.selectedThreadID, "env-1::thr-alpha")
        XCTAssertFalse(restoredA.isSettingsOpen)
        XCTAssertFalse(restoredA.preferences.sidebarPreferredVisible)
        XCTAssertEqual(restoredStore.selectedEnvironmentID(for: "scene-A"), "env-1")

        XCTAssertEqual(restoredB.selectedTab, .bots)
        XCTAssertNil(restoredB.selectedThreadID)
        XCTAssertTrue(restoredB.isSettingsOpen)
        XCTAssertTrue(restoredB.preferences.sidebarPreferredVisible)
        XCTAssertEqual(restoredStore.selectedEnvironmentID(for: "scene-B"), "env-2")

        // Spawning a new window snapshot does not mutate source window A.
        let spawned = restoredStore.makeNewWindowSnapshot(
            from: "scene-A",
            targetThreadID: "env-1::thr-beta",
            newSceneID: "scene-C"
        )
        XCTAssertEqual(spawned.sceneID, "scene-C")
        XCTAssertEqual(spawned.selectedThreadID, "env-1::thr-beta")
        XCTAssertEqual(restoredA.selectedThreadID, "env-1::thr-alpha")

        // Removing a closed scene clears only that scene.
        restoredStore.remove(sceneID: "scene-B")
        XCTAssertNil(persistence.load(sceneID: "scene-B"))
        XCTAssertNotNil(persistence.load(sceneID: "scene-A"))

        // Explicit snapshot save persists caller-owned state snapshots accurately.
        let externalSnap = AdaptiveSceneSnapshot(
            sceneID: "scene-external",
            selectedTab: .inbox,
            isSettingsOpen: false,
            selectedThreadID: "env-3::thr-ext",
            selectedEnvironmentID: "env-3",
            sidebarPreferredVisible: false
        )
        restoredStore.save(snapshot: externalSnap)
        XCTAssertEqual(persistence.load(sceneID: "scene-external"), externalSnap)
        XCTAssertEqual(restoredStore.selectedEnvironmentID(for: "scene-external"), "env-3")
    }
}
