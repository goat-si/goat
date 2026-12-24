import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// The text of a reply while it is written: what it may keep in the shared caches, and that a text grown piece by piece is
/// the same as one built at once.
@MainActor
final class Build28LiveTextTests: XCTestCase {
    override func setUp() async throws {
        ThreadMarkdownProseGroupBuilder.resetCacheForTesting()
        RustRichMarkdownBridge.trimMemory()
    }

    // MARK: Samples

    static let samples: [(name: String, text: String)] = [
        ("lists", "Steps:\n\n- one item\n- two **bold** items\n  - nested one\n\n1. first\n2. second\n3. third one that is long enough to need a second line on a phone screen"),
        ("quotes", "Before.\n\n> quoted words that go on for more than a single line on the screen of a phone\n\nAfter the quote.\n\n> another one"),
        ("links", "See [the pull request](https://github.com/a/b/pull/1) and [docs](https://example.com/x).\n\nOpen [App.swift](Sources/App.swift:12) next.\n\nDone."),
        ("code", "Call `run()` first.\n\nThen `stop()` and read `Sources/App.swift` again.\n\nThat is all."),
        ("korean", "안녕하세요. 이 답변은 여러 문단으로 되어 있습니다.\n\n- 첫 번째 **항목**\n- 두 번째 항목은 화면 너비보다 길어서 다음 줄로 넘어갑니다\n\n> 인용문도 있습니다 👩‍👩‍👧\n\n끝."),
    ]

    static func entries(_ blocks: [MarkdownBlock]) -> [ThreadMarkdownProseEntry] {
        ThreadMarkdownProseGroupBuilder.group(blocks: blocks).flatMap { segment -> [ThreadMarkdownProseEntry] in
            if case .proseGroup(_, let entries) = segment { entries } else { [] }
        }
    }

