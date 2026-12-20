package si.goat.mobile.preview

import si.goat.mobile.features.devtools.DiffFileDetail
import si.goat.mobile.features.devtools.DiffFileStatus
import si.goat.mobile.features.devtools.DiffFileSummaryItem
import si.goat.mobile.features.devtools.DiffHunkItem
import si.goat.mobile.features.devtools.DiffLineItem
import si.goat.mobile.features.devtools.DiffLineKind
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.features.devtools.FileEntryKind
import si.goat.mobile.features.devtools.FileLineItem
import si.goat.mobile.features.devtools.FileLineSliceItem
import si.goat.mobile.features.devtools.FilePreviewMetaItem
import si.goat.mobile.features.devtools.FilePreviewResult
import si.goat.mobile.features.devtools.FileTreeEntryItem
import si.goat.mobile.features.devtools.PrCheckConclusion
import si.goat.mobile.features.devtools.PrCheckRollupItem
import si.goat.mobile.features.devtools.PrCheckRollupState
import si.goat.mobile.features.devtools.PrCheckRunItem
import si.goat.mobile.features.devtools.PrCheckStatus
import si.goat.mobile.features.devtools.PrDetailItem
import si.goat.mobile.features.devtools.PrMergeableState
import si.goat.mobile.features.devtools.PrReviewCommentItem
import si.goat.mobile.features.devtools.PrReviewEvent
import si.goat.mobile.features.devtools.PrState
import si.goat.mobile.features.devtools.PrSummaryItem
import si.goat.mobile.features.devtools.TerminalCursor
import si.goat.mobile.features.devtools.TerminalDimensions
import si.goat.mobile.features.devtools.TerminalMetadata
import si.goat.mobile.features.devtools.TerminalOutputLine
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.devtools.TerminalStatus

/**
 * Deterministic M4-A Developer Surfaces fixtures mirroring iOS `PreviewDevSurfaceFixtures` 1:1.
 */
object PreviewDevSurfaceFixtures {
    const val DEFAULT_MAX_PREVIEW_BYTES = 262_144L

