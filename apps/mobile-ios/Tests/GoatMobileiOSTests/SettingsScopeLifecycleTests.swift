import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// RN resets the Settings environment filter when Settings closes (settings-environment-filter.tsx:71-90). The app
/// unmounts the Settings root on close, and the scope is shared with pages, so a newly mounted Settings has to start
/// from every connected environment instead of the last visit's selection.
@MainActor
final class SettingsScopeLifecycleTests: XCTestCase {
    private func pump(timeout: TimeInterval = 5, until condition: () -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while !condition(), Date() < deadline { RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02)) }
        return condition()
    }

    #if canImport(UIKit)
    /// Hosted in the app on the iOS Simulator: SettingsTabRootView reads the system notification permission, which
    /// needs an app bundle (a bare macOS xctest process has none).
    private func mount(_ store: SettingsScopeStore) -> () -> Void {
        let view = SettingsTabRootView(client: PreviewGoatCoreClient(),
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()), identity: .dev,
            scopeStore: store, onRoute: { _ in })
        let controller = UIHostingController(rootView: view)
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 402, height: 874))
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        controller.view.layoutIfNeeded()
        return { window.isHidden = true; window.rootViewController = nil }
    }
    #endif

    func testANewlyMountedSettingsStartsFromEveryEnvironment() throws {
        #if !canImport(UIKit)
        throw XCTSkip("Hosting Settings needs the iOS app host")
        #else
        let store = SettingsScopeStore()
        store.selection.toggleEnvironment("studio", connected: ["studio", "pi"], known: ["studio", "pi"])
        XCTAssertNotNil(store.selection.selectedIDs)
        let unmount = mount(store)
        defer { unmount() }
        XCTAssertTrue(pump { store.selection.selectedIDs == nil }, "the last Settings visit's environment filter carried over")
        #endif
    }

    func testTheScopeSetDuringAVisitStaysWhileSettingsIsMounted() throws {
        #if !canImport(UIKit)
        throw XCTSkip("Hosting Settings needs the iOS app host")
        #else
        let store = SettingsScopeStore()
        let unmount = mount(store)
        defer { unmount() }
        _ = pump(timeout: 1) { false } // let the first appear run
        store.selection.toggleEnvironment("studio", connected: ["studio", "pi"], known: ["studio", "pi"])
        _ = pump(timeout: 0.5) { false }
        XCTAssertEqual(store.selection.selectedIDs, ["pi"])
        #endif
    }
}
