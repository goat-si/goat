import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class ThreadReviewTests: XCTestCase {
    private let sampleThread = GoatThreadRef(environmentId: "env-local", threadId: "thr-review-test")

    private static let multiFilePatch = """
    diff --git a/Sources/Features/Review/Sample.swift b/Sources/Features/Review/Sample.swift
    index 1111111..2222222 100644
    --- a/Sources/Features/Review/Sample.swift
    +++ b/Sources/Features/Review/Sample.swift
    @@ -10,4 +10,5 @@ struct Sample {
         let a = 1
    -    let b = 2
    +    let b = 3
    +    let c = 4
     }
    \\ No newline at end of file
    diff --git a/Tests/GoatMobileiOSTests/SampleTests.swift b/Tests/GoatMobileiOSTests/SampleTests.swift
    new file mode 100644
    index 0000000..3333333
    --- /dev/null
    +++ b/Tests/GoatMobileiOSTests/SampleTests.swift
    @@ -0,0 +1,3 @@
    +import XCTest
    +final class SampleTests: XCTestCase {}
    +
    """

    private func makePreferences() -> (SettingsPreferences, MemoryPreferenceStorage) {
        let storage = MemoryPreferenceStorage()
        return (SettingsPreferences(storage: storage), storage)
    }

    // MARK: - Diff Parser

    func testDiffParserParsesMultiFilePatchAndStripsNoNewlineMarker() {
        let parsed = ReviewDiffParser.parse(diff: Self.multiFilePatch)
        guard case .files(let files, let fileCount, let additions, let deletions, let notice) = parsed else {
            return XCTFail("Expected parsed files, got \(parsed)")
        }
        XCTAssertEqual(fileCount, 2)
        XCTAssertEqual(files.count, 2)
        XCTAssertEqual(additions, 5)
        XCTAssertEqual(deletions, 1)
        XCTAssertNil(notice)

        let first = files[0]
        XCTAssertEqual(first.path, "Sources/Features/Review/Sample.swift")
        XCTAssertNil(first.previousPath)
        XCTAssertEqual(first.additions, 2)
        XCTAssertEqual(first.deletions, 1)
        XCTAssertEqual(first.lineRows.count, 5)
        XCTAssertEqual(first.lineRows[0].unifiedLineNumber, 10)
        XCTAssertEqual(first.lineRows[1].change, .delete)
        XCTAssertEqual(first.lineRows[1].oldLineNumber, 11)
        XCTAssertNil(first.lineRows[1].newLineNumber)
        XCTAssertEqual(first.lineRows[2].change, .add)
        XCTAssertEqual(first.lineRows[2].newLineNumber, 11)
        XCTAssertFalse(first.lineRows.contains { $0.content.contains("No newline") })

        let second = files[1]
        XCTAssertEqual(second.path, "Tests/GoatMobileiOSTests/SampleTests.swift")
        XCTAssertEqual(second.additions, 3)
        XCTAssertEqual(second.deletions, 0)
    }

    func testDiffParserHandlesTruncationMarkerMetadataOverrideNonTextLargeAndRawFallback() {
        // [truncated] marker
        let withMarker = Self.multiFilePatch + "\n[truncated]\n"
        let parsedMarker = ReviewDiffParser.parse(diff: withMarker)
        XCTAssertEqual(
            parsedMarker.notice,
            "Diff output hit the server size cap. Showing the available excerpt."
        )

        // Section metadata override (RN applyReviewDiffMetadata)
        let section = ThreadReviewSectionPayload(
            id: "git:branch-range",
            kind: .branchRange,
            title: "Changes",
            diff: Self.multiFilePatch,
            files: [
                ThreadReviewFileStat(path: "Sources/Features/Review/Sample.swift", additions: 42, deletions: 7),
                ThreadReviewFileStat(path: "Tests/GoatMobileiOSTests/SampleTests.swift", additions: 10, deletions: 0),
                ThreadReviewFileStat(path: "Sources/Other.swift", additions: 5, deletions: 2),
            ],
            truncated: true
        )
        let withMetadata = ReviewDiffParser.parse(diff: section.diff, section: section)
        guard case .files(let files, let fileCount, let additions, let deletions, let notice) = withMetadata else {
            return XCTFail("Expected .files")
        }
        XCTAssertEqual(fileCount, 3)
        XCTAssertEqual(additions, 57)
        XCTAssertEqual(deletions, 9)
        XCTAssertEqual(files[0].additions, 42)
        XCTAssertEqual(files[0].deletions, 7)
        XCTAssertEqual(
            notice,
            "This preview exceeds the size limit. Changes shown are incomplete. Counts include all changes."
        )

        // Non-text file suppression
        let pngDiff = """
        diff --git a/Assets/logo.png b/Assets/logo.png
        Binary files a/Assets/logo.png and b/Assets/logo.png differ
        """
        let pngParsed = ReviewDiffParser.parse(diff: pngDiff)
        guard case .files(let pngFiles, _, _, _, _) = pngParsed, let pngFile = pngFiles.first else {
            return XCTFail("Expected binary file entry")
        }
        XCTAssertEqual(
            pngFile.previewState,
            .suppressed(
                reason: .nonText,
                title: "Non-text file",
                message: "Diff preview is not available for this file format.",
                actionLabel: nil
            )
        )

        // Large diff (>400 lines)
        let bigBody = (1...405).map { "+let line\($0) = \($0)" }.joined(separator: "\n")
        let largeDiff = """
        diff --git a/Sources/Big.swift b/Sources/Big.swift
        --- /dev/null
        +++ b/Sources/Big.swift
        @@ -0,0 +1,405 @@
        \(bigBody)
        """
        let largeParsed = ReviewDiffParser.parse(diff: largeDiff)
        guard case .files(let largeFiles, _, _, _, _) = largeParsed, let largeFile = largeFiles.first else {
            return XCTFail("Expected large file")
        }
        XCTAssertEqual(
            largeFile.previewState,
            .suppressed(
                reason: .large,
                title: "Large diff",
                message: "Large diffs are not rendered by default.",
                actionLabel: "Load diff"
            )
        )

        // Raw fallback & empty
        if case .raw(let text, let reason, _) = ReviewDiffParser.parse(diff: "plain non-diff text") {
            XCTAssertEqual(text, "plain non-diff text")
            XCTAssertEqual(reason, "Unsupported diff format. Showing raw patch.")
        } else {
            XCTFail("Expected .raw fallback")
        }
        XCTAssertEqual(ReviewDiffParser.parse(diff: "   \n  "), .empty)
    }

    // MARK: - Test File Classifier & Section Menu

    func testChangedFileClassifierMatchesSharedContract() {
        XCTAssertTrue(ReviewChangedFileClassifier.isTestFile("src/foo.test.ts"))
        XCTAssertTrue(ReviewChangedFileClassifier.isTestFile("pkg/bar_test.go"))
        XCTAssertTrue(ReviewChangedFileClassifier.isTestFile("Tests/GoatMobileiOSTests/ThreadReviewTests.swift"))
        XCTAssertTrue(ReviewChangedFileClassifier.isTestFile("src/__mocks__/client.ts"))
        XCTAssertTrue(ReviewChangedFileClassifier.isTestFile("src/MockClock.ts"))
        XCTAssertTrue(ReviewChangedFileClassifier.isTestFile("src/ui.snap"))
        XCTAssertTrue(ReviewChangedFileClassifier.isTestFile("fixtures/sample.json"))

        XCTAssertFalse(ReviewChangedFileClassifier.isTestFile("src/Mockup.ts"))
        XCTAssertFalse(ReviewChangedFileClassifier.isTestFile("Sources/Latest.swift"))
        XCTAssertFalse(ReviewChangedFileClassifier.isTestFile("Sources/App.swift"))
        XCTAssertFalse(ReviewChangedFileClassifier.isTestFile("pnpm-lock.yaml"))
        XCTAssertFalse(ReviewChangedFileClassifier.isTestFile("README.md"))
        XCTAssertEqual(ReviewChangedFileClassifier.classify("requirements.txt"), .code)
        XCTAssertEqual(ReviewChangedFileClassifier.classify("README.md"), .docs)
        XCTAssertEqual(ReviewChangedFileClassifier.classify("pnpm-lock.yaml"), .generated)
    }

    func testSectionMenuClassifiesChangesUncommittedLatestTurnAndTurns() {
        let sections = PreviewReviewAndGitBacking.sampleReviewSections()
        let menu = ReviewSectionMenu.build(from: sections)
        XCTAssertEqual(menu.branchChanges?.id, "git:branch-range")
        XCTAssertEqual(menu.workingTree?.id, "git:working-tree")
        XCTAssertEqual(menu.latestTurn?.id, "turn:2")
        XCTAssertEqual(menu.turns.map(\.id), ["turn:2"])
    }

    // MARK: - ThreadReviewSelection (PR #6569 Integration)

    func testSharedThreadReviewSelectionOpensOnSelectedSectionAndFallsBackWhenCleared() async {
        defer { ThreadReviewSelection.shared.select(sectionID: nil, for: sampleThread) }

        let client = PreviewGoatCoreClient()
        let (prefs, _) = makePreferences()
        ThreadReviewSelection.shared.select(sectionID: "turn:2", for: sampleThread)

        let vm = ThreadReviewViewModel(
            thread: sampleThread,
            client: client,
            preferences: prefs,
            reviewSelection: .shared,
            selectionStore: ThreadReviewSelectionStore(),
            commentStore: ThreadReviewCommentSelectionStore(),
            feedbackStore: ThreadGitActionFeedbackStore()
        )
        await vm.load()
        XCTAssertEqual(vm.selectedSection?.id, "turn:2")
        XCTAssertEqual(vm.headerTitle, "Turn 2")

        // Clearing shared selection falls back to git:branch-range on next load.
        ThreadReviewSelection.shared.select(sectionID: nil, for: sampleThread)
        await vm.load()
        XCTAssertEqual(vm.selectedSection?.id, "git:branch-range")
        XCTAssertEqual(vm.headerTitle, "Changes")

        // Selecting a section writes back to ThreadReviewSelection.shared.
        vm.selectSection("git:working-tree")
        XCTAssertEqual(ThreadReviewSelection.shared.selectedSectionID(for: sampleThread), "git:working-tree")
        XCTAssertEqual(vm.selectedSection?.id, "git:working-tree")
    }

    // MARK: - Empty State, Preferences (Hide Tests & Word Wrap), File Toggle, Refresh, Fail-Closed

    func testEmptyStateHideTestFilesWordWrapFileToggleAndPullToRefresh() async {
        let client = PreviewGoatCoreClient()
        client.configurePreviewReviewSections([], for: sampleThread.threadId)
        let (prefs, storage) = makePreferences()

        let vm = ThreadReviewViewModel(
            thread: sampleThread,
            client: client,
            preferences: prefs,
            reviewSelection: ThreadReviewSelection(),
            selectionStore: ThreadReviewSelectionStore(),
            commentStore: ThreadReviewCommentSelectionStore(),
            feedbackStore: ThreadGitActionFeedbackStore()
        )
        await vm.load()
        XCTAssertNil(vm.selectedSection)
        XCTAssertEqual(vm.headerTitle, "Review changes")
        XCTAssertTrue(vm.visibleFiles.isEmpty)

        // U5-09: Pull-to-refresh picks up new sections.
        client.configurePreviewReviewSections(
            [
                ThreadReviewSectionPayload(
                    id: "git:branch-range",
                    kind: .branchRange,
                    title: "Changes",
                    diff: Self.multiFilePatch
                ),
            ],
            for: sampleThread.threadId
        )
        await vm.refresh()
        XCTAssertEqual(vm.visibleFiles.count, 2)

        // U5-05: Hide test files persists to SettingsPreferences.
        XCTAssertFalse(vm.hideTestFiles)
        vm.toggleHideTestFiles()
        XCTAssertTrue(vm.hideTestFiles)
        XCTAssertEqual(vm.visibleFiles.count, 1)
        XCTAssertEqual(vm.hiddenTestFileCount, 1)
        XCTAssertEqual(vm.visibleFiles[0].path, "Sources/Features/Review/Sample.swift")

        let reloadedPrefs = SettingsPreferences(storage: storage)
        XCTAssertTrue(reloadedPrefs.document.resolvedPullRequestHideTestFiles)

        // U5-08: codeWordBreak drives wordWrap.
        XCTAssertFalse(vm.wordWrap)
        prefs.update { $0.codeWordBreak = true }
        XCTAssertTrue(vm.wordWrap)

        // U5-02: File selection expands collapsed file and re-tapping clears selection.
        let fileID = vm.visibleFiles[0].id
        vm.toggleFileExpanded(fileID)
        XCTAssertFalse(vm.isFileExpanded(fileID))
        vm.selectFile(fileID)
        XCTAssertEqual(vm.selectedFileID, fileID)
        XCTAssertTrue(vm.isFileExpanded(fileID))
        vm.selectFile(fileID)
        XCTAssertNil(vm.selectedFileID)
    }

    func testUnconfiguredClientFailsClosedWithErrorMessage() async {
        let (prefs, _) = makePreferences()
        let vm = ThreadReviewViewModel(
            thread: sampleThread,
            client: UnconfiguredGoatCoreClient(),
            preferences: prefs,
            reviewSelection: ThreadReviewSelection(),
            selectionStore: ThreadReviewSelectionStore(),
            commentStore: ThreadReviewCommentSelectionStore(),
            feedbackStore: ThreadGitActionFeedbackStore()
        )
        await vm.load()
        XCTAssertNotNil(vm.errorMessage)
        XCTAssertTrue(vm.sections.isEmpty)
        XCTAssertNil(vm.selectedSection)
    }

    // MARK: - Line Tap, Long-Press Range Selection & <review_comment> Formatting (U5-03)

    func testTapLongPressRangeSelectionAndCommentFormatting() async throws {
        let client = PreviewGoatCoreClient()
        client.configurePreviewReviewSections(
            [
                ThreadReviewSectionPayload(
                    id: "git:branch-range",
                    kind: .branchRange,
                    title: "Changes",
                    diff: Self.multiFilePatch,
                    diffHash: "hash-1"
                ),
            ],
            for: sampleThread.threadId
        )
        let (prefs, _) = makePreferences()
        let commentStore = ThreadReviewCommentSelectionStore()
        let vm = ThreadReviewViewModel(
            thread: sampleThread,
            client: client,
            preferences: prefs,
            reviewSelection: ThreadReviewSelection(),
            selectionStore: ThreadReviewSelectionStore(),
            commentStore: commentStore,
            feedbackStore: ThreadGitActionFeedbackStore()
        )
        await vm.load()
        let file = vm.visibleFiles[0]

        // Single tap opens comment sheet directly.
        let shouldOpenSheet = vm.tapLine(file: file, lineIndex: 2)
        XCTAssertTrue(shouldOpenSheet)
        let singleTarget = try XCTUnwrap(vm.activeCommentTarget)
        XCTAssertEqual(ReviewCommentFormatter.selectionLabel(for: singleTarget), "Line 11")
        XCTAssertEqual(ReviewCommentFormatter.formatSelectedRangeLabel(singleTarget), "+11")

        // Long press starts range selection.
        vm.longPressLine(file: file, lineIndex: 2)
        XCTAssertEqual(vm.selectionActionTitle, "Select range end")
        XCTAssertFalse(vm.canOpenRangeComment)
        XCTAssertEqual(vm.selectedLineIDs, [file.lineRows[2].id])

        // Tapping another line in same file completes range without immediately opening sheet.
        let openedOnRangeEnd = vm.tapLine(file: file, lineIndex: 3)
        XCTAssertFalse(openedOnRangeEnd)
        XCTAssertTrue(vm.canOpenRangeComment)
        XCTAssertEqual(vm.selectionActionTitle, "Comment on +11 to +12")
        XCTAssertEqual(vm.selectedLineIDs, [file.lineRows[2].id, file.lineRows[3].id])

        let rangeTarget = try XCTUnwrap(vm.activeCommentTarget)
        XCTAssertEqual(ReviewCommentFormatter.selectionLabel(for: rangeTarget), "Lines 11-12")
        let formatted = ReviewCommentFormatter.formatCommentContext(
            target: rangeTarget,
            comment: "  Check both constants  "
        )
        XCTAssertTrue(formatted.hasPrefix(
            #"<review_comment sectionId="git:branch-range" sectionTitle="Changes" filePath="Sources/Features/Review/Sample.swift" startIndex="2" endIndex="3" rangeLabel="+11 to +12">"#
        ))
        XCTAssertTrue(formatted.contains("Check both constants"))
        XCTAssertTrue(formatted.contains("```diff\n@@ -0,0 +11,2 @@\n+    let b = 3\n+    let c = 4\n```"))
        XCTAssertTrue(formatted.hasSuffix("</review_comment>"))

        // Changing section clears selection.
        vm.selectSection("git:working-tree")
        XCTAssertNil(vm.selectionActionTitle)
        XCTAssertNil(vm.activeCommentTarget)
    }

    func testCommentFormatterHandlesMixedRangeDeletionsAndBacktickEscaping() {
        let deletedLines = [
            ReviewRenderableLineRow(id: "d1", change: .delete, oldLineNumber: 10, newLineNumber: nil, content: "old1"),
            ReviewRenderableLineRow(id: "d2", change: .delete, oldLineNumber: 11, newLineNumber: nil, content: "```code```"),
            ReviewRenderableLineRow(id: "d3", change: .delete, oldLineNumber: 12, newLineNumber: nil, content: "old3"),
        ]
        let deletedTarget = ReviewCommentTarget(
            sectionId: "turn:1",
            sectionTitle: "Turn \"1\" & <all>",
            filePath: "a.swift",
            lines: deletedLines,
            startIndex: 0,
            endIndex: 2
        )
        XCTAssertEqual(ReviewCommentFormatter.formatSelectedRangeLabel(deletedTarget), "-10 to -12")
        let formatted = ReviewCommentFormatter.formatCommentContext(target: deletedTarget, comment: "Needs fix")
        XCTAssertTrue(formatted.contains(#"sectionTitle="Turn &quot;1&quot; &amp; &lt;all&gt;""#))
        XCTAssertTrue(formatted.contains("````diff"))
        XCTAssertTrue(formatted.contains("\n````\n</review_comment>"))

        let unnumbered = ReviewCommentTarget(
            sectionId: "turn:1",
            sectionTitle: "Turn 1",
            filePath: "a.swift",
            lines: [ReviewRenderableLineRow(id: "u1", change: .context, oldLineNumber: nil, newLineNumber: nil, content: "x")],
            startIndex: 0,
            endIndex: 0
        )
        XCTAssertEqual(ReviewCommentFormatter.formatSelectedRangeLabel(unnumbered), "line")
        XCTAssertEqual(ReviewCommentFormatter.selectionLabel(for: unnumbered), "File comment")
    }

    func testParserDecodesGitOctalUtf8AndEscapedQuotedPaths() {
        // UTF-8 bytes: 한 = 0xED 0x95 0x9C (\355\225\234), 글 = 0xEA 0xB8 0x80 (\352\270\200)
        let quotedDiff = #"""
        diff --git "a/docs/\355\225\234\352\270\200 \"quote\"\\file.swift" "b/docs/\355\225\234\352\270\200 \"quote\"\\file.swift"
        --- "a/docs/\355\225\234\352\270\200 \"quote\"\\file.swift"
        +++ "b/docs/\355\225\234\352\270\200 \"quote\"\\file.swift"
        @@ -1,1 +1,2 @@
         let a = 1
        +let b = 2
        diff --git a/old.swift "b/docs/\355\225\234\352\270\200.test.swift"
        rename from old.swift
        rename to "docs/\355\225\234\352\270\200.test.swift"
        """#
        let section = ThreadReviewSectionPayload(
            id: "turn:9",
            kind: .turn,
            title: "Turn 9",
            diff: quotedDiff,
            files: [
                ThreadReviewFileStat(path: #"docs/한글 "quote"\file.swift"#, additions: 1, deletions: 0),
                ThreadReviewFileStat(path: "docs/한글.test.swift", additions: 0, deletions: 0),
            ]
        )

        let parsed = ReviewDiffParser.parse(diff: section.diff, section: section)
        guard case .files(let files, let fileCount, let additions, let deletions, _) = parsed else {
            return XCTFail("Expected .files, got \(parsed)")
        }
        XCTAssertEqual(fileCount, 2)
        XCTAssertEqual(additions, 1)
        XCTAssertEqual(deletions, 0)
        XCTAssertEqual(files.map(\.path), [
            #"docs/한글 "quote"\file.swift"#,
            "docs/한글.test.swift",
        ])
        XCTAssertEqual(files[1].previousPath, "old.swift")
        XCTAssertFalse(ReviewChangedFileClassifier.isTestFile(files[0].path))
        XCTAssertTrue(ReviewChangedFileClassifier.isTestFile(files[1].path))

        let target = ReviewCommentTarget(
            sectionId: "turn:9",
            sectionTitle: "Turn 9",
            filePath: files[0].path,
            lines: files[0].lineRows,
            startIndex: 0,
            endIndex: 0
        )
        let xml = ReviewCommentFormatter.formatCommentContext(target: target, comment: "Check path")
        XCTAssertTrue(xml.contains(#"filePath="docs/한글 &quot;quote&quot;\file.swift""#))
    }

    // MARK: - Source Hygiene Gate (No Invented Labels)

    func testReviewSourcesContainZeroForbiddenInventedLabels() throws {
        let reviewDir = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/mobile-ios
            .appendingPathComponent("Sources/Features/Review", isDirectory: true)

        let forbidden = [
            "Diff Viewer",
            "Working Tree",
            "Branch Base",
            "Unreviewed",
            "Mark reviewed",
        ]

        let urls = try FileManager.default.contentsOfDirectory(
            at: reviewDir,
            includingPropertiesForKeys: nil
        ).filter { $0.pathExtension == "swift" }
        XCTAssertGreaterThanOrEqual(urls.count, 5)

        var violations: [String] = []
        for url in urls {
            let content = try String(contentsOf: url, encoding: .utf8)
            for label in forbidden where content.contains(label) {
                violations.append("\(url.lastPathComponent) contains forbidden label \"\(label)\"")
            }
        }
        XCTAssertEqual(violations, [])
    }

    func testChangedFilesToggleHiddenOnCompactWidthAndNoCompactSheetExists() async throws {
        let client = PreviewGoatCoreClient()
        let (prefs, _) = makePreferences()
        let vm = ThreadReviewViewModel(
            thread: sampleThread,
            client: client,
            preferences: prefs,
            reviewSelection: ThreadReviewSelection(),
            selectionStore: ThreadReviewSelectionStore(),
            commentStore: ThreadReviewCommentSelectionStore(),
            feedbackStore: ThreadGitActionFeedbackStore()
        )
        await vm.load()
        XCTAssertFalse(vm.visibleFiles.isEmpty)
        XCTAssertFalse(vm.showsChangedFilesToggle(supportsAuxiliaryPane: false))
        XCTAssertTrue(vm.showsChangedFilesToggle(supportsAuxiliaryPane: true))

        let screenURL = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Review/ThreadReviewScreen.swift")
        let source = try String(contentsOf: screenURL, encoding: .utf8)
        XCTAssertFalse(source.contains("compactChangedFilesPresented"))
        XCTAssertFalse(source.contains("openURL"))
    }

    func testReviewViewPRQuickActionRoutesInAppWhenRegisteredAndHidesUntilThen() async throws {
        let client = PreviewGoatCoreClient()
        let status = ThreadGitStatusSnapshot(
            isRepo: true,
            refName: "feat/pr-route",
            isDefaultRef: false,
            hasPrimaryRemote: true,
            hasUpstream: true,
            hasWorkingTreeChanges: false,
            aheadCount: 0,
            behindCount: 0,
            pr: ThreadGitPullRequestInfo(
                number: 42,
                state: "open",
                url: "https://github.com/goat-si/goat/pull/42"
            ),
            projectId: "proj-goat"
        )
        client.configurePreviewGitStatus(status, for: sampleThread.threadId)
        let (prefs, _) = makePreferences()
        let vm = ThreadReviewViewModel(
            thread: sampleThread,
            client: client,
            preferences: prefs,
            reviewSelection: ThreadReviewSelection(),
            selectionStore: ThreadReviewSelectionStore(),
            commentStore: ThreadReviewCommentSelectionStore(),
            feedbackStore: ThreadGitActionFeedbackStore()
        )
        await vm.load()
        XCTAssertEqual(vm.quickGitAction.kind, .openPR)
        XCTAssertFalse(vm.showsQuickGitAction(canOpenPullRequest: false))
        XCTAssertTrue(vm.showsQuickGitAction(canOpenPullRequest: true))

        let expectedRoute = GoatRoute.pullRequest(
            environmentId: sampleThread.environmentId,
            projectId: "proj-goat",
            repository: "goat-si/goat",
            number: 42,
            host: "github.com",
            threadId: sampleThread.threadId,
            navigationUrl: "https://github.com/goat-si/goat/pull/42"
        )
        let unregisteredNav = GoatNavigator(registry: GoatDestinationRegistry())
        await vm.runQuickGitAction(navigator: unregisteredNav)
        XCTAssertTrue(unregisteredNav.path.isEmpty)

        // Register real S12 pull request routes so `navigator.canOpen(.pullRequest)` is true.
        let registry = GoatDestinationRegistry()
        let coordinator = PullRequestCoordinatorStore(
            client: client,
            preferences: PullRequestPreferencesStore(
                storage: MemoryPullRequestStorage(),
                settingsPreferences: SettingsPreferences(storage: MemoryPreferenceStorage())
            )
        )
        PullRequestsDestinations.register(into: registry, coordinator: coordinator)
        let registeredNav = GoatNavigator(registry: registry)
        XCTAssertTrue(registeredNav.canOpen(.pullRequest))
        XCTAssertTrue(ThreadGitPullRequestRouting.canOpen(route: vm.openPullRequestRoute, navigator: registeredNav))
        await vm.runQuickGitAction(navigator: registeredNav)
        XCTAssertEqual(registeredNav.path.last, expectedRoute)

        // Unparseable PR URL hides View PR even when `.pullRequest` is registered.
        let unparseable = ThreadGitStatusSnapshot(
            isRepo: true,
            refName: "feat/ship",
            isDefaultRef: false,
            hasPrimaryRemote: true,
            hasUpstream: true,
            pr: ThreadGitPullRequestInfo(
                number: 42,
                state: "open",
                url: "https://example.com/not-a-pr",
                repository: "goat-si/goat"
            ),
            projectId: "proj-goat"
        )
        client.configurePreviewGitStatus(unparseable, for: sampleThread.threadId)
        await vm.refresh()
        XCTAssertNil(vm.openPullRequestRoute)
        XCTAssertFalse(vm.showsQuickGitAction(canOpenPullRequest: true))
    }
}