    fun sampleDiffFilesByScope(): MutableMap<DiffScope, List<DiffFileDetail>> {
        val tokensFile = DiffFileDetail(
            summary = DiffFileSummaryItem(
                path = "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift",
                status = DiffFileStatus.MODIFIED,
                additions = 6,
                deletions = 1,
                reviewed = false,
                syntaxHint = "swift",
            ),
            hunks = listOf(
                DiffHunkItem(
                    id = "hunk-tokens-1",
                    header = "@@ -80,6 +80,11 @@ public struct GoatColorPalette",
                    heading = "public struct GoatColorPalette",
                    oldStart = 80,
                    oldCount = 6,
                    newStart = 80,
                    newCount = 11,
                    lines = listOf(
                        DiffLineItem("t1", DiffLineKind.CONTEXT, 80, 80, "    public let prOpen: GoatHexColor"),
                        DiffLineItem("t2", DiffLineKind.CONTEXT, 81, 81, "    public let prMerged: GoatHexColor"),
                        DiffLineItem("t3", DiffLineKind.DELETION, 82, null, "    public let prDraft: GoatHexColor // legacy"),
                        DiffLineItem("t4", DiffLineKind.ADDITION, null, 82, "    public let prDraft: GoatHexColor"),
                        DiffLineItem("t5", DiffLineKind.ADDITION, null, 83, "    public let diffAddForeground: GoatHexColor"),
                        DiffLineItem("t6", DiffLineKind.ADDITION, null, 84, "    public let diffAddSurface: GoatHexColor"),
                        DiffLineItem("t7", DiffLineKind.ADDITION, null, 85, "    public let diffRemoveForeground: GoatHexColor"),
                        DiffLineItem("t8", DiffLineKind.ADDITION, null, 86, "    public let diffRemoveSurface: GoatHexColor"),
                        DiffLineItem("t9", DiffLineKind.CONTEXT, 83, 87, "}"),
                    ),
                ),
                DiffHunkItem(
                    id = "hunk-tokens-2",
                    header = "@@ -107,4 +112,5 @@ public static let dark",
                    heading = "public static let dark",
                    oldStart = 107,
                    oldCount = 4,
                    newStart = 112,
                    newCount = 5,
                    lines = listOf(
                        DiffLineItem("t10", DiffLineKind.CONTEXT, 107, 112, "        screen: GoatHexColor(hex: 0x181818),"),
                        DiffLineItem("t11", DiffLineKind.ADDITION, null, 113, "        terminalCanvas: GoatHexColor(hex: 0x141414),"),
                        DiffLineItem("t12", DiffLineKind.CONTEXT, 108, 114, "        card: GoatHexColor(hex: 0x212121),"),
                    ),
                ),
            ),
        )

        val terminalFile = DiffFileDetail(
            summary = DiffFileSummaryItem(
                path = "apps/mobile-ios/Sources/Features/Terminal/TerminalViewModel.swift",
                status = DiffFileStatus.ADDED,
                additions = 4,
                deletions = 0,
                reviewed = true,
                syntaxHint = "swift",
            ),
            hunks = listOf(
                DiffHunkItem(
                    id = "hunk-term-1",
                    header = "@@ -0,0 +1,4 @@",
                    oldStart = 0,
                    oldCount = 0,
                    newStart = 1,
                    newCount = 4,
                    lines = listOf(
                        DiffLineItem("tm1", DiffLineKind.ADDITION, null, 1, "import Foundation"),
                        DiffLineItem("tm2", DiffLineKind.ADDITION, null, 2, "import Observation"),
                        DiffLineItem("tm3", DiffLineKind.ADDITION, null, 3, "public final class TerminalViewModel {"),
                        DiffLineItem("tm4", DiffLineKind.ADDITION, null, 4, "}"),
                    ),
                ),
            ),
        )

        val binaryAsset = DiffFileDetail(
            summary = DiffFileSummaryItem(
                path = "apps/mobile-ios/SupportingFiles/goat-mark.png",
                status = DiffFileStatus.BINARY,
                additions = 0,
                deletions = 0,
                isBinary = true,
                reviewed = false,
                syntaxHint = "binary",
            ),
            hunks = emptyList(),
        )

        val truncatedFile = DiffFileDetail(
            summary = DiffFileSummaryItem(
                path = "apps/mobile-ios/Generated/uniffi_bindings_dump.swift",
                status = DiffFileStatus.MODIFIED,
                additions = 412,
                deletions = 18,
                isTruncated = true,
                reviewed = false,
                syntaxHint = "swift",
            ),
            truncationReason = "Diff exceeded per-file preview cap (2,000 lines). Inspect full patch on host.",
            hunks = listOf(
                DiffHunkItem(
                    id = "hunk-trunc-1",
                    header = "@@ -1,3 +1,4 @@",
                    oldStart = 1,
                    oldCount = 3,
                    newStart = 1,
                    newCount = 4,
                    lines = listOf(
                        DiffLineItem("tr1", DiffLineKind.CONTEXT, 1, 1, "// Auto-generated UniFFI scaffolding"),
                        DiffLineItem("tr2", DiffLineKind.ADDITION, null, 2, "public let ffiContractVersion = 4"),
                    ),
                ),
            ),
        )

        return mutableMapOf(
            DiffScope.WORKING_TREE to listOf(tokensFile, terminalFile, binaryAsset, truncatedFile),
            DiffScope.STAGED to listOf(tokensFile),
            DiffScope.BRANCH_BASE to listOf(tokensFile, terminalFile),
        )
    }

    fun sampleDiffReviewComments(): List<PrReviewCommentItem> = listOf(
        PrReviewCommentItem(
            commentId = "rc-1",
            author = "Reviewer",
            body = "Keep dark diff surfaces opaque (#132A22 / #30181A) so contrast stays >= 4.5:1 on #181818.",
            path = "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift",
            line = 84,
            resolved = false,
            createdAtMs = 1_734_500_120_000L,
            event = PrReviewEvent.COMMENT,
        ),
        PrReviewCommentItem(
            commentId = "rc-2",
            author = "GOAT",
            body = "Verified WCAG AA contrast in GoatTokensAndNavigationTest for both light and dark themes.",
            path = "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift",
            line = 113,
            resolved = true,
            createdAtMs = 1_734_500_240_000L,
            event = PrReviewEvent.APPROVE,
        ),
    )

