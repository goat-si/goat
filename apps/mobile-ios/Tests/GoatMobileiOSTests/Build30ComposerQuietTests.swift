#if canImport(UIKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// Typing while a turn calls tools and writes (Build 30, lane L4). Needs a simulator.
@MainActor
final class Build30ComposerQuietTests: XCTestCase {
    /// Counts what is done to the text of one editor.
    @MainActor
    private final class Edits {
        private(set) var attributesOnly = 0
        private var token: (any NSObjectProtocol)?

        init(_ editor: UITextView) {
            token = NotificationCenter.default.addObserver(
                forName: NSTextStorage.didProcessEditingNotification, object: editor.textStorage, queue: nil
            ) { [weak self] note in
                guard let storage = note.object as? NSTextStorage else { return }
                let isText = storage.editedMask.contains(.editedCharacters)
                MainActor.assumeIsolated { if !isText { self?.attributesOnly += 1 } }
            }
        }

        func stop() { token.map(NotificationCenter.default.removeObserver) }
    }

    private func show() async throws -> (Build30ThreadScreen, ComposerKeyTextView, ComposerTextEditor.Coordinator) {
        let screen = try await Build30ThreadScreen(Build30ThreadScreen.conversation(8))
        addTeardownBlock { @MainActor in screen.close() }
        screen.add("run.started", run: "live")
        screen.add("item.completed", run: "live", item: ["id": "ask", "type": "user_message", "messageId": "ask", "text": "계속해 줘"])
        await screen.refresh()
        try await screen.settle(0.4)
        let editor = try XCTUnwrap(screen.editor)
        editor.becomeFirstResponder()
        try await screen.settle(0.6)
        return (screen, editor, try XCTUnwrap(editor.delegate as? ComposerTextEditor.Coordinator))
    }

    private func callTool(_ number: Int, on screen: Build30ThreadScreen) async {
        screen.add("item.completed", run: "live", item: [
            "id": "call\(number)", "type": "command_execution", "command": "echo \(number)", "status": "completed", "aggregatedOutput": "\(number)", "exitCode": 0,
        ])
        await screen.refresh()
        let text = "진행 상황 \(number). "
        screen.vm.applyStreamingDelta(text, offsetUTF16: UInt64((number - 1) * text.utf16.count), itemID: "reply")
    }

    func testToolCallsDoNotTouchTheEditor() async throws {
        let (screen, editor, coordinator) = try await show()
        editor.insertText("작성 중인 글")
        try await screen.settle(0.4)
        let edits = Edits(editor), updates = coordinator.updates, frame = editor.convert(editor.bounds, to: nil)
        defer { edits.stop() }
        for number in 1...15 {
            await callTool(number, on: screen)
            try await screen.settle(0.05)
        }
        print("B30 quiet updates=\(coordinator.updates - updates) attributeEdits=\(edits.attributesOnly)")
        // The screen around it hands down its environment once for each snapshot. Nothing is written to the text view for that.
        XCTAssertLessThanOrEqual(coordinator.updates - updates, 15)
        XCTAssertEqual(edits.attributesOnly, 0)
        XCTAssertEqual(editor.text, "작성 중인 글")
        XCTAssertEqual(editor.convert(editor.bounds, to: nil), frame)
    }

    func testTypingPlainTextRewritesNoAttributes() async throws {
        let (screen, editor, coordinator) = try await show()
        editor.insertText("글")
        try await screen.settle(0.3)
        let edits = Edits(editor), updates = coordinator.updates
        defer { edits.stop() }
        let typed = "을 쓰는 동안 tool calls"
        for (number, letter) in typed.enumerated() {
            editor.insertText(String(letter))
            await callTool(number + 1, on: screen)
            try await screen.settle(0.03)
        }
        print("B30 typing updates=\(coordinator.updates - updates) for \(typed.count) attributeEdits=\(edits.attributesOnly)")
        XCTAssertEqual(edits.attributesOnly, 0, "the draft has no token to color")
        XCTAssertLessThanOrEqual(coordinator.updates - updates, typed.count * 2 + 2, "one update for a letter and one for a tool call")
        XCTAssertEqual(editor.text, "글" + typed)
        XCTAssertEqual(screen.vm.composerText, "글" + typed)
        XCTAssertEqual(editor.selectedRange, NSRange(location: (editor.text as NSString).length, length: 0))
    }

