import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// Build 34: the app ended when a finger touched a link with an icon. UIKit cannot lift a link whose icon is part of it.
@MainActor
final class Build34LinkIconLayoutTests: XCTestCase {
    static let repository = "https://github.com/lidge-jun/openmodeling"
    static let file = "Sources/foo.swift"
    static let thread = "goat-thread://v1/thr_12345"
    static let sentence = "Open [openmodeling](\(repository)), [foo.swift](\(file)) and [Release Thread](\(thread)) with $x^2$ now."

    static func build(_ markdown: String) -> ThreadMarkdownProseRenderResult {
        let entries = ThreadMarkdownProseGroupBuilder.group(blocks: MarkdownBlockParser.parse(markdown)).flatMap { segment in
            if case .proseGroup(_, let entries) = segment { entries } else { [ThreadMarkdownProseEntry]() }
        }
        return ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries, rustDoc: nil, palette: .light, isMutedProse: false, insideBorderedSurface: false,
            workspaceRoot: "/repo", canOpenFeedFile: true, canOpenFeedMedia: false
        )
    }

    /// The links the icons of a text stand for. Fails for an attachment with the link attribute.
    static func iconLinks(in text: NSAttributedString, line: UInt = #line) -> [String] {
        var links: [String] = []
        text.enumerateAttribute(.attachment, in: NSRange(location: 0, length: text.length)) { value, range, _ in
            guard value != nil else { return }
            XCTAssertNil(text.attribute(.link, at: range.location, effectiveRange: nil), "at \(range.location) of \(text.string)", line: line)
            if let icon = value as? LinkIconTextAttachment { links.append(icon.linkURL.absoluteString) }
        }
        return links
    }

    func testNoAttachmentIsPartOfALink() {
        XCTAssertEqual(Self.iconLinks(in: Self.build(Self.sentence).attributedString), [Self.repository, Self.file, Self.thread])
        let hosts = [
            "https://github.com/a/b", "https://gitlab.com/a/b", "https://bitbucket.org/a/b", "https://dev.azure.com/a/b",
            "https://git.cafe/a/b", "https://codeberg.org/a/b",
        ]
        for host in hosts {
            for markdown in ["[label](\(host))", "**[label](\(host))**", "# [label](\(host))", "- [label](\(host))", "> [label](\(host))", host] {
                XCTAssertEqual(Self.iconLinks(in: Self.build(markdown).attributedString), [host], markdown)
            }
        }
        for markdown in ["**[foo.swift](\(Self.file))**", "~~[Release Thread](\(Self.thread))~~", "[a $x$ b](\(Self.repository))", "\u{60}Sources/foo.swift\u{60} $x$"] {
            _ = Self.iconLinks(in: Self.build(markdown).attributedString)
        }
    }

    /// The words keep the link, so they look, open and read as before.
    func testTheWordsKeepTheirLink() throws {
        let text = Self.build(Self.sentence).attributedString
        for (words, link) in [("openmodeling", Self.repository), ("foo.swift", Self.file), ("Release Thread", Self.thread)] {
            let start = (text.string as NSString).range(of: words).location
            XCTAssertEqual((text.attribute(.link, at: start, effectiveRange: nil) as? URL)?.absoluteString, link)
        }
        var links = 0
        text.enumerateAttribute(.link, in: NSRange(location: 0, length: text.length)) { link, _, _ in links += link == nil ? 0 : 1 }
        XCTAssertEqual(links, 3, "VoiceOver stops once at each link")
    }

    /// A copied icon is an ordinary image to the app that reads it.
    func testACopiedIconIsAPlainAttachment() throws {
        let icon = LinkIconTextAttachment(linkURL: try XCTUnwrap(URL(string: Self.repository)))
        icon.contents = Data("image".utf8)
        icon.fileType = "public.png"
        let data = try NSKeyedArchiver.archivedData(withRootObject: NSAttributedString(attachment: icon), requiringSecureCoding: false)
        let read = try XCTUnwrap(NSKeyedUnarchiver.unarchivedObject(ofClasses: [NSAttributedString.self, NSTextAttachment.self], from: data) as? NSAttributedString)
        let copy = try XCTUnwrap(read.attribute(.attachment, at: 0, effectiveRange: nil) as? NSTextAttachment)
        XCTAssertFalse(copy is LinkIconTextAttachment)
        XCTAssertEqual(copy.fileType, "public.png")
    }
}

