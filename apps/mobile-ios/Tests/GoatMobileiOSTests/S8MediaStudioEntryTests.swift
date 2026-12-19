import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// The + menu's Media Studio row (RN `ComposerAttachmentButton.tsx:40-42`, `ThreadComposer.tsx:1139-1146`):
/// shown when the navigator can open Media Studio, opening it on the thread's environment.
@MainActor
final class S8MediaStudioEntryTests: XCTestCase {
    private func navigator(registered: Bool) -> GoatNavigator {
        let registry = GoatDestinationRegistry()
        if registered { registry.register(.mediaStudio) { _ in Text("Media") } }
        return GoatNavigator(
            registry: registry,
            effects: GoatNavigatorEffects(dismissKeyboard: {}, selectionHaptic: {}),
            onUnregisteredRoute: { route in XCTFail("Unregistered route \(route.name.rawValue)") }
        )
    }

    func testARegisteredMediaStudioShowsTheRowAndOpensItOnTheThreadsEnvironment() throws {
        let nav = navigator(registered: true)
        let action = try XCTUnwrap(
            ComposerMediaStudioEntry.action(explicit: nil, navigator: nav, environmentID: "mac-studio"),
            "Media Studio row hidden although the route is registered"
        )
        action()
        XCTAssertEqual(nav.path, [.mediaStudio(environmentId: "mac-studio")])
    }

    func testTheRowIsHiddenWithoutTheRouteOrAnEnvironment() {
        XCTAssertNil(ComposerMediaStudioEntry.action(explicit: nil, navigator: navigator(registered: false), environmentID: "mac-studio"))
        XCTAssertNil(ComposerMediaStudioEntry.action(explicit: nil, navigator: navigator(registered: true), environmentID: nil))
        XCTAssertNil(ComposerMediaStudioEntry.action(explicit: nil, navigator: nil, environmentID: "mac-studio"))
    }

    func testAnExplicitClosureWins() {
        var opened = false
        let nav = navigator(registered: true)
        let action = ComposerMediaStudioEntry.action(explicit: { opened = true }, navigator: nav, environmentID: "mac-studio")
        action?()
        XCTAssertTrue(opened)
        XCTAssertTrue(nav.path.isEmpty)
    }

    func testTheMenuListsMediaStudioAfterChooseFilesAsRNDoes() {
        let items = ComposerAttachmentMenuModel.items(
            .init(fileAttachments: true, isDraft: false, hasMediaStudio: true, offersPersistence: true, persistenceEnabled: false)
        )
        XCTAssertEqual(items.map(\.title), ["Photo Library", "Take Photo", "Choose Files", "Media Studio", "Persistence mode"])
        XCTAssertEqual(items.map(\.symbol), ["photo", "camera", "folder", "photo.on.rectangle", "repeat"])
    }
}
