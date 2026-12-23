#if canImport(UIKit)
import SwiftUI
import UIKit
import XCTest
@testable import GoatMobileiOSCore

/// The feed's own text view while a reply grows: it must look like a view that got the whole text at once, with no blank part.
@MainActor
final class Build28LiveTextViewTests: XCTestCase {
    private static let width: CGFloat = 361

    /// The app's text view in a window, with or without the append.
    @MainActor
    private final class Cell {
        private let host = UIHostingController(rootView: AnyView(EmptyView()))
        private let window = UIWindow(frame: CGRect(x: 0, y: 0, width: Build28LiveTextViewTests.width, height: 1_200))
        private let sizes = SelectableMarkdownSizeCache(capacity: 32)
        private let appends: Bool

        init(appends: Bool) {
            self.appends = appends
            host.view.backgroundColor = .white
            window.rootViewController = host
            window.isHidden = false
        }

        func close() { window.isHidden = true }

        func show(_ result: ThreadMarkdownProseRenderResult, thread: Int = 0, width: CGFloat = Build28LiveTextViewTests.width) {
            let prose = SelectableMarkdownTextView(
                result: result, quoteFillColor: .lightGray, quoteBorderColor: .clear, shrinkWrapsWidth: false, liveSizes: sizes,
                appendsInPlace: appends, onOpenURL: { _ in }, onPerformMenuAction: { _ in }
            )
            host.rootView = AnyView(ScrollView { prose.id(thread).frame(width: width) }.ignoresSafeArea())
            host.view.setNeedsLayout()
            window.layoutIfNeeded()
        }

        var view: GoatSelectableProseUITextView {
            get throws {
                func first(_ view: UIView) -> GoatSelectableProseUITextView? {
                    view as? GoatSelectableProseUITextView ?? view.subviews.lazy.compactMap(first).first
                }
                return try XCTUnwrap(first(host.view))
            }
        }
    }

    private typealias Ink = (pixels: [UInt8], width: Int, height: Int)

