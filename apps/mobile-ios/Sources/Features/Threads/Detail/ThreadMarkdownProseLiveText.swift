import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

private struct ThreadMarkdownIsTransientKey: EnvironmentKey {
    static let defaultValue = false
}

extension EnvironmentValues {
    /// True under a reply that is still being written. Its text changes many times a second, so it stays out of the caches
    /// that hold the settled rows.
    var threadMarkdownIsTransient: Bool {
        get { self[ThreadMarkdownIsTransientKey.self] }
        set { self[ThreadMarkdownIsTransientKey.self] = newValue }
    }
}

/// What one view keeps of a reply that is still being written: the last text it built, so a repeated body pass builds
/// nothing, and where each block of it ended, so the next piece builds only the blocks that changed.
@MainActor
final class ThreadMarkdownLiveProse {
    /// The text up to the end of one block.
    struct Stop {
        let length: Int
        let menusByKey: [String: ThreadFeedLinkMenu]
        let menuOnlyLinks: Set<String>
    }

    private(set) var result: ThreadMarkdownProseRenderResult?
    private(set) var stops: [Stop] = []
    private var spans: [String: [MarkdownInlineSpan]] = [:]
    private var spansInUse: [String: [MarkdownInlineSpan]] = [:]
    private var sizeCache: SelectableMarkdownSizeCache?
    private var sizedKey: ThreadMarkdownProseCacheKey?
    private var rendersMath = GoatReadingPreferences.shared.rendersMath

    /// Settings > Render math draws the same text in another way, and no key names that choice.
    func forgetIfMathChanged() {
        let now = GoatReadingPreferences.shared.rendersMath
        guard now != rendersMath else { return }
        rendersMath = now
        result = nil
        stops = []
        spans = [:]
        sizedKey = nil
    }

    /// How many leading blocks the last text shares with `key`. The last block of either text is never shared, because it is
    /// the only one without a line break behind it.
    func sharedBlockCount(with key: ThreadMarkdownProseCacheKey) -> Int {
        guard let last = result?.cacheKey, last.precomputedDigest == 0, last.hasSameStyle(as: key) else { return 0 }
        let limit = min(last.entries.count, key.entries.count, stops.count) - 1
        var shared = 0
        while shared < limit, last.entries[shared] == key.entries[shared] { shared += 1 }
        return shared
    }

    func keep(_ result: ThreadMarkdownProseRenderResult, stops: [Stop]) {
        self.result = result
        self.stops = stops
        spans = spansInUse
        spansInUse = [:]
    }

    /// The parsed text of one paragraph or list item, kept only while the block being written uses it.
    func spans(for source: String) -> [MarkdownInlineSpan] {
        let parsed = spansInUse[source] ?? spans[source]
            ?? RustRichMarkdownBridge.parseInlineSpansCached(source, transient: true)
        spansInUse[source] = parsed
        return parsed
    }

    /// The measured sizes of the text on screen. The sizes of the text before it are of no more use.
    func sizes(for key: ThreadMarkdownProseCacheKey) -> SelectableMarkdownSizeCache {
        let cache = sizeCache ?? SelectableMarkdownSizeCache(capacity: 32)
        sizeCache = cache
        if sizedKey != key {
            cache.reset()
            sizedKey = key
        }
        return cache
    }
}

/// Adds the new end of a reply to the text on screen, so TextKit lays out only the paragraphs that changed.
enum ThreadMarkdownLiveText {
    /// Off, every change replaces the whole text.
    static let appendsInPlace = true

    /// The part of `next` behind `shown`. Nil when the text before it or any of its attributes differ, and then the whole
    /// text has to be replaced.
    static func addition(from shown: NSAttributedString, to next: NSAttributedString) -> NSAttributedString? {
        let length = shown.length
        guard length > 0, next.length > length,
              next.attributedSubstring(from: NSRange(location: 0, length: length)).isEqual(to: shown) else { return nil }
        return next.attributedSubstring(from: NSRange(location: length, length: next.length - length))
    }

    /// Puts `addition` at the end in one editing transaction.
    @MainActor
    static func append(_ addition: NSAttributedString, to storage: NSTextStorage, content: NSTextContentManager?) {
        func edit() {
            storage.beginEditing()
            storage.replaceCharacters(in: NSRange(location: storage.length, length: 0), with: addition)
            storage.endEditing()
        }
        if let content { content.performEditingTransaction(edit) } else { edit() }
    }
}

#if canImport(UIKit)
/// A container without a lower end. UITextView makes its own container as high as the view, so every measurement stretches
/// and shrinks it, and each time TextKit lays the whole text out again.
private final class ThreadMarkdownEndlessContainer: NSTextContainer {
    override var size: CGSize {
        get { super.size }
        set {
            let endless = CGSize(width: newValue.width, height: .greatestFiniteMagnitude)
            if super.size != endless { super.size = endless }
        }
    }
}

extension GoatSelectableProseUITextView {
    static func endless() -> GoatSelectableProseUITextView {
        let content = NSTextContentStorage(), layout = NSTextLayoutManager()
        let container = ThreadMarkdownEndlessContainer(size: CGSize(width: defaultContainerWidth, height: .greatestFiniteMagnitude))
        layout.textContainer = container
        content.addTextLayoutManager(layout)
        content.primaryTextLayoutManager = layout
        let view = GoatSelectableProseUITextView(frame: .zero, textContainer: container)
        view.ownContent = content
        return view
    }
}

extension SelectableMarkdownTextView {
    /// Puts `result` on screen. A text that only grew gets its new end behind the rest, which keeps its layout and the
    /// selection in it. Every other change replaces the whole text.
    func show(in view: GoatSelectableProseUITextView, _ coordinator: Coordinator) {
        let next = result.attributedString
        if appendsInPlace, let shown = coordinator.lastAppliedText, shown.length == view.textStorage.length,
           let addition = ThreadMarkdownLiveText.addition(from: shown, to: next) {
            let selection = view.selectedRange
            ThreadMarkdownLiveText.append(addition, to: view.textStorage, content: view.textLayoutManager?.textContentManager)
            if view.selectedRange != selection { view.selectedRange = selection }
            view.textGrew(by: addition)
        } else {
            view.attributedText = next
            view.textWasReplaced()
        }
        coordinator.lastAppliedText = next
        coordinator.lastAppliedCacheKey = result.cacheKey
        coordinator.lastAppliedHighlightInlineTokens = highlightInlineTokens
        view.markTextLayoutDirty()
    }
}
#endif