#if canImport(UIKit)
/// The same on screen, through the code UIKit runs when a finger lifts a link. Needs a simulator.
@MainActor
final class Build34LinkTapCrashTests: XCTestCase {
    private typealias Sample = Build34LinkIconLayoutTests

    @MainActor
    private final class Opened {
        var urls: [String] = []
        var threads: [String] = []
        var files: [String] = []
        var all: [String] { urls + threads + files }
    }

    private func show(_ view: some View, opened: Opened) -> Build23Screen {
        let screen = Build23Screen(
            view
                .environment(\.goatOpenFeedFile, { path, _ in opened.files.append(path) })
                .environment(\.goatOpenThreadReference, { id in MainActor.assumeIsolated { opened.threads.append(id) } })
                .environment(\.openURL, OpenURLAction { url in
                    opened.urls.append(url.absoluteString)
                    return .handled
                })
        )
        addTeardownBlock { @MainActor in screen.close() }
        return screen
    }

    private func all(in view: UIView) -> [UITextView] {
        ((view as? UITextView).map { [$0] } ?? []) + view.subviews.flatMap { all(in: $0) }
    }

    /// Not async: an exception that passes through an async function ends the tests without its name.
    private func textView(_ screen: Build23Screen, line: UInt = #line) throws -> UITextView {
        let deadline = Date().addingTimeInterval(10)
        while !all(in: screen.window).contains(where: { $0.textStorage.length > 0 && $0.bounds.width > 0 }), Date() < deadline {
            RunLoop.main.run(mode: .default, before: Date().addingTimeInterval(0.01))
            screen.window.layoutIfNeeded()
        }
        return try XCTUnwrap(all(in: screen.window).first { $0.textStorage.length > 0 }, line: line)
    }

    /// A reply in the feed, a paragraph outside of it and a table cell with a formula. Each is its own text view with its own delegate.
    private func surfaces(_ opened: Opened) throws -> [(name: String, view: UITextView)] {
        let spans = InlineMarkdownParser.parse(Sample.sentence)
        return [
            ("reply", try textView(show(ThreadMarkdownRendererView(markdown: Sample.sentence), opened: opened))),
            ("paragraph", try textView(show(ThreadInlineProseView(
                source: Sample.sentence, precomputedSpans: spans, baseFont: ThreadRNFeedStyle.bodyFont, baseColor: .black, lineSpacing: 4,
                insideBorderedSurface: false, onOpenThreadReference: nil
            ), opened: opened))),
            ("cell", try textView(show(NativeInlineMathCellText(
                source: Sample.sentence, spans: spans, fontSize: 14, width: 360, canOpenFeedFile: true
            ), opened: opened))),
        ]
    }

    /// What UIKit asks its drag delegate when a finger stays on a character. It lifts one thing at a time, so each lift needs a new view.
    private func lift(_ index: Int, of view: UITextView) throws -> Int {
        let interaction = try XCTUnwrap(view.textDragInteraction)
        let start = try XCTUnwrap(view.position(from: view.beginningOfDocument, offset: index))
        let end = try XCTUnwrap(view.position(from: start, offset: 1))
        let place = view.firstRect(for: try XCTUnwrap(view.textRange(from: start, to: end)))
        let session = Build34DragSession(view: view, point: CGPoint(x: place.midX, y: place.midY))
        return try XCTUnwrap(interaction.delegate).dragInteraction(interaction, itemsForBeginning: session).count
    }

    private static let labels = ["openmodeling", "foo.swift", "Release Thread"]

    // MARK: The crash

    /// Before the fix: NSMutableRLEArray replaceObjectsInRange:withObject:length:: Out of bounds (NSRangeException).
    private func liftLinks(on surface: Int) throws {
        for words in Self.labels {
            // The words, and the character in front of them that belongs to the link.
            for offset in [3, -1] {
                let (name, view) = try surfaces(Opened())[surface]
                let start = (view.textStorage.string as NSString).range(of: words).location
                XCTAssertNotNil(view.textStorage.attribute(.link, at: start + 3, effectiveRange: nil), "\(name) \(words)")
                let lifted = try lift(start + offset, of: view)
                if offset > 0 { XCTAssertEqual(lifted, 1, "\(name) \(words): UIKit lifted the link") }
            }
        }
    }