    static func build(_ entries: [ThreadMarkdownProseEntry], live: ThreadMarkdownLiveProse? = nil) -> ThreadMarkdownProseRenderResult {
        ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries, rustDoc: nil, palette: .light, isMutedProse: false, insideBorderedSurface: false, live: live
        )
    }

    /// The texts a reply shows while `text` arrives a few characters at a time.
    static func flushes(of text: String, step: Int = 3) -> [[ThreadMarkdownProseEntry]] {
        let tail = ThreadStreamingTailStore(useRustStreamingBridge: false)
        tail.reset(messageID: "m", initialText: "")
        var rest = Substring(text), result: [[ThreadMarkdownProseEntry]] = []
        while !rest.isEmpty {
            tail.appendChunk(String(rest.prefix(step)))
            rest = rest.dropFirst(step)
            result.append(entries(tail.renderedBlocks))
        }
        return result
    }

    /// The same with pieces that end inside a character, as a stream can deliver an emoji or a syllable.
    static func splitFlushes(of text: String) -> [[ThreadMarkdownProseEntry]] {
        let tail = ThreadStreamingTailStore(useRustStreamingBridge: false)
        tail.reset(messageID: "m", initialText: "")
        return text.unicodeScalars.map { scalar in
            tail.appendChunk(String(scalar))
            return entries(tail.renderedBlocks)
        }
    }

    static let splitText = "Family 👩\u{200D}👩\u{200D}👧 and 👍🏽 with 🇰🇷 and \u{1112}\u{1161}\u{11AB}\u{1100}\u{1173}\u{11AF} e\u{301}"

    /// Two builds make their own link icons, so those are compared by what they draw.
    static func assertSame(_ one: NSAttributedString, _ other: NSAttributedString, _ what: String, line: UInt = #line) {
        func drawn(_ text: NSAttributedString) -> NSAttributedString {
            let copy = NSMutableAttributedString(attributedString: text)
            text.enumerateAttribute(.attachment, in: NSRange(location: 0, length: text.length)) { value, range, _ in
                guard let icon = value as? NSTextAttachment else { return }
                copy.addAttribute(.attachment, value: "\(icon.bounds) \(icon.image?.size ?? .zero)", range: range)
            }
            return copy
        }
        XCTAssertTrue(drawn(one).isEqual(to: drawn(other)), what, line: line)
    }

    // MARK: Caches

    func testAThousandFlushesLeaveTheSettledRowsInTheCache() {
        let settled = (0..<200).map { [ThreadMarkdownProseEntry.block(.paragraph(id: 0, text: "Settled row \($0) with **words**"))] }
        for row in settled { _ = Self.build(row) }
        let inline = RustRichMarkdownBridge.inlineCacheStats().count
        let live = ThreadMarkdownLiveProse()
        var text = "A reply"
        for flush in 0..<1_000 {
            text += flush % 40 == 39 ? "\n\nNext \(flush)" : " word\(flush)"
            let entries = Self.entries(MarkdownBlockParser.parse(text))
            let built = Self.build(entries, live: live)
            XCTAssertTrue(Self.build(entries, live: live).attributedString === built.attributedString, "Another body pass builds nothing")
            let sizes = live.sizes(for: built.cacheKey)
            for _ in 0..<2 {
                _ = SelectableMarkdownSizing.resolveSizeCached(
                    cacheKey: built.cacheKey, proposal: ProposedViewSize(width: 361, height: nil), shrinkWrapsWidth: false, cache: sizes
                ) { CGSize(width: $0, height: 20) }
            }
            XCTAssertEqual(sizes.stats().count, 1)
        }
        XCTAssertEqual(ThreadMarkdownProseGroupBuilder.cacheStats().count, 200)
        XCTAssertEqual(RustRichMarkdownBridge.inlineCacheStats().count, inline)
        XCTAssertEqual(SelectableMarkdownSizeCache.shared.stats().count, 0)
        let misses = ThreadMarkdownProseGroupBuilder.cacheStats().misses
        for row in settled { _ = Self.build(row) }
        XCTAssertEqual(ThreadMarkdownProseGroupBuilder.cacheStats().misses, misses, "All 200 settled rows are still there")
    }

    /// The flag reaches the text from the streaming row.
    func testTheStreamingRowParsesWithoutFillingTheCache() {
        func draw(_ text: String, streaming: Bool) {
            let tail = ThreadStreamingTailStore(useRustStreamingBridge: false)
            tail.reset(messageID: "m", initialText: text)
            let view = StreamingMessageTailView(messageID: "m", fallbackText: text, streamingTail: tail, isStreaming: streaming)
                .environment(\.threadFeedStaticRendering, true).frame(width: 300)
            XCTAssertNotNil(ImageRenderer(content: view).cgImage)
        }
        let before = RustRichMarkdownBridge.inlineCacheStats().count
        draw("Streaming \(UUID().uuidString)", streaming: true)
        XCTAssertEqual(RustRichMarkdownBridge.inlineCacheStats().count, before)
        draw("Settled \(UUID().uuidString)", streaming: false)
        XCTAssertEqual(RustRichMarkdownBridge.inlineCacheStats().count, before + 1)
    }

    // MARK: Building

    func testATextBuiltPieceByPieceEqualsOneBuiltAtOnce() {
        for sample in Self.samples {
            let live = ThreadMarkdownLiveProse()
            for (index, entries) in Self.flushes(of: sample.text).enumerated() {
                // A live text holds back the ":" at its end, which may start a mark, so the other one is live as well.
                let grown = Self.build(entries, live: live), whole = Self.build(entries, live: ThreadMarkdownLiveProse())
                Self.assertSame(grown.attributedString, whole.attributedString, "\(sample.name) flush \(index)")
                let held = InlineMarkScanner.partialOpenerLength(Self.build(entries).attributedString.string)
                XCTAssertEqual(whole.attributedString.length, Self.build(entries).attributedString.length - held, sample.name)
                XCTAssertEqual(Set(grown.menusByKey.keys), Set(whole.menusByKey.keys), sample.name)
                XCTAssertEqual(grown.menuOnlyLinks, whole.menuOnlyLinks, sample.name)
            }
        }
    }

    /// Render math is switched off while the reply is written. The finished part follows too.
    func testTheMathSettingReachesTheFinishedPart() {
        let saved = UserDefaults.standard.data(forKey: UserDefaultsPreferenceStorage.key)
        let model = SettingsAppearancePageModel(preferences: SettingsPreferences(storage: UserDefaultsPreferenceStorage()))
        defer {
            model.setMathRenderingEnabled(true)
            UserDefaults.standard.set(saved, forKey: UserDefaultsPreferenceStorage.key)
        }
        model.setMathRenderingEnabled(true)
        let live = ThreadMarkdownLiveProse()
        let entries: [ThreadMarkdownProseEntry] = [.block(.paragraph(id: 0, text: "Mean $x$ here")), .block(.paragraph(id: 1, text: "Next"))]
        XCTAssertFalse(Self.build(entries, live: live).attributedString.string.contains("$x$"))
        model.setMathRenderingEnabled(false)
        XCTAssertTrue(Self.build(entries, live: live).attributedString.string.contains("$x$"))
    }

    // MARK: Layout

    /// A text laid out by TextKit 2 at the width of a phone.
    private final class Page {
        let content = NSTextContentStorage(), layout = NSTextLayoutManager()
        let storage = NSTextStorage()
        init() {
            let container = NSTextContainer(size: CGSize(width: 361, height: CGFloat.greatestFiniteMagnitude))
            container.lineFragmentPadding = 0
            layout.textContainer = container
            content.addTextLayoutManager(layout)
            content.textStorage = storage
        }
        var height: CGFloat {
            layout.ensureLayout(for: layout.documentRange)
            return layout.usageBoundsForTextContainer.maxY
        }
    }

    func testAnAppendedTextIsLaidOutLikeAReplacedOne() throws {
        for sample in Self.samples {
            let live = ThreadMarkdownLiveProse(), page = Page()
            var shown = NSAttributedString(), appends = 0
            for (index, entries) in (Self.flushes(of: sample.text) + Self.splitFlushes(of: sample.text + "\n\n" + Self.splitText)).enumerated() {
                let next = Self.build(entries, live: live).attributedString
                if let addition = ThreadMarkdownLiveText.addition(from: shown, to: next) {
                    ThreadMarkdownLiveText.append(addition, to: page.storage, content: page.content)
                    appends += 1
                } else {
                    page.storage.setAttributedString(next)
                }
                shown = next
                let whole = Page()
                whole.storage.setAttributedString(next)
                XCTAssertEqual(page.height, whole.height, accuracy: 0.01, "\(sample.name) flush \(index)")
                XCTAssertTrue(page.storage.isEqual(to: whole.storage), "\(sample.name) flush \(index)")
            }
            XCTAssertGreaterThan(appends, 10, "\(sample.name) is mostly appended")
        }
    }

    func testOnlyATextThatGrewIsAppended() {
        func text(_ string: String, _ size: CGFloat = 16) -> NSAttributedString {
            NSAttributedString(string: string, attributes: [.font: ThreadMarkdownPlatformFont.systemFont(ofSize: size)])
        }
        XCTAssertEqual(ThreadMarkdownLiveText.addition(from: text("안녕"), to: text("안녕하세요"))?.string, "하세요")
        XCTAssertNil(ThreadMarkdownLiveText.addition(from: text(""), to: text("a")), "The first text is set as a whole")
        XCTAssertNil(ThreadMarkdownLiveText.addition(from: text("ab"), to: text("ab")))
        XCTAssertNil(ThreadMarkdownLiveText.addition(from: text("abc"), to: text("ab")))
        XCTAssertNil(ThreadMarkdownLiveText.addition(from: text("**b"), to: text("bold")))
        XCTAssertNil(ThreadMarkdownLiveText.addition(from: text("ab", 16), to: text("abc", 20)), "The attributes changed")
        XCTAssertNil(ThreadMarkdownLiveText.addition(from: text("\u{1112}\u{1161}"), to: text("하나")), "The same letters in another form")
        XCTAssertTrue(ThreadMarkdownLiveText.appendsInPlace)
    }
}