    fun sampleDirectoryEntries(): Map<String, List<FileTreeEntryItem>> = mapOf(
        "" to listOf(
            FileTreeEntryItem("apps", "apps", FileEntryKind.DIRECTORY, 0, expanded = true),
            FileTreeEntryItem("crates", "crates", FileEntryKind.DIRECTORY, 0),
            FileTreeEntryItem("assets", "assets", FileEntryKind.DIRECTORY, 0),
            FileTreeEntryItem("fixtures", "fixtures", FileEntryKind.DIRECTORY, 0),
            FileTreeEntryItem("README.md", "README.md", FileEntryKind.FILE, 0, sizeBytes = 1_840L),
        ),
        "apps" to listOf(
            FileTreeEntryItem("apps/mobile-ios", "mobile-ios", FileEntryKind.DIRECTORY, 1, expanded = true),
            FileTreeEntryItem("apps/mobile-android", "mobile-android", FileEntryKind.DIRECTORY, 1),
        ),
        "apps/mobile-ios" to listOf(
            FileTreeEntryItem("apps/mobile-ios/Package.swift", "Package.swift", FileEntryKind.FILE, 2, sizeBytes = 890L),
            FileTreeEntryItem("apps/mobile-ios/Sources", "Sources", FileEntryKind.DIRECTORY, 2),
        ),
        "apps/mobile-ios/Sources" to listOf(
            FileTreeEntryItem(
                "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift",
                "GoatTokens.swift",
                FileEntryKind.FILE,
                3,
                sizeBytes = 7_420L,
            ),
        ),
        "apps/mobile-android" to listOf(
            FileTreeEntryItem(
                "apps/mobile-android/settings.gradle.kts",
                "settings.gradle.kts",
                FileEntryKind.FILE,
                2,
                sizeBytes = 420L,
            ),
        ),
        "crates" to listOf(
            FileTreeEntryItem(
                "crates/goat2-client-ffi/src/domains_mvp_ffi/diff_read.rs",
                "diff_read.rs",
                FileEntryKind.FILE,
                1,
                sizeBytes = 11_240L,
            ),
        ),
        "assets" to listOf(
            FileTreeEntryItem("assets/goat-icon.png", "goat-icon.png", FileEntryKind.FILE, 1, sizeBytes = 48_320L),
        ),
        "fixtures" to listOf(
            FileTreeEntryItem("fixtures/trace-dump.log", "trace-dump.log", FileEntryKind.FILE, 1, sizeBytes = 1_480_000L),
        ),
    )

