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

    /// D4-NEW-06: a drag over "bravo" in the second row copies "bravo". Ghostty takes a cell in once the touch is 60% across it,
    /// and insets the grid a little, so the drag ends just past the word.
    func testALongPressSelectsTheCellsUnderTheFinger() throws {
        let view = try surface("alpha one\r\nbravo two\r\ncharlie three\r\n")
        let size = ghostty_surface_size(try XCTUnwrap(view.surface))
        let cell = CGSize(width: CGFloat(size.cell_width_px) / view.contentScaleFactor,
                          height: CGFloat(size.cell_height_px) / view.contentScaleFactor)
        view.select(at: CGPoint(x: cell.width * 0.1, y: cell.height * 1.5), state: .began)
        view.select(at: CGPoint(x: cell.width * 3, y: cell.height * 1.5), state: .changed)
        view.select(at: CGPoint(x: cell.width * 5.2, y: cell.height * 1.5), state: .changed)
        view.select(at: CGPoint(x: cell.width * 5.2, y: cell.height * 1.5), state: .ended)
        XCTAssertEqual(view.selectedText(), "bravo")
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