    func testLiftingALinkOfAReplyDoesNotEndTheApp() throws { try liftLinks(on: 0) }
    func testLiftingALinkOfAParagraphDoesNotEndTheApp() throws { try liftLinks(on: 1) }
    func testLiftingALinkOfATableCellDoesNotEndTheApp() throws { try liftLinks(on: 2) }

    func testLiftingAnIconDoesNotEndTheApp() throws {
        for surface in 0..<3 {
            let count = try surfaces(Opened())[surface].view.textStorage.string.filter { $0 == "\u{FFFC}" }.count
            XCTAssertGreaterThan(count, 0)
            for icon in 0..<count {
                let view = try surfaces(Opened())[surface].view
                let text = view.textStorage.string as NSString
                let places = (0..<text.length).filter { text.character(at: $0) == 0xFFFC }
                _ = try lift(places[icon], of: view)
            }
        }
    }

    func testLiftingASelectionAcrossLinksDoesNotEndTheApp() throws {
        for surface in 0..<3 {
            for cut in [0, 5, 6] {
                let (name, view) = try surfaces(Opened())[surface]
                XCTAssertTrue(view.becomeFirstResponder())
                view.selectedRange = NSRange(location: cut, length: view.textStorage.length - 2 * cut)
                XCTAssertGreaterThan(try lift(view.textStorage.length / 2, of: view), 0, "\(name) from \(cut)")
            }
        }
    }