    fun sampleFilePreviews(): Map<String, FilePreviewResult> = mapOf(
        "README.md" to FilePreviewResult(
            meta = FilePreviewMetaItem("README.md", 1_840L, 5, isBinary = false, truncated = false),
            slice = FileLineSliceItem(
                path = "README.md",
                startLine = 1,
                endLine = 5,
                totalLines = 5,
                isBinary = false,
                hasMore = false,
                lines = listOf(
                    FileLineItem(1, "# GOAT 2 Native"),
                    FileLineItem(2, ""),
                    FileLineItem(3, "Native iOS (SwiftUI) and Android (Jetpack Compose) clients"),
                    FileLineItem(4, "sharing Rust M1-H1 domain contracts via UniFFI."),
                    FileLineItem(5, "Zero Expo or React Native runtime dependencies."),
                ),
            ),
            syntaxHint = "markdown",
        ),
        "apps/mobile-ios/Package.swift" to FilePreviewResult(
            meta = FilePreviewMetaItem("apps/mobile-ios/Package.swift", 890L, 6, isBinary = false, truncated = false),
            slice = FileLineSliceItem(
                path = "apps/mobile-ios/Package.swift",
                startLine = 1,
                endLine = 6,
                totalLines = 6,
                isBinary = false,
                hasMore = false,
                lines = listOf(
                    FileLineItem(1, "// swift-tools-version: 6.0"),
                    FileLineItem(2, "import PackageDescription"),
                    FileLineItem(3, "let package = Package("),
                    FileLineItem(4, "    name: \"GoatMobileiOS\","),
                    FileLineItem(5, "    platforms: [.iOS(.v18), .macOS(.v15)]"),
                    FileLineItem(6, ")"),
                ),
            ),
            syntaxHint = "swift",
        ),
        "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift" to FilePreviewResult(
            meta = FilePreviewMetaItem(
                "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift",
                7_420L,
                4,
                isBinary = false,
                truncated = false,
            ),
            slice = FileLineSliceItem(
                path = "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift",
                startLine = 1,
                endLine = 4,
                totalLines = 4,
                isBinary = false,
                hasMore = false,
                lines = listOf(
                    FileLineItem(1, "import Foundation"),
                    FileLineItem(2, "import SwiftUI"),
                    FileLineItem(3, "public struct GoatColorPalette: Sendable, Equatable {"),
                    FileLineItem(4, "    public static let light = GoatColorPalette(...)"),
                ),
            ),
            syntaxHint = "swift",
        ),
        "apps/mobile-android/settings.gradle.kts" to FilePreviewResult(
            meta = FilePreviewMetaItem("apps/mobile-android/settings.gradle.kts", 420L, 2, isBinary = false, truncated = false),
            slice = FileLineSliceItem(
                path = "apps/mobile-android/settings.gradle.kts",
                startLine = 1,
                endLine = 2,
                totalLines = 2,
                isBinary = false,
                hasMore = false,
                lines = listOf(
                    FileLineItem(1, "rootProject.name = \"GoatMobileAndroid\""),
                    FileLineItem(2, "include(\":app\")"),
                ),
            ),
            syntaxHint = "kotlin",
        ),
        "crates/goat2-client-ffi/src/domains_mvp_ffi/diff_read.rs" to FilePreviewResult(
            meta = FilePreviewMetaItem(
                "crates/goat2-client-ffi/src/domains_mvp_ffi/diff_read.rs",
                11_240L,
                3,
                isBinary = false,
                truncated = false,
            ),
            slice = FileLineSliceItem(
                path = "crates/goat2-client-ffi/src/domains_mvp_ffi/diff_read.rs",
                startLine = 1,
                endLine = 3,
                totalLines = 3,
                isBinary = false,
                hasMore = false,
                lines = listOf(
                    FileLineItem(1, "//! UniFFI facade for goat2_client_core::domains::diff_read."),
                    FileLineItem(2, "#[derive(uniffi::Object)]"),
                    FileLineItem(3, "pub struct DiffReadStoreHandle { inner: GuardedStore<DiffReadStore> }"),
                ),
            ),
            syntaxHint = "rust",
        ),
        "assets/goat-icon.png" to FilePreviewResult(
            meta = FilePreviewMetaItem("assets/goat-icon.png", 48_320L, 0, isBinary = true, truncated = false),
            slice = null,
            syntaxHint = "binary",
        ),
        "fixtures/trace-dump.log" to FilePreviewResult(
            meta = FilePreviewMetaItem(
                path = "fixtures/trace-dump.log",
                totalBytes = 1_480_000L,
                totalLines = 18_420,
                isBinary = false,
                truncated = true,
                maxPreviewBytes = DEFAULT_MAX_PREVIEW_BYTES,
                exceedsSizeLimit = true,
            ),
            slice = null,
            syntaxHint = "log",
        ),
    )

