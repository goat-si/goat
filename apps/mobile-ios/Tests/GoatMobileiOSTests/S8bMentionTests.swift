import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(AppKit)
import AppKit
#endif

/// P5B2-03: composer @ mentions through lane 12B's trigger engine (RN ThreadComposer.tsx:209,381).
final class S8bMentionTests: XCTestCase {
    private let tokens = FileSearchMatchItem(
        path: "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift",
        name: "GoatTokens.swift",
        kind: .file,
        score: 90
    )

    func testFileCandidatesCarryNameParentAndALinkInsertion() {
        let candidate = ComposerMentionSource.fileCandidates([tokens])[0]
        XCTAssertEqual(candidate.kind, .file)
        XCTAssertEqual(candidate.title, "GoatTokens.swift")
        XCTAssertEqual(candidate.subtitle, "apps/mobile-ios/Sources/DesignSystem")
        XCTAssertEqual(candidate.action, .insert("[GoatTokens.swift](apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift)"))
    }

    func testBareMentionHidesCategoriesWithoutANativeSource() throws {
        let trigger = try XCTUnwrap(ComposerMentionSource.mentionTrigger(text: "@", cursorUTF16: 1))
        let ids = ComposerMentionSource.rows(trigger: trigger, candidates: []).map(\.id)
        XCTAssertTrue(ids.contains("category:file"))
        XCTAssertFalse(ids.contains("category:skill") || ids.contains("category:app") || ids.contains("category:thread"))
    }

    func testTypedMentionRanksFilesUnderFilesAndFolders() throws {
        let trigger = try XCTUnwrap(ComposerMentionSource.mentionTrigger(text: "look at @goatto", cursorUTF16: 15))
        XCTAssertEqual(ComposerMentionSource.fileQuery(for: trigger), "goatto")
        let rows = ComposerMentionSource.rows(trigger: trigger, candidates: ComposerMentionSource.fileCandidates([tokens]))
        XCTAssertEqual(rows.first?.title, "GoatTokens.swift")
        XCTAssertEqual(rows.first?.section, "Files & folders")
    }

    func testTriggerAndInsertionUseUTF16CaretWithHangulAndEmoji() throws {
        let text = "안녕 😀 @Goa 다음"
        let caret = ("안녕 😀 @Goa" as NSString).length
        let trigger = try XCTUnwrap(ComposerMentionSource.mentionTrigger(text: text, cursorUTF16: caret))
        XCTAssertEqual(trigger.query, "Goa")
        let candidate = ComposerMentionSource.fileCandidates([tokens])[0]
        let applied = applyComposerTriggerAction(candidate.action, trigger: trigger, text: text)
        XCTAssertTrue(applied.text.hasPrefix("안녕 😀 [GoatTokens.swift](apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift)"))
        XCTAssertTrue(applied.text.hasSuffix("다음"))
        let expectedCaret = ("안녕 😀 [GoatTokens.swift](apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift) " as NSString).length
        XCTAssertEqual(applied.cursorUTF16, expectedCaret)
    }

    func testPreviewFileSearchFeedsCandidates() async throws {
        let matches = try await PreviewGoatCoreClient().searchFiles(threadID: "thr-ios-scaffold", query: "Goat", limit: 20)
        XCTAssertFalse(ComposerMentionSource.fileCandidates(matches).isEmpty)
    }

    func testComposerMountsLane12BMenuForMentions() throws {
        let source = try ComposerSourceScan.composerSources()
        XCTAssertTrue(source.contains("ComposerTriggerMenuView("))
        XCTAssertTrue(source.contains("ComposerMentionMenu("))
        XCTAssertTrue(source.contains("textViewDidChangeSelection"))
    }

    // MARK: P8B1-14

    private final class ManualDebounceClock: @unchecked Sendable {
        private let lock = NSLock()
        private var waiters: [Int: CheckedContinuation<Void, any Error>] = [:]
        private var scheduleWaiters: [(count: Int, continuation: CheckedContinuation<Void, Never>)] = []
        private var nextID = 0
        private var registeredCount = 0
        private var recorded: [Duration] = []

        var durations: [Duration] { lock.withLock { recorded } }