    func testHangulBeingComposedSurvivesToolCalls() async throws {
        let (screen, editor, _) = try await show()
        editor.insertText("안녕")
        editor.setMarkedText("하", selectedRange: NSRange(location: 1, length: 0))
        try await screen.settle(0.2)
        let edits = Edits(editor), marked = try XCTUnwrap(editor.markedTextRange), selected = editor.selectedRange
        defer { edits.stop() }
        for number in 1...10 {
            await callTool(number, on: screen)
            try await screen.settle(0.04)
            let now = try XCTUnwrap(editor.markedTextRange, "call \(number) ended the composition")
            XCTAssertEqual(editor.compare(now.start, to: marked.start), .orderedSame)
            XCTAssertEqual(editor.selectedRange, selected)
        }
        XCTAssertEqual(edits.attributesOnly, 0)
        editor.setMarkedText("한", selectedRange: NSRange(location: 1, length: 0))
        editor.unmarkText()
        XCTAssertEqual(editor.text, "안녕한")
    }

    /// What is drawn below the feed, as gray pixels.
    private func picture(_ screen: Build30ThreadScreen, below top: CGFloat) -> [UInt8] {
        let window = screen.screen.window, size = CGSize(width: window.bounds.width, height: window.bounds.height - top)
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        let image = UIGraphicsImageRenderer(size: size, format: format).image { context in
            context.cgContext.translateBy(x: 0, y: -top)
            window.layer.render(in: context.cgContext)
        }
        var pixels = [UInt8](repeating: 255, count: Int(size.width) * Int(size.height))
        pixels.withUnsafeMutableBytes { buffer in
            let context = CGContext(
                data: buffer.baseAddress, width: Int(size.width), height: Int(size.height), bitsPerComponent: 8, bytesPerRow: Int(size.width),
                space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue
            )
            if let cgImage = image.cgImage { context?.draw(cgImage, in: CGRect(origin: .zero, size: size)) }
        }
        return pixels
    }

    func testTheComposerIsDrawnTheSameWhileToolsRun() async throws {
        let (screen, editor, _) = try await show()
        editor.insertText("작성 중인 글")
        // Without a caret, which blinks by itself.
        editor.tintColor = .clear
        try await screen.settle(0.6)
        let top = editor.convert(editor.bounds, to: nil).minY - 4
        await callTool(1, on: screen)
        try await screen.settle(0.6)
        let still = picture(screen, below: top)
        var worst = 0
        for number in 2...12 {
            await callTool(number, on: screen)
            for _ in 0..<4 {
                try await screen.settle(0.017)
                let now = picture(screen, below: top)
                worst = max(worst, zip(now, still).count { abs(Int($0) - Int($1)) > 24 })
            }
        }
        print("B30 picture changed pixels=\(worst)")
        XCTAssertEqual(worst, 0, "the composer flickered")
    }

    /// Up to six lines the editor grows by whole lines. After that it scrolls.
    func testTheEditorGrowsByWholeLinesAndThenScrolls() async throws {
        let (screen, editor, _) = try await show()
        editor.insertText("한 줄 one")
        try await screen.settle(0.3)
        var heights: [CGFloat] = [editor.bounds.height]
        for line in 2...9 {
            editor.insertText(line.isMultiple(of: 2) ? "\nLatin" : "\n한글")
            try await screen.settle(0.3)
            heights.append(editor.bounds.height)
        }
        let steps = zip(heights.dropFirst(), heights).map { $0 - $1 }
        print("B30 heights=\(heights)")
        XCTAssertEqual(Set(steps.prefix(5)).count, 1, "each line is as high as the others: \(steps)")
        XCTAssertEqual(steps.suffix(3), [0, 0, 0])
        XCTAssertTrue(editor.isScrollEnabled)
        for height in heights { XCTAssertEqual(height, height.rounded(), accuracy: 0.01) }
    }
}
#endif
