import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Terminal's Attach output (RN TerminalOverlayControls.tsx:245-251, ThreadTerminalRouteScreen.tsx:214-220, 941-950,
/// TerminalContextSheet.tsx:30-66): the surface's visible output is captured, the person picks a line range, and those
/// lines go on the thread's draft. Review round 2: never the session's stale snapshot lines.
@MainActor
final class S8TerminalAttachOutputTests: XCTestCase {
    private let directory = FileManager.default.temporaryDirectory.appendingPathComponent("s8-term-attach-\(UUID().uuidString)")

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    func testEveryCapturedLineStartsSelectedAndTwoTapsPickARange() {
        var selection = TerminalContextSelection(capturedText: "$ make\nbuild ok\nFAIL: test_x\n\n")
        XCTAssertEqual(selection.lines, ["$ make", "build ok", "FAIL: test_x"], "trailing newlines are dropped")
        XCTAssertEqual(selection.range, 0...2)
        selection.tap(line: 2)
        XCTAssertEqual(selection.range, 2...2, "the first tap selects one line")
        selection.tap(line: 1)
        XCTAssertEqual(selection.range, 1...2, "the second tap ends the range, in either direction")
        XCTAssertEqual(selection.selectedText, "build ok\nFAIL: test_x")
        XCTAssertEqual(selection.lineRange, 2...3)
        XCTAssertTrue(selection.canAttach)
    }

    func testBlankOrOversizedSelectionsCannotAttach() {
        var blank = TerminalContextSelection(capturedText: "out\n   \nmore")
        blank.tap(line: 1)
        blank.tap(line: 1)
        XCTAssertFalse(blank.canAttach)
        let huge = TerminalContextSelection(capturedText: String(repeating: "x", count: ComposerTerminalOutputPayload.maxCharacters + 1))
        XCTAssertTrue(huge.isTooLarge)
        XCTAssertFalse(huge.canAttach)
    }

    func testAttachPutsTheSelectedLinesOnTheThreadsDraft() throws {
        let store = ComposerDraftStore(fileURL: directory.appendingPathComponent("drafts.json"), scheduler: { _, work in work() })
        let thread = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-term")
        var selection = TerminalContextSelection(capturedText: "$ make\nbuild ok\nFAIL: test_x")
        selection.tap(line: 0)
        selection.tap(line: 2)
        let attached = try XCTUnwrap(TerminalAttachOutput.attach(
            sessionID: "term-1", label: "Terminal 1", selection: selection, thread: thread, store: store
        ))
        let fileURL = try XCTUnwrap(URL(string: attached.localURI))
        XCTAssertEqual(try String(contentsOf: fileURL, encoding: .utf8), "$ make\nbuild ok\nFAIL: test_x")
        XCTAssertEqual(attached.fileName, "terminal-1-lines-1-3.txt")
        let draft = try XCTUnwrap(store.draft(for: ComposerDraftStore.key(environmentID: "mac-studio", threadID: "thr-term")))
        XCTAssertEqual(draft.attachmentItems.map(\.id), [attached.id])
    }

    /// The route attaches what the surface captured, never the session snapshot, and the surface forwards capture.
    func testTheRouteAttachesTheSurfaceCaptureNotTheSnapshot() throws {
        let terminal = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/DevTools/Terminal")
        let route = try String(contentsOf: terminal.appendingPathComponent("TerminalRouteScreen.swift"), encoding: .utf8)
        XCTAssertFalse(route.contains("outputLines"), "the snapshot misses output streamed since it loaded")
        let surface = try String(contentsOf: terminal.appendingPathComponent("TerminalGhosttySurface.swift"), encoding: .utf8)
        XCTAssertTrue(surface.contains("view.captureRequest = captureRequest"))
        XCTAssertTrue(surface.contains("view.onCapture ="))
        let view = try String(contentsOf: terminal.appendingPathComponent("TerminalView.swift"), encoding: .utf8)
        XCTAssertTrue(view.contains("TerminalContextSheet(selection:"))
        XCTAssertTrue(view.contains("There is no visible output to attach."))
        // RN also offers capture in the keyboard-hidden row (TerminalOverlayControls.tsx:276-290).
        XCTAssertTrue(view.contains("Button(\"Attach visible output\")"))
    }
}
