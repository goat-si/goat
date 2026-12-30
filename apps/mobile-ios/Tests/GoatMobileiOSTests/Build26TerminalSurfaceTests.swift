#if canImport(UIKit) && canImport(GhosttyKit)
import GhosttyKit
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// The real Ghostty surface, so this runs on a simulator only.
@MainActor
final class Build26TerminalSurfaceTests: XCTestCase {
    private var window: UIWindow?

    override func tearDown() async throws {
        window?.isHidden = true
        window = nil
    }

    private func surface(_ text: String) throws -> GoatTerminalCoreView {
        let view = GoatTerminalCoreView(frame: CGRect(x: 0, y: 0, width: 360, height: 480))
        view.autoFocus = false
        let window = UIWindow(frame: view.frame)
        window.addSubview(view)
        window.isHidden = false
        self.window = window
        view.layoutIfNeeded()
        view.writeOutput(Data(text.utf8), reset: true)
        XCTAssertNotNil(view.surface)
        XCTAssertGreaterThan(view.contentScaleFactor, 1, "at scale 1 the bug cannot show")
        return view
    }

    func testAProgramsCopyReachesTheClipboardOnlyWhenLive() throws {
        let copy = "\u{1B}]52;c;\(Data("copied".utf8).base64EncodedString())\u{07}"
        var copied: [String] = []
        let view = try surface("")
        // A test process may not use the system clipboard.
        view.copyToClipboard = { copied.append($0) }
        view.writeOutput(Data(copy.utf8), reset: true)
        XCTAssertEqual(copied, [], "history is not copied again")
        view.answersQueries = true
        view.readOnly = true
        view.writeOutput(Data(copy.utf8), reset: false)
        XCTAssertEqual(copied, [])
        view.readOnly = false
        view.writeOutput(Data(copy.utf8), reset: false)
        XCTAssertEqual(copied, ["copied"])
    }
}
#endif
