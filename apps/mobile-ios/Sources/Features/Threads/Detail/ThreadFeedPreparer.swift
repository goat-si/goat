import os
import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Gets replies ready that are not laid out yet, so that a row that comes on screen finds its text parsed, colored and built. The
/// caches that rows read hold the results. What is missing in them is made when the row comes, as if nobody had prepared it.
///
/// Parsing and coloring run off the main thread. The strings are built on it, because links and formulas in them need it, in
/// slices of about a millisecond.
@MainActor
final class ThreadFeedPreparer {
    /// What the look of a reply depends on besides its text. Rows ask the caches with the same values.
    struct Style: Equatable {
        var palette: GoatColorPalette
        var fontSize: CGFloat
        var workspaceRoot: String?
        var canOpenFeedFile: Bool
        var canOpenFeedMedia: Bool
    }

    /// This many visible heights beyond the rows that are laid out, which reach one to two of them beyond the screen.
    static let reach: CGFloat = 2
    static let mostRows = 16
    /// The caches also hold what is on screen, so not too much may come at once.
    static let mostLetters = 48_000
    private static let slice = Duration.milliseconds(1)
    private static let pause = Duration.milliseconds(6)

    private struct Job {
        let id: String
        let message: ThreadMessageItem
        /// Not the whole text, because this is asked with each step of the window.
        var key: String { "\(message.body.utf8.count):\(id)" }
    }

    private var style: Style?
    private var jobs: [Job] = []
    private var task: Task<Void, Never>?
    /// Replies that were prepared with this style.
    private var ready: Set<String> = []
    private var observers: [CacheNotificationToken] = []

    #if DEBUG
    var isPausedForTesting = false
    nonisolated static let whileParsingForTesting = OSAllocatedUnfairLock<(@Sendable () -> Void)?>(initialState: nil)
    #endif
    var isWorking: Bool { task != nil }
    var waiting: [String] { jobs.map(\.id) }

    init() {
        var names: [Notification.Name] = [.goatVolatileCachesShouldTrim]
        #if canImport(UIKit)
        names.append(UIApplication.didReceiveMemoryWarningNotification)
        #endif
        observers = names.map { name in
            CacheNotificationToken(NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.cancel() }
            })
        }
    }

    func use(_ style: Style) {
        guard style != self.style else { return }
        self.style = style
        ready = []
    }

    /// Nothing more is prepared until the next rows are asked for.
    func cancel() {
        task?.cancel()
        task = nil
        jobs = []
        ready = []
    }

    /// Prepares the replies next to the rows that are laid out. Those in the direction of the scroll come first. What was asked
    /// for before and has not begun is dropped.
    func prepare(_ rows: [ThreadFeedRow], around range: Range<Int>, screen: CGFloat, goesDown: Bool, height: (ThreadFeedRow) -> CGFloat) {
        #if DEBUG
        if isPausedForTesting { return }
        #endif
        guard style != nil, range.upperBound <= rows.count else { return }
        func side(_ indices: some Sequence<Int>) -> [Job] {
            var left = screen * Self.reach, found: [Job] = []
            for index in indices {
                guard left > 0, found.count < Self.mostRows else { break }
                left -= height(rows[index])
                if let job = Self.job(for: rows[index]), !ready.contains(job.key) { found.append(job) }
            }
            return found
        }
        let above = side((0..<range.lowerBound).reversed()), below = side(range.upperBound..<rows.count)
        var letters = 0
        jobs = (goesDown ? below + above : above + below).prefix(Self.mostRows).prefix { job in
            letters += job.message.body.utf8.count
            // One that is too long by itself is still prepared, because it costs the most when it comes.
            return letters <= Self.mostLetters || letters == job.message.body.utf8.count
        }
        guard task == nil, !jobs.isEmpty else { return }
        task = Task(priority: .utility) { [weak self] in
            while !Task.isCancelled, await self?.prepareNext() == true {}
            if !Task.isCancelled { self?.task = nil }
        }
    }

    /// Only settled replies. Questions are short, and all other rows have little text.
    private static func job(for row: ThreadFeedRow) -> Job? {
        guard case .message(let model) = row else { return nil }
        let message = model.message.item
        guard message.role == .assistant, !message.isStreaming, message.inputAttribution == nil, message.scheduledTaskId == nil, !message.body.isEmpty
        else { return nil }
        return Job(id: row.id, message: message)
    }

    private func prepareNext() async -> Bool {
        guard let style, !jobs.isEmpty else { return false }
        let job = jobs.removeFirst()
        guard case .standard(let text) = ThreadMessageClassificationCache.shared.classify(message: job.message) else {
            ready.insert(job.key)
            return true
        }
        let changes = ThreadRNFeedStyle.textCacheClears
        let palette = style.palette
        let work = Task.detached(priority: .utility) { () -> (document: RustRichMarkdownParsedDocument, segments: [[ThreadMarkdownProseEntry]])? in
            guard !Task.isCancelled else { return nil }
            let (document, segments) = ThreadRNFeedStyle.parsingAhead.withLock {
                #if DEBUG
                Self.whileParsingForTesting.withLock { $0 }?()
                #endif
                let document = RustRichMarkdownBridge.parseDocumentCached(text)
                return (document, ThreadMarkdownRendererSegments.segments(of: document.renderBlocks, in: document))
            }
            for case .codeBlock(_, let language, let code) in document.renderBlocks {
                guard !Task.isCancelled else { return nil }
                guard ThreadRichFenceRoute.route(language: language, isClosed: true) == .code else { continue }
                _ = ThreadCodeBlockView.highlightedText(
                    code: code, language: ThreadRichFenceRoute.fenceLanguage(language), palette: palette, isDark: ThreadRNFeedStyle.isDark(palette)
                )
            }
            return (document, segments.compactMap { if case .proseGroup(_, let entries) = $0 { entries } else { nil } })
        }
        let parsed = await withTaskCancellationHandler { await work.value } onCancel: { work.cancel() }
        guard let parsed, !Task.isCancelled, changes == ThreadRNFeedStyle.textCacheClears, style == self.style else { return !Task.isCancelled }
        let clock = ContinuousClock()
        var began = clock.now
        for entries in parsed.segments {
            _ = ThreadMarkdownProseGroupBuilder.buildProseResult(
                entries: entries, rustDoc: parsed.document, palette: palette, isMutedProse: false, insideBorderedSurface: false,
                fontSize: style.fontSize, workspaceRoot: style.workspaceRoot,
                canOpenFeedFile: style.canOpenFeedFile, canOpenFeedMedia: style.canOpenFeedMedia
            )
            guard clock.now - began > Self.slice else { continue }
            try? await Task.sleep(for: Self.pause)
            guard !Task.isCancelled, style == self.style else { return !Task.isCancelled }
            began = clock.now
        }
        if ready.count > 512 { ready = [] }
        ready.insert(job.key)
        return true
    }
}