    func testTextThatIsOnlyReadCannotBeDraggedAndCanStillBeSelected() throws {
        let opened = Opened()
        var views = try surfaces(opened)
        views.append(("person", try textView(show(GoatBotUserWordsView(text: Sample.repository, ink: GoatColorPalette.light.foreground, speaker: "You"), opened: opened))))
        views.append(("select text", try textView(show(GoatBotSelectTextSheet(text: Sample.repository, onDone: {}), opened: opened))))
        for (name, view) in views {
            XCTAssertFalse(view.isEditable, name)
            XCTAssertTrue(view.isSelectable, name)
            XCTAssertEqual(view.textDragInteraction?.isEnabled, false, name)
            XCTAssertTrue(view.becomeFirstResponder(), name)
            view.selectedRange = NSRange(location: 1, length: 6)
            XCTAssertEqual(view.selectedRange, NSRange(location: 1, length: 6), name)
            XCTAssertTrue(view.canPerformAction(#selector(UIResponder.copy(_:)), withSender: nil), name)
            XCTAssertEqual(view.textDragInteraction?.isEnabled, false, "\(name), after a selection")
        }
    }

    // MARK: Taps and menus

    /// The item UIKit hands to the delegate. It has no public initializer.
    private func item(at index: Int, of view: UITextView) throws -> UITextItem {
        let attributes = view.textStorage.attributes(at: index, effectiveRange: nil)
        let (make, value): (String, Any) = if let attachment = attributes[.attachment] {
            ("_itemWithTextAttachment:context:", attachment)
        } else {
            ("_itemWithLink:context:", try XCTUnwrap(attributes[.link]))
        }
        let type = UITextItem.self as AnyObject
        XCTAssertTrue(type.responds(to: NSSelectorFromString(make)))
        return try XCTUnwrap(type.perform(NSSelectorFromString(make), with: value, with: nil)?.takeUnretainedValue() as? UITextItem)
    }

    /// The place of a link's icon and of its words.
    private func places(of words: String, in view: UITextView) throws -> (icon: Int, words: Int) {
        let text = view.textStorage.string as NSString, words = text.range(of: words).location
        XCTAssertNotEqual(words, NSNotFound)
        let icon = text.range(of: "\u{FFFC}", options: .backwards, range: NSRange(location: 0, length: words)).location
        XCTAssertTrue(view.textStorage.attribute(.attachment, at: icon, effectiveRange: nil) is LinkIconTextAttachment)
        return (icon, words)
    }

    private func action(at index: Int, of view: UITextView) throws -> UIAction? {
        let delegate = try XCTUnwrap(view.delegate), item = try item(at: index, of: view)
        return delegate.textView?(view, primaryActionFor: item, defaultAction: UIAction(title: "UIKit") { _ in XCTFail("UIKit's own action") })
    }

    private func menu(at index: Int, of view: UITextView) throws -> UITextItem.MenuConfiguration? {
        let delegate = try XCTUnwrap(view.delegate), item = try item(at: index, of: view)
        return delegate.textView?(view, menuConfigurationFor: item, defaultMenu: UIMenu(title: "UIKit"))
    }

    private func titles(_ configuration: UITextItem.MenuConfiguration?) throws -> [String] {
        let menu = try XCTUnwrap((configuration as AnyObject?)?.value(forKey: "menu") as? UIMenu)
        return [menu.title] + menu.children.map(\.title)
    }

    func testTheIconOpensWhatTheWordsOpen() throws {
        let opened = Opened()
        for (name, view) in try surfaces(opened) {
            // A table cell with a formula draws an icon only for a thread.
            let links = [("Release Thread", "thr_12345"), ("openmodeling", Sample.repository), ("foo.swift", Sample.file)]
            for (words, link) in name == "cell" ? Array(links.prefix(1)) : links {
                let places = try places(of: words, in: view)
                for place in [places.icon, places.words] {
                    opened.urls = []
                    opened.threads = []
                    opened.files = []
                    try XCTUnwrap(try action(at: place, of: view), "\(name) \(words)").performWithSender(nil, target: nil)
                    XCTAssertEqual(opened.all.count, 1, "\(name) \(words) \(opened.all)")
                    XCTAssertEqual(opened.all.first?.hasSuffix(link), true, "\(name) \(words) \(opened.all)")
                }
            }
        }
    }

    func testTheIconHasTheMenuOfItsLink() throws {
        let view = try textView(show(ThreadMarkdownRendererView(markdown: Sample.sentence), opened: Opened()))
        for words in ["foo.swift", "Release Thread"] {
            let places = try places(of: words, in: view)
            let expected = try titles(menu(at: places.words, of: view))
            XCTAssertGreaterThan(expected.count, 2, words)
            XCTAssertEqual(try titles(menu(at: places.icon, of: view)), expected, words)
        }
        let web = try places(of: "openmodeling", in: view)
        XCTAssertEqual(try titles(menu(at: web.words, of: view)), ["UIKit"], "the words keep the system's menu")
        XCTAssertEqual(try titles(menu(at: web.icon, of: view)), [Sample.repository, "Open", "Copy link"])
    }

    func testALinkWithOnlyAMenuDoesNothingOnATap() throws {
        let link = try XCTUnwrap(URL(string: Sample.file))
        let icon = NSAttributedString(attachment: LinkIconTextAttachment.icon(UIImage(systemName: "doc"), linkURL: link))
        let view = UITextView()
        let text = NSMutableAttributedString(attributedString: icon)
        text.append(NSAttributedString(string: "foo.swift", attributes: [.link: link]))
        view.attributedText = text
        let feed = SelectableMarkdownTextView.Coordinator(), paragraph = ThreadSelectableProseText.Coordinator()
        feed.menuOnlyLinks = [Sample.file]
        feed.onOpenURL = { XCTFail("opened \($0)") }
        paragraph.menuOnlyLinks = [Sample.file]
        paragraph.open = { XCTFail("opened \($0)") }
        for delegate in [feed, paragraph] as [any UITextViewDelegate] {
            view.delegate = delegate
            XCTAssertNil(try action(at: 0, of: view))
            XCTAssertNil(try action(at: 1, of: view))
        }
    }
}

/// A drag at one place of a view, as UIKit hands it to the delegate when a finger lifts something.
private final class Build34DragSession: NSObject, UIDragSession {
    private let view: UIView
    private let point: CGPoint
    var localContext: Any?
    var items: [UIDragItem] = []
    let allowsMoveOperation = false
    let isRestrictedToDraggingApplication = false

    init(view: UIView, point: CGPoint) {
        self.view = view
        self.point = point
    }

    func location(in other: UIView) -> CGPoint { view.convert(point, to: other) }
    func hasItemsConforming(toTypeIdentifiers typeIdentifiers: [String]) -> Bool { false }
    func canLoadObjects(ofClass aClass: any NSItemProviderReading.Type) -> Bool { false }
}
#endif