    fun sampleTerminalSessions(): MutableList<TerminalSessionItem> = mutableListOf(
        TerminalSessionItem(
            sessionId = "term-build-1",
            environmentId = "mac-studio",
            threadId = "thread-m3b",
            cwd = "/Users/jun/Developer/goat",
            status = TerminalStatus.RUNNING,
            dimensions = TerminalDimensions(cols = 96, rows = 28),
            metadata = TerminalMetadata(
                title = "zsh · swift test",
                scrollbackLines = 4,
                scrollbackLimit = 500,
                lastOutputAtMs = 1_734_500_300_000L,
            ),
            reconnectGeneration = 1L,
            cursor = TerminalCursor(epoch = 1L, byteOffset = 248L),
            outputLines = listOf(
                TerminalOutputLine("l1", "\u001B[36mjun@mac-studio\u001B[0m ~/Developer/goat % swift test"),
                TerminalOutputLine("l2", "Building for debugging..."),
                TerminalOutputLine("l3", "\u001B[32m✓ Test Suite 'All tests' passed\u001B[0m"),
                TerminalOutputLine("l4", "Executed 56 tests, with 0 failures (0.04s)"),
            ),
        ),
        TerminalSessionItem(
            sessionId = "term-relay-2",
            environmentId = "cc-linux-01",
            threadId = "thread-pen-relay",
            cwd = "/srv/goat/worktrees/nightly",
            status = TerminalStatus.ERROR,
            dimensions = TerminalDimensions(cols = 80, rows = 24),
            metadata = TerminalMetadata(
                title = "ssh · cc-linux-01",
                scrollbackLines = 2,
                scrollbackLimit = 500,
                bellCount = 1L,
                lastOutputAtMs = 1_734_499_900_000L,
            ),
            reconnectGeneration = 2L,
            cursor = TerminalCursor(epoch = 2L, byteOffset = 1024L),
            outputLines = listOf(
                TerminalOutputLine("r1", "\u001B[33m[pen-relay]\u001B[0m heartbeat timed out after 15s"),
                TerminalOutputLine("r2", "\u001B[31mConnection interrupted — tap Reconnect to resume cursor 2:1024\u001B[0m"),
            ),
        ),
    )

