import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// RN resets the Settings environment filter when Settings closes (settings-environment-filter.tsx:71-90). The app
/// unmounts the Settings root on close and the scope is shared with pages, so a newly mounted Settings starts from
/// every connected environment, while a page pushed and popped inside one visit keeps it. SettingsTabRootView applies
/// settingsScopeSession; it cannot be hosted in the test agent (it reads the system notification permission, which
/// needs an app bundle), so these tests host the session modifier on a plain view.
@MainActor
final class SettingsScopeLifecycleTests: XCTestCase {
    private func pump(timeout: TimeInterval = 5, until condition: () -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while !condition(), Date() < deadline { RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02)) }
        return condition()
    }

    @MainActor
    private final class Host {
        #if canImport(UIKit)
        let controller: UIHostingController<AnyView>
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 200, height: 200))
        init(_ store: SettingsScopeStore) {
            controller = UIHostingController(rootView: AnyView(Color.clear.settingsScopeSession(store)))
        }
        func show() { window.rootViewController = controller; window.makeKeyAndVisible(); controller.view.layoutIfNeeded() }
        func hide() { window.rootViewController = nil; window.isHidden = true }
        #elseif canImport(AppKit)
        let hosting: NSHostingView<AnyView>
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 200, height: 200), styleMask: [.borderless], backing: .buffered, defer: false)
        init(_ store: SettingsScopeStore) {
            _ = NSApplication.shared
            hosting = NSHostingView(rootView: AnyView(Color.clear.settingsScopeSession(store)))
            hosting.frame = NSRect(x: 0, y: 0, width: 200, height: 200)
        }
        func show() { window.contentView = hosting; window.orderFront(nil); hosting.layoutSubtreeIfNeeded() }
        func hide() { window.contentView = nil; window.orderOut(nil) }
        #endif
    }

    private func narrow(_ store: SettingsScopeStore) {
        store.selection.toggleEnvironment("studio", connected: ["studio", "pi"], known: ["studio", "pi"])
    }

    func testANewlyMountedSettingsStartsFromEveryEnvironment() {
        let store = SettingsScopeStore()
        narrow(store)
        let host = Host(store)
        host.show()
        defer { host.hide() }
        XCTAssertTrue(pump { store.selection.selectedIDs == nil }, "the last Settings visit's environment filter carried over")
    }

    func testTheSameMountAppearingAgainKeepsTheScope() {
        let store = SettingsScopeStore()
        let host = Host(store)
        host.show()
        XCTAssertTrue(pump { store.selection.selectedIDs == nil })
        narrow(store)
        // A page pushed over Settings and popped again: the same view disappears and reappears.
        host.hide()
        host.show()
        defer { host.hide() }
        _ = pump(timeout: 0.5) { store.selection.selectedIDs == nil }
        XCTAssertEqual(store.selection.selectedIDs, ["pi"], "popping back to Settings must not reset the filter")
    }

    func testAnotherMountResetsAgain() {
        let store = SettingsScopeStore()
        let first = Host(store)
        first.show()
        XCTAssertTrue(pump { store.selection.selectedIDs == nil })
        narrow(store)
        first.hide()
        let second = Host(store)
        second.show()
        defer { second.hide() }
        XCTAssertTrue(pump { store.selection.selectedIDs == nil }, "closing and reopening Settings kept the filter")
    }
}