    /// The drawn pixels, one byte of darkness each.
    private func ink(_ view: UIView) -> Ink {
        let width = Int(view.bounds.width), height = Int(view.bounds.height)
        var pixels = [UInt8](repeating: 0, count: width * height)
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        let picture = UIGraphicsImageRenderer(bounds: view.bounds, format: format).image { context in
            UIColor.white.setFill()
            context.fill(view.bounds)
            view.layer.render(in: context.cgContext)
        }
        pixels.withUnsafeMutableBytes { buffer in
            let context = CGContext(
                data: buffer.baseAddress, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width,
                space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue
            )
            if let image = picture.cgImage { context?.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height)) }
        }
        return (pixels.map { 255 - $0 }, width, height)
    }

    /// The highest run of rows without anything drawn.
    private func tallestGap(_ ink: Ink) -> Int {
        var tallest = 0, gap = 0
        for row in 0..<ink.height {
            let isEmpty = ink.pixels[(row * ink.width)..<((row + 1) * ink.width)].allSatisfy { $0 < 40 }
            gap = isEmpty ? gap + 1 : 0
            tallest = max(tallest, gap)
        }
        return tallest
    }

    /// Which pixels differ, and by how much. A line that keeps its earlier drawing has slightly other edges (4 of 255
    /// measured), and a missing or moved letter differs by more than 100.
    private func difference(_ one: Ink, _ other: Ink) -> String? {
        guard one.pixels.count == other.pixels.count else { return "size \(one.width)x\(one.height), \(other.width)x\(other.height)" }
        let places = one.pixels.indices.filter { abs(Int(one.pixels[$0]) - Int(other.pixels[$0])) > 8 }
        guard let first = places.first, let last = places.last else { return nil }
        let most = places.map { abs(Int(one.pixels[$0]) - Int(other.pixels[$0])) }.max() ?? 0
        return "\(places.count) pixels in rows \(first / one.width) to \(last / one.width), by up to \(most)"
    }

    /// The comparisons below are worth something only if a blank view and another text are told apart.
    func testTheDrawnPixelsTellTextsApart() throws {
        let cell = Cell(appends: true)
        defer { cell.close() }
        cell.show(paragraph("One line of words"))
        let one = ink(try cell.view)
        XCTAssertTrue(one.pixels.contains { $0 > 100 })
        cell.show(paragraph("Two line of words"))
        XCTAssertNotEqual(ink(try cell.view).pixels, one.pixels)
        let blank = GoatSelectableProseUITextView(frame: CGRect(x: 0, y: 0, width: 361, height: 40))
        blank.backgroundColor = .white
        XCTAssertFalse(ink(blank).pixels.contains { $0 > 100 })
        XCTAssertEqual(tallestGap(ink(blank)), 40)
    }

    func testAGrowingTextLooksLikeAReplacedOne() throws {
        for sample in Build28LiveTextTests.samples {
            let grown = Cell(appends: true), replaced = Cell(appends: false), live = ThreadMarkdownLiveProse()
            defer { grown.close(); replaced.close() }
            let flushes = Build28LiveTextTests.flushes(of: sample.text, step: 5)
            var differences: [String] = []
            for (index, entries) in flushes.enumerated() {
                let result = Build28LiveTextTests.build(entries, live: live)
                grown.show(result)
                replaced.show(result)
                let one = try grown.view, other = try replaced.view, place = "\(sample.name) flush \(index)"
                if one.textLayoutManager == nil { differences.append("\(place) left TextKit 2") }
                if one.bounds.height != other.bounds.height { differences.append("\(place) height \(one.bounds.height), \(other.bounds.height)") }
                if one.bounds.height < 12 { differences.append("\(place) is empty") }
                if !one.textStorage.isEqual(to: other.textStorage) { differences.append("\(place) attributes") }
                guard index % 6 == 0 || index == flushes.count - 1 else { continue }
                let drawn = ink(one), expected = ink(other)
                if !drawn.pixels.contains(where: { $0 > 100 }) { differences.append("\(place) is blank") }
                if tallestGap(drawn) != tallestGap(expected) { differences.append("\(place) gap \(tallestGap(drawn)), \(tallestGap(expected))") }
                if let difference = difference(drawn, expected) { differences.append("\(place) \(difference)") }
            }
            XCTAssertEqual(differences.prefix(6), [], sample.name)
        }
    }

    /// An emoji, a flag and a syllable that arrive in parts end up joined.
    func testACharacterThatArrivesInPartsIsDrawnWhole() throws {
        let grown = Cell(appends: true), replaced = Cell(appends: false), live = ThreadMarkdownLiveProse()
        defer { grown.close(); replaced.close() }
        for (index, entries) in Build28LiveTextTests.splitFlushes(of: Build28LiveTextTests.splitText).enumerated() {
            let result = Build28LiveTextTests.build(entries, live: live)
            grown.show(result)
            replaced.show(result)
            let one = try grown.view, other = try replaced.view
            XCTAssertTrue(one.textStorage.isEqual(to: other.textStorage), "\(index)")
            XCTAssertEqual(one.bounds.height, other.bounds.height, "\(index)")
            XCTAssertNil(difference(ink(one), ink(other)), "\(index)")
        }
        XCTAssertEqual(Array(try grown.view.textStorage.string.unicodeScalars), Array(Build28LiveTextTests.splitText.unicodeScalars))
    }

    /// Every kind of block in one long reply, and the text above the screen that scrolled away.
    func testALongMixedReplyHasNoBlankPart() throws {
        let text = Build28LiveTextTests.samples.map(\.text).joined(separator: "\n\n")
        let long = [text, text, text].joined(separator: "\n\n")
        let grown = Cell(appends: true), replaced = Cell(appends: false), live = ThreadMarkdownLiveProse()
        defer { grown.close(); replaced.close() }
        for entries in Build28LiveTextTests.flushes(of: long, step: 31) { grown.show(Build28LiveTextTests.build(entries, live: live)) }
        replaced.show(try XCTUnwrap(live.result))
        let one = try grown.view, other = try replaced.view
        XCTAssertGreaterThan(one.bounds.height, 1_200, "Longer than the screen")
        XCTAssertEqual(one.bounds.height, other.bounds.height)
        XCTAssertTrue(one.textStorage.isEqual(to: other.textStorage))
        for top in [CGFloat(0), 500, one.bounds.height - 1_200] {
            for view in [one, other] {
                let scroll = try XCTUnwrap(sequence(first: view.superview, next: { $0?.superview }).lazy.compactMap { $0 as? UIScrollView }.first)
                scroll.contentOffset.y = top
                view.window?.layoutIfNeeded()
                RunLoop.main.run(until: Date().addingTimeInterval(0.05))
            }
            func screen(_ view: UIView) -> Ink {
                let all = ink(view), rows = Int(top)..<min(all.height, Int(top) + 1_200)
                return (Array(all.pixels[(rows.lowerBound * all.width)..<(rows.upperBound * all.width)]), all.width, rows.count)
            }
            XCTAssertNil(difference(screen(one), screen(other)), "at \(top)")
            XCTAssertLessThan(tallestGap(screen(one)), 60, "at \(top)")
        }
    }

    private func paragraph(_ text: String) -> ThreadMarkdownProseRenderResult {
        Build28LiveTextTests.build([.block(.paragraph(id: 0, text: text))])
    }

    /// The view holds its TextKit objects, and nothing holds the view.
    func testAViewThatLeavesIsFreed() {
        weak var view: GoatSelectableProseUITextView?
        weak var content: NSTextContentStorage?
        autoreleasepool {
            let endless = GoatSelectableProseUITextView.endless()
            endless.attributedText = NSAttributedString(string: "Some words")
            endless.syncTextLayoutIfNeeded(width: 300)
            XCTAssertNotNil(endless.textLayoutManager?.textContentManager)
            XCTAssertEqual(endless.textStorage.string, "Some words")
            view = endless
            content = endless.ownContent
        }
        XCTAssertNil(view)
        XCTAssertNil(content)
    }

    /// The phone is turned while the reply is written.
    func testANewWidthWrapsTheGrownText() throws {
        let grown = Cell(appends: true), replaced = Cell(appends: false)
        defer { grown.close(); replaced.close() }
        let words = Build28LiveTextTests.samples[4].text.replacingOccurrences(of: "\n", with: " ")
        grown.show(paragraph(words))
        for (width, more) in [(CGFloat(361), " one"), (240, " one two"), (361, " one two three")] {
            grown.show(paragraph(words + more), width: width)
            replaced.show(paragraph(words + more), width: width)
            let one = try grown.view, other = try replaced.view
            XCTAssertEqual(one.bounds.size, other.bounds.size)
            XCTAssertEqual(one.bounds.width, width)
            XCTAssertNil(difference(ink(one), ink(other)), "at \(width)")
        }
    }

    func testTheSelectionStaysWhileTheReplyGrows() throws {
        let cell = Cell(appends: true)
        defer { cell.close() }
        cell.show(paragraph("Select these words"))
        let view = try cell.view
        view.selectedRange = NSRange(location: 7, length: 5)
        cell.show(paragraph("Select these words and more"))
        XCTAssertTrue(try cell.view === view)
        XCTAssertEqual(view.selectedRange, NSRange(location: 7, length: 5))
        view.selectedRange = NSRange(location: 0, length: view.textStorage.length)
        cell.show(paragraph("Select these words and more of them"))
        XCTAssertEqual(view.selectedRange, NSRange(location: 0, length: 27), "The new words are not selected")
        cell.show(paragraph("Another text"))
        XCTAssertLessThanOrEqual(NSMaxRange(view.selectedRange), view.textStorage.length)
        XCTAssertEqual(view.textStorage.string, "Another text")
    }

    func testAnotherThreadNeverContinuesTheTextBefore() throws {
        let cell = Cell(appends: true)
        defer { cell.close() }
        cell.show(paragraph("The first"), thread: 1)
        let before = try cell.view
        cell.show(paragraph("The first thread is another one"), thread: 2)
        let after = try cell.view
        XCTAssertFalse(after === before)
        XCTAssertEqual(before.textStorage.length, 0, "The old view let its text go")
        XCTAssertEqual(after.textStorage.string, "The first thread is another one")
        XCTAssertTrue(ink(after).pixels.contains { $0 > 100 })
        cell.show(paragraph("안녕하세요"), thread: 2)
        XCTAssertEqual(after.textStorage.string, "안녕하세요")
        // Somebody else changed the text on screen, so its start is not what was shown last.
        after.attributedText = NSAttributedString(string: "x")
        cell.show(paragraph("안녕하세요 여러분"), thread: 2)
        XCTAssertEqual(after.textStorage.string, "안녕하세요 여러분")
    }

    /// The whole way from the streaming row to the pixels, next to a row that is mounted with the finished text.
    func testTheMountedStreamingRowShowsEveryWord() throws {
        func mount(_ tail: ThreadStreamingTailStore) -> (window: UIWindow, host: UIViewController) {
            let row = StreamingMessageTailView(messageID: "m", fallbackText: "", streamingTail: tail, isStreaming: true)
                .frame(width: Self.width).fixedSize(horizontal: false, vertical: true)
                .frame(maxHeight: .infinity, alignment: .top).ignoresSafeArea()
            let host = UIHostingController(rootView: row)
            let window = UIWindow(frame: CGRect(x: 0, y: 0, width: Self.width, height: 1_200))
            window.rootViewController = host
            window.isHidden = false
            return (window, host)
        }
        func textView(_ mounted: (window: UIWindow, host: UIViewController)) throws -> GoatSelectableProseUITextView {
            RunLoop.main.run(until: Date().addingTimeInterval(0.05))
            mounted.window.layoutIfNeeded()
            func first(_ view: UIView) -> GoatSelectableProseUITextView? {
                view as? GoatSelectableProseUITextView ?? view.subviews.lazy.compactMap(first).first
            }
            return try XCTUnwrap(first(mounted.host.view))
        }
        for sample in Build28LiveTextTests.samples {
            let tail = ThreadStreamingTailStore()
            tail.reset(messageID: "m", initialText: String(sample.text.prefix(4)))
            let mounted = mount(tail)
            defer { mounted.window.isHidden = true }
            let view = try textView(mounted)
            var rest = sample.text.dropFirst(4)
            while !rest.isEmpty {
                tail.appendChunk(String(rest.prefix(12)))
                rest = rest.dropFirst(12)
                XCTAssertTrue(try textView(mounted) === view, "\(sample.name) keeps its view")
            }
            let whole = ThreadStreamingTailStore()
            whole.reset(messageID: "m", initialText: sample.text)
            let fresh = mount(whole)
            defer { fresh.window.isHidden = true }
            let other = try textView(fresh)
            XCTAssertEqual(view.textStorage.string, other.textStorage.string, sample.name)
            XCTAssertEqual(view.bounds.height, other.bounds.height, accuracy: 0.5, sample.name)
            XCTAssertNil(difference(ink(view), ink(other)), sample.name)
        }
    }

    /// The time of one flush at three lengths, with and without the append.
    func testAppendingIsMuchFasterThanReplacing() {
        func median(_ length: Int, appends: Bool) -> Double {
            let cell = Cell(appends: appends), live = ThreadMarkdownLiveProse()
            defer { cell.close() }
            let words = "The quick brown fox jumps over the lazy dog and 한국어 문장도 함께 나옵니다. "
            var blocks: [ThreadMarkdownProseEntry] = [], size = 0
            while size < length {
                let text = String(repeating: words, count: 8)
                blocks.append(.block(.paragraph(id: blocks.count, text: text)))
                size += text.utf16.count
            }
            var tail = "Next"
            var times: [Double] = []
            for flush in 0..<25 {
                tail += " word\(flush)"
                let result = Build28LiveTextTests.build(blocks + [.block(.paragraph(id: blocks.count, text: tail))], live: live)
                let start = ContinuousClock.now
                cell.show(result)
                let took = (ContinuousClock.now - start).components
                if flush > 0 { times.append(Double(took.seconds) * 1_000 + Double(took.attoseconds) / 1e15) }
            }
            return times.sorted()[times.count / 2]
        }
        for length in [4_000, 16_000, 32_000] {
            let replace = median(length, appends: false), append = median(length, appends: true)
            print(String(format: "B28 flush %d UTF-16: replace %.2f ms, append %.2f ms", length, replace, append))
            if length >= 16_000 { XCTAssertLessThan(append * 3, replace, "\(length)") }
        }
    }
}
#endif