    fun samplePullRequestDetails(): List<PrDetailItem> = listOf(
        PrDetailItem(
            summary = PrSummaryItem(
                prId = "pr-6436",
                repo = "goat-si/goat",
                number = 6436L,
                title = "feat(mobile): add M4-A developer surfaces (Diff, Files, Terminal, PRs)",
                author = "jun",
                state = PrState.OPEN,
                mergeable = PrMergeableState.MERGEABLE,
                headRef = "feat/native-m4a-dev-surfaces-ios-android",
                baseRef = "goat2",
                headSha = "a1b2c3d4e5f67890",
                observedSeq = 14L,
                watched = true,
                checkRollup = PrCheckRollupItem(PrCheckRollupState.PASSING, 4, 4, 0, 0),
                commentCount = 2,
                unresolvedCommentCount = 1,
                changedFilesCount = 18,
                additions = 1_240,
                deletions = 42,
                updatedAtMs = 1_734_500_400_000L,
            ),
            body = "Implements 1:1 iOS SSOT and Android mirror screens for Diff Viewer, Files Browser, Terminal, and Pull Requests aligned with M1-H1 domain contracts.",
            url = "https://github.com/goat-si/goat/pull/6436",
            checks = listOf(
                PrCheckRunItem("chk-1", "iOS swift test", PrCheckStatus.COMPLETED, PrCheckConclusion.SUCCESS),
                PrCheckRunItem("chk-2", "iOS Simulator build", PrCheckStatus.COMPLETED, PrCheckConclusion.SUCCESS),
                PrCheckRunItem("chk-3", "Android unit tests", PrCheckStatus.COMPLETED, PrCheckConclusion.SUCCESS),
                PrCheckRunItem("chk-4", "Discipline check", PrCheckStatus.COMPLETED, PrCheckConclusion.SUCCESS),
            ),
            reviewComments = sampleDiffReviewComments(),
        ),
        PrDetailItem(
            summary = PrSummaryItem(
                prId = "pr-6437",
                repo = "goat-si/goat",
                number = 6437L,
                title = "chore(ffi): wire M3-INT UniFFI XCFramework bundle",
                author = "codex-bot",
                state = PrState.DRAFT,
                mergeable = PrMergeableState.BEHIND,
                headRef = "chore/uniffi-xcframework",
                baseRef = "goat2",
                headSha = "f0e1d2c3b4a59687",
                observedSeq = 8L,
                watched = false,
                checkRollup = PrCheckRollupItem(PrCheckRollupState.PENDING, 3, 1, 0, 2),
                changedFilesCount = 6,
                additions = 180,
                deletions = 14,
                updatedAtMs = 1_734_498_000_000L,
            ),
            body = "Draft scaffolding for XCFramework packaging once M4-A surfaces merge.",
            url = "https://github.com/goat-si/goat/pull/6437",
            checks = listOf(
                PrCheckRunItem("chk-d1", "Rust cargo check", PrCheckStatus.COMPLETED, PrCheckConclusion.SUCCESS),
                PrCheckRunItem("chk-d2", "XCFramework archive", PrCheckStatus.IN_PROGRESS, PrCheckConclusion.PENDING),
                PrCheckRunItem("chk-d3", "16KB ELF alignment", PrCheckStatus.QUEUED, PrCheckConclusion.PENDING),
            ),
        ),
        PrDetailItem(
            summary = PrSummaryItem(
                prId = "pr-6438",
                repo = "goat-si/goat",
                number = 6438L,
                title = "fix(relay): tighten reconnect backoff jitter",
                author = "reviewer",
                state = PrState.OPEN,
                mergeable = PrMergeableState.CONFLICTING,
                headRef = "fix/relay-backoff-jitter",
                baseRef = "goat2",
                headSha = "9988776655443322",
                observedSeq = 11L,
                watched = true,
                checkRollup = PrCheckRollupItem(PrCheckRollupState.FAILING, 2, 1, 1, 0),
                commentCount = 1,
                unresolvedCommentCount = 1,
                changedFilesCount = 3,
                additions = 54,
                deletions = 29,
                updatedAtMs = 1_734_495_000_000L,
            ),
            body = "Caps jitter window on degraded Pen Relay channels.",
            url = "https://github.com/goat-si/goat/pull/6438",
            checks = listOf(
                PrCheckRunItem("chk-f1", "Unit tests", PrCheckStatus.COMPLETED, PrCheckConclusion.SUCCESS),
                PrCheckRunItem("chk-f2", "Load soak", PrCheckStatus.COMPLETED, PrCheckConclusion.FAILURE),
            ),
            reviewComments = listOf(
                PrReviewCommentItem(
                    commentId = "rc-3",
                    author = "jun",
                    body = "Rebase onto latest goat2 to resolve pen_transport_ffi conflict.",
                    resolved = false,
                    createdAtMs = 1_734_495_100_000L,
                    event = PrReviewEvent.REQUEST_CHANGES,
                ),
            ),
        ),
        PrDetailItem(
            summary = PrSummaryItem(
                prId = "pr-6435",
                repo = "goat-si/goat",
                number = 6435L,
                title = "feat(mobile-ios): implement core 4-screen interactive MVP (M3-A)",
                author = "jun",
                state = PrState.MERGED,
                mergeable = PrMergeableState.UNKNOWN,
                headRef = "feat/mobile-ios-m3a",
                baseRef = "goat2",
                headSha = "b00290548abc80f4",
                observedSeq = 22L,
                watched = false,
                checkRollup = PrCheckRollupItem(PrCheckRollupState.PASSING, 4, 4, 0, 0),
                commentCount = 3,
                changedFilesCount = 41,
                additions = 4_820,
                deletions = 120,
                updatedAtMs = 1_734_480_000_000L,
            ),
            body = "Merged core 4-screen SwiftUI MVP with 56 unit tests.",
            url = "https://github.com/goat-si/goat/pull/6435",
            checks = listOf(
                PrCheckRunItem("chk-m1", "goat-ci-result", PrCheckStatus.COMPLETED, PrCheckConclusion.SUCCESS),
            ),
        ),
        PrDetailItem(
            summary = PrSummaryItem(
                prId = "pr-6421",
                repo = "goat-si/goat",
                number = 6421L,
                title = "spike(mobile): prototype legacy bridge wrapper",
                author = "codex-bot",
                state = PrState.CLOSED,
                mergeable = PrMergeableState.UNKNOWN,
                headRef = "spike/legacy-bridge",
                baseRef = "goat2",
                headSha = "0011223344556677",
                observedSeq = 5L,
                watched = false,
                checkRollup = PrCheckRollupItem(PrCheckRollupState.CANCELLED, 1, 0, 0, 0, cancelled = 1),
                changedFilesCount = 2,
                additions = 30,
                deletions = 5,
                updatedAtMs = 1_734_460_000_000L,
            ),
            body = "Superseded by clean M1-H1 UniFFI domain handles.",
            url = "https://github.com/goat-si/goat/pull/6421",
        ),
    )
}