        func wait(_ duration: Duration) async throws {
            let id = lock.withLock { () -> Int in
                nextID += 1
                recorded.append(duration)
                return nextID
            }
            try await withTaskCancellationHandler {
                try await withCheckedThrowingContinuation { continuation in
                    let (cancelled, ready) = lock.withLock { () -> (Bool, [CheckedContinuation<Void, Never>]) in
                        if Task.isCancelled { return (true, []) }
                        waiters[id] = continuation
                        registeredCount += 1
                        var satisfied: [CheckedContinuation<Void, Never>] = []
                        scheduleWaiters.removeAll { entry in
                            if registeredCount >= entry.count {
                                satisfied.append(entry.continuation)
                                return true
                            }
                            return false
                        }
                        return (false, satisfied)
                    }
                    for waiter in ready { waiter.resume() }
                    if cancelled { continuation.resume(throwing: CancellationError()) }
                }
            } onCancel: { [self] in
                let pending = lock.withLock { waiters.removeValue(forKey: id) }
                pending?.resume(throwing: CancellationError())
            }
        }

        func waitUntilScheduled(count: Int) async {
            await withCheckedContinuation { continuation in
                let ready = lock.withLock { () -> Bool in
                    if registeredCount >= count { return true }
                    scheduleWaiters.append((count, continuation))
                    return false
                }
                if ready { continuation.resume() }
            }
        }

        func resumeAll() {
            let pending = lock.withLock { () -> [CheckedContinuation<Void, any Error>] in
                let values = Array(waiters.values)
                waiters.removeAll()
                return values
            }
            for continuation in pending { continuation.resume() }
        }
    }

    private final class QueryRecorder: @unchecked Sendable {
        private let lock = NSLock()
        private var recorded: [String] = []
        var queries: [String] { lock.withLock { recorded } }
        var result: [FileSearchMatchItem] = []

        func run(_ query: String) -> [FileSearchMatchItem] {
            lock.withLock {
                recorded.append(query)
                return result
            }
        }
    }

    @MainActor
    func testP8B114MentionSearchDebouncesRapidKeystrokes() async {
        let clock = ManualDebounceClock()
        let recorder = QueryRecorder()
        recorder.result = [tokens]
        let search = ComposerMentionSearch(debounceDuration: .milliseconds(200), sleep: clock.wait) { query in
            recorder.run(query)
        }

        let first = Task { await search.load("g") }
        await clock.waitUntilScheduled(count: 1)
        let second = Task { await search.load("go") }
        await clock.waitUntilScheduled(count: 2)
        let third = Task { await search.load("goat") }
        await clock.waitUntilScheduled(count: 3)

        XCTAssertEqual(recorder.queries, [], "rapid keystrokes must wait for the debounce before calling search")
        XCTAssertEqual(clock.durations, [.milliseconds(200), .milliseconds(200), .milliseconds(200)])
        XCTAssertTrue(search.isLoading)

        clock.resumeAll()
        await first.value
        await second.value
        await third.value

        XCTAssertEqual(recorder.queries, ["goat"], "only the newest keystroke reaches search after debounce")
        XCTAssertEqual(search.candidates.map(\.title), ["GoatTokens.swift"])
        XCTAssertFalse(search.isLoading)

        // Clearing the trigger before debounce expires must not invoke search.
        let cleared = Task { await search.load("cancel") }
        await clock.waitUntilScheduled(count: 4)
        await search.load(nil)
        clock.resumeAll()
        await cleared.value
        XCTAssertEqual(recorder.queries, ["goat"])
        XCTAssertFalse(search.isLoading)
    }

    #if canImport(AppKit)
    @MainActor
    func testP8B114RetryButtonHasMinimum44PtTouchTarget() {
        let menu = ComposerTriggerMenuView(
            kind: .path,
            rows: [],
            emptyMessage: "Search failed.",
            onSelect: { _ in },
            onDismiss: {},
            onRetry: {}
        )
        let host = NSHostingView(rootView: menu.retryButton(action: {}))
        let size = host.fittingSize
        XCTAssertGreaterThanOrEqual(size.width, 44, "Retry button width must be at least 44pt")
        XCTAssertGreaterThanOrEqual(size.height, 44, "Retry button height must be at least 44pt")
    }
    #endif
}
