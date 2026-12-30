import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class ThreadFeedLinkTests: XCTestCase {
    func testWorkspaceFileWithLine() {
        XCTAssertEqual(ThreadFeedLink.classify("src/main.swift:42"), .file(path: "src/main.swift", line: 42))
    }

    func testWebAndUntrustedPaths() {
        XCTAssertEqual(ThreadFeedLink.classify("https://example.com/a.png"), .web(URL(string: "https://example.com/a.png")!))
        XCTAssertEqual(ThreadFeedLink.classify("../../secret"), .file(path: "../../secret", line: nil))
        XCTAssertEqual(ThreadFeedLink.classify("custom://host/file"), .unsupported)
        XCTAssertEqual(ThreadFeedLink.classify("src/a.swift#L9"), .file(path: "src/a.swift", line: 9))
    }

    @MainActor
    func testFileNavigationRequiresRegisteredDestination() throws {
        let registry = GoatDestinationRegistry()
        let navigator = GoatNavigator(registry: registry, effects: GoatNavigatorEffects(dismissKeyboard: {}, selectionHaptic: {}), onUnregisteredRoute: { _ in })
        let thread = GoatThreadRef(environmentId: "env", threadId: "thread")
        XCTAssertNil(ThreadFeedNavigation.openFile(navigator: navigator, thread: thread))
        registry.register(.threadFile) { _ in Text("File") }
        let open = try XCTUnwrap(ThreadFeedNavigation.openFile(navigator: navigator, thread: thread))
        open("src/a.swift", 9)
        XCTAssertEqual(navigator.path.last, .threadFile(GoatFilesContext(thread), path: "src/a.swift", line: 9))
    }
}
