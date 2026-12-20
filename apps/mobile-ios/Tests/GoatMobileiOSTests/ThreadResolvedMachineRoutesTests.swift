import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// P14C-02: Queue, the device and browser previews, and a side chat open on the machine the thread resolved to, also
/// when the route that opened the thread named none (RN ThreadDetailScreen.tsx:333-361,1658-1665).
@MainActor
final class ThreadResolvedMachineRoutesTests: XCTestCase {
    private let unnamed = GoatThreadRef(environmentId: "", threadId: "t1")
    private let resolved = GoatThreadRef(environmentId: "mac-studio", threadId: "t1")

    private func navigator(_ names: [GoatRouteName]) -> GoatNavigator {
        let registry = GoatDestinationRegistry()
        for name in names { registry.register(name) { _ in Text(name.rawValue) } }
        return GoatNavigator(registry: registry, onUnregisteredRoute: { _ in })
    }

    private func opened(_ nav: GoatNavigator) -> GoatRoute? { nav.presentations.last?.root ?? nav.path.last }

    func testQueueAndPreviewsOpenOnTheResolvedMachine() {
        let nav = navigator([.threadQueue, .threadDevicePreview, .threadBrowserPreview])
        let floating = ThreadChromeDestinations.routed(through: nav, thread: unnamed).floating
        floating.openQueue?("mac-studio")
        XCTAssertEqual(opened(nav), .threadQueue(resolved))
        nav.dismissPresentation()
        floating.openDevicePreview?("mac-studio")
        XCTAssertEqual(opened(nav), .threadDevicePreview(resolved))
        nav.dismissPresentation()
        floating.openBrowserPreview?("mac-studio")
        XCTAssertEqual(opened(nav), .threadBrowserPreview(resolved))
    }

    func testASideChatOpensOnTheResolvedMachine() {
        let nav = navigator([.thread])
        let destinations = ThreadChromeDestinations.routed(through: nav, thread: unnamed)
        destinations.openThread?("t1-side", "mac-studio")
        XCTAssertEqual(nav.path.last, .thread(.existing(GoatThreadRef(environmentId: "mac-studio", threadId: "t1-side"))))
    }
}
