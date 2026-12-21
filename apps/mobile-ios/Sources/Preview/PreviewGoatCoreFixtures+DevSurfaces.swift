import Foundation

/// Deterministic M4-A Developer Surfaces fixtures for `PreviewGoatCoreClient` and unit tests.
public enum PreviewDevSurfaceFixtures {
    public static let defaultMaxPreviewBytes: UInt64 = 262_144

    // MARK: - Diff Viewer Fixtures

    public static func sampleDiffFilesByScope() -> [DiffScope: [DiffFileDetail]] {
        let tokensFile = DiffFileDetail(
            summary: DiffFileSummaryItem(
                path: "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift",
                status: .modified,
                additions: 6,
                deletions: 1,
                reviewed: false,
                syntaxHint: "swift"
            ),
            hunks: [
                DiffHunkItem(
                    id: "hunk-tokens-1",
                    header: "@@ -80,6 +80,11 @@ public struct GoatColorPalette",
                    heading: "public struct GoatColorPalette",
                    oldStart: 80,
                    oldCount: 6,
                    newStart: 80,
                    newCount: 11,
                    lines: [
                        DiffLineItem(id: "t1", kind: .context, oldLine: 80, newLine: 80, content: "    public let prOpen: GoatHexColor"),
                        DiffLineItem(id: "t2", kind: .context, oldLine: 81, newLine: 81, content: "    public let prMerged: GoatHexColor"),
                        DiffLineItem(id: "t3", kind: .deletion, oldLine: 82, newLine: nil, content: "    public let prDraft: GoatHexColor // legacy"),
                        DiffLineItem(id: "t4", kind: .addition, oldLine: nil, newLine: 82, content: "    public let prDraft: GoatHexColor"),
                        DiffLineItem(id: "t5", kind: .addition, oldLine: nil, newLine: 83, content: "    public let diffAddForeground: GoatHexColor"),
                        DiffLineItem(id: "t6", kind: .addition, oldLine: nil, newLine: 84, content: "    public let diffAddSurface: GoatHexColor"),
                        DiffLineItem(id: "t7", kind: .addition, oldLine: nil, newLine: 85, content: "    public let diffRemoveForeground: GoatHexColor"),
                        DiffLineItem(id: "t8", kind: .addition, oldLine: nil, newLine: 86, content: "    public let diffRemoveSurface: GoatHexColor"),
                        DiffLineItem(id: "t9", kind: .context, oldLine: 83, newLine: 87, content: "}"),
                    ]
                ),
                DiffHunkItem(
                    id: "hunk-tokens-2",
                    header: "@@ -107,4 +112,5 @@ public static let dark",
                    heading: "public static let dark",
                    oldStart: 107,
                    oldCount: 4,
                    newStart: 112,
                    newCount: 5,
                    lines: [
                        DiffLineItem(id: "t10", kind: .context, oldLine: 107, newLine: 112, content: "        screen: GoatHexColor(hex: 0x181818),"),
                        DiffLineItem(id: "t11", kind: .addition, oldLine: nil, newLine: 113, content: "        terminalCanvas: GoatHexColor(hex: 0x141414),"),
                        DiffLineItem(id: "t12", kind: .context, oldLine: 108, newLine: 114, content: "        card: GoatHexColor(hex: 0x212121),"),
                    ]
                ),
            ]
        )

        let terminalFile = DiffFileDetail(
            summary: DiffFileSummaryItem(
                path: "apps/mobile-ios/Sources/Features/Terminal/TerminalViewModel.swift",
                status: .added,
                additions: 4,
                deletions: 0,
                reviewed: true,
                syntaxHint: "swift"
            ),
            hunks: [
                DiffHunkItem(
                    id: "hunk-term-1",
                    header: "@@ -0,0 +1,4 @@",
                    oldStart: 0,
                    oldCount: 0,
                    newStart: 1,
                    newCount: 4,
                    lines: [
                        DiffLineItem(id: "tm1", kind: .addition, oldLine: nil, newLine: 1, content: "import Foundation"),
                        DiffLineItem(id: "tm2", kind: .addition, oldLine: nil, newLine: 2, content: "import Observation"),
                        DiffLineItem(id: "tm3", kind: .addition, oldLine: nil, newLine: 3, content: "public final class TerminalViewModel {"),
                        DiffLineItem(id: "tm4", kind: .addition, oldLine: nil, newLine: 4, content: "}"),
                    ]
                ),
            ]
        )

        let binaryAsset = DiffFileDetail(
            summary: DiffFileSummaryItem(
                path: "apps/mobile-ios/SupportingFiles/goat-mark.png",
                status: .binary,
                additions: 0,
                deletions: 0,
                isBinary: true,
                reviewed: false,
                syntaxHint: "binary"
            ),
            hunks: []
        )

        let truncatedFile = DiffFileDetail(
            summary: DiffFileSummaryItem(
                path: "apps/mobile-ios/Generated/uniffi_bindings_dump.swift",
                status: .modified,
                additions: 412,
                deletions: 18,
                isTruncated: true,
                reviewed: false,
                syntaxHint: "swift"
            ),
            truncationReason: "Diff exceeded per-file preview cap (2,000 lines). Inspect full patch on host.",
            hunks: [
                DiffHunkItem(
                    id: "hunk-trunc-1",
                    header: "@@ -1,3 +1,4 @@",
                    oldStart: 1,
                    oldCount: 3,
                    newStart: 1,
                    newCount: 4,
                    lines: [
                        DiffLineItem(id: "tr1", kind: .context, oldLine: 1, newLine: 1, content: "// Auto-generated UniFFI scaffolding"),
                        DiffLineItem(id: "tr2", kind: .addition, oldLine: nil, newLine: 2, content: "public let ffiContractVersion = 4"),
                    ]
                ),
            ]
        )

        return [
            .workingTree: [tokensFile, terminalFile, binaryAsset, truncatedFile],
            .staged: [tokensFile],
            .branchBase: [tokensFile, terminalFile],
        ]
    }

    public static func sampleDiffReviewComments() -> [PrReviewCommentItem] {
        [
            PrReviewCommentItem(
                commentID: "rc-1",
                author: "Reviewer",
                body: "Keep dark diff surfaces opaque (#132A22 / #30181A) so contrast stays >= 4.5:1 on #181818.",
                path: "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift",
                line: 84,
                resolved: false,
                createdAtMs: 1_734_500_120_000,
                event: .comment
            ),
            PrReviewCommentItem(
                commentID: "rc-2",
                author: "GOAT",
                body: "Verified WCAG AA contrast in GoatTokensAndNavigationTests for both light and dark themes.",
                path: "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift",
                line: 113,
                resolved: true,
                createdAtMs: 1_734_500_240_000,
                event: .approve
            ),
        ]
    }

    // MARK: - Files Browser Fixtures

    public static func sampleDirectoryEntries() -> [String: [FileTreeEntryItem]] {
        [
            "": [
                FileTreeEntryItem(path: "apps", name: "apps", kind: .directory, depth: 0, expanded: true, loaded: true),
                FileTreeEntryItem(path: "crates", name: "crates", kind: .directory, depth: 0, expanded: false, loaded: true),
                FileTreeEntryItem(path: "assets", name: "assets", kind: .directory, depth: 0, expanded: false, loaded: true),
                FileTreeEntryItem(path: "fixtures", name: "fixtures", kind: .directory, depth: 0, expanded: false, loaded: true),
                FileTreeEntryItem(path: "README.md", name: "README.md", kind: .file, depth: 0, sizeBytes: 1_840),
            ],
            "apps": [
                FileTreeEntryItem(path: "apps/mobile-ios", name: "mobile-ios", kind: .directory, depth: 1, expanded: true, loaded: true),
                FileTreeEntryItem(path: "apps/mobile-android", name: "mobile-android", kind: .directory, depth: 1, expanded: false, loaded: true),
            ],
            "apps/mobile-ios": [
                FileTreeEntryItem(path: "apps/mobile-ios/Package.swift", name: "Package.swift", kind: .file, depth: 2, sizeBytes: 890),
                FileTreeEntryItem(path: "apps/mobile-ios/Sources", name: "Sources", kind: .directory, depth: 2, expanded: false, loaded: true),
            ],
            "apps/mobile-ios/Sources": [
                FileTreeEntryItem(path: "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift", name: "GoatTokens.swift", kind: .file, depth: 3, sizeBytes: 7_420),
            ],
            "apps/mobile-android": [
                FileTreeEntryItem(path: "apps/mobile-android/settings.gradle.kts", name: "settings.gradle.kts", kind: .file, depth: 2, sizeBytes: 420),
            ],
            "crates": [
                FileTreeEntryItem(path: "crates/goat2-client-ffi/src/domains_mvp_ffi/diff_read.rs", name: "diff_read.rs", kind: .file, depth: 1, sizeBytes: 11_240),
            ],
            "assets": [
                FileTreeEntryItem(path: "assets/goat-icon.png", name: "goat-icon.png", kind: .file, depth: 1, sizeBytes: 48_320),
            ],
            "fixtures": [
                FileTreeEntryItem(path: "fixtures/example.html", name: "example.html", kind: .file, depth: 1, sizeBytes: 300),
                FileTreeEntryItem(path: "fixtures/example.pdf", name: "example.pdf", kind: .file, depth: 1, sizeBytes: 1000),
                FileTreeEntryItem(path: "fixtures/trace-dump.log", name: "trace-dump.log", kind: .file, depth: 1, sizeBytes: 1_480_000),
            ],
        ]
    }

    public static func sampleFilePreviews() -> [String: FilePreviewResult] {
        [
            "README.md": FilePreviewResult(
                meta: FilePreviewMetaItem(path: "README.md", totalBytes: 1_840, totalLines: 5, isBinary: false, truncated: false),
                slice: FileLineSliceItem(
                    path: "README.md",
                    startLine: 1,
                    endLine: 5,
                    totalLines: 5,
                    isBinary: false,
                    hasMore: false,
                    lines: [
                        FileLineItem(lineNumber: 1, text: "# GOAT 2 Native"),
                        FileLineItem(lineNumber: 2, text: ""),
                        FileLineItem(lineNumber: 3, text: "Native iOS (SwiftUI) and Android (Jetpack Compose) clients"),
                        FileLineItem(lineNumber: 4, text: "sharing Rust M1-H1 domain contracts via UniFFI."),
                        FileLineItem(lineNumber: 5, text: "Zero Expo or React Native runtime dependencies."),
                    ]
                ),
                syntaxHint: "markdown"
            ),
            "apps/mobile-ios/Package.swift": FilePreviewResult(
                meta: FilePreviewMetaItem(path: "apps/mobile-ios/Package.swift", totalBytes: 890, totalLines: 6, isBinary: false, truncated: false),
                slice: FileLineSliceItem(
                    path: "apps/mobile-ios/Package.swift",
                    startLine: 1,
                    endLine: 6,
                    totalLines: 6,
                    isBinary: false,
                    hasMore: false,
                    lines: [
                        FileLineItem(lineNumber: 1, text: "// swift-tools-version: 6.0"),
                        FileLineItem(lineNumber: 2, text: "import PackageDescription"),
                        FileLineItem(lineNumber: 3, text: "let package = Package("),
                        FileLineItem(lineNumber: 4, text: "    name: \"GoatMobileiOS\","),
                        FileLineItem(lineNumber: 5, text: "    platforms: [.iOS(.v18), .macOS(.v15)]"),
                        FileLineItem(lineNumber: 6, text: ")"),
                    ]
                ),
                syntaxHint: "swift"
            ),
            "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift": FilePreviewResult(
                meta: FilePreviewMetaItem(path: "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift", totalBytes: 7_420, totalLines: 4, isBinary: false, truncated: false),
                slice: FileLineSliceItem(
                    path: "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift",
                    startLine: 1,
                    endLine: 4,
                    totalLines: 4,
                    isBinary: false,
                    hasMore: false,
                    lines: [
                        FileLineItem(lineNumber: 1, text: "import Foundation"),
                        FileLineItem(lineNumber: 2, text: "import SwiftUI"),
                        FileLineItem(lineNumber: 3, text: "public struct GoatColorPalette: Sendable, Equatable {"),
                        FileLineItem(lineNumber: 4, text: "    public static let light = GoatColorPalette(...)"),
                    ]
                ),
                syntaxHint: "swift"
            ),
            "apps/mobile-android/settings.gradle.kts": FilePreviewResult(
                meta: FilePreviewMetaItem(path: "apps/mobile-android/settings.gradle.kts", totalBytes: 420, totalLines: 2, isBinary: false, truncated: false),
                slice: FileLineSliceItem(
                    path: "apps/mobile-android/settings.gradle.kts",
                    startLine: 1,
                    endLine: 2,
                    totalLines: 2,
                    isBinary: false,
                    hasMore: false,
                    lines: [
                        FileLineItem(lineNumber: 1, text: "rootProject.name = \"GoatMobileAndroid\""),
                        FileLineItem(lineNumber: 2, text: "include(\":app\")"),
                    ]
                ),
                syntaxHint: "kotlin"
            ),
            "crates/goat2-client-ffi/src/domains_mvp_ffi/diff_read.rs": FilePreviewResult(
                meta: FilePreviewMetaItem(path: "crates/goat2-client-ffi/src/domains_mvp_ffi/diff_read.rs", totalBytes: 11_240, totalLines: 3, isBinary: false, truncated: false),
                slice: FileLineSliceItem(
                    path: "crates/goat2-client-ffi/src/domains_mvp_ffi/diff_read.rs",
                    startLine: 1,
                    endLine: 3,
                    totalLines: 3,
                    isBinary: false,
                    hasMore: false,
                    lines: [
                        FileLineItem(lineNumber: 1, text: "//! UniFFI facade for goat2_client_core::domains::diff_read."),
                        FileLineItem(lineNumber: 2, text: "#[derive(uniffi::Object)]"),
                        FileLineItem(lineNumber: 3, text: "pub struct DiffReadStoreHandle { inner: GuardedStore<DiffReadStore> }"),
                    ]
                ),
                syntaxHint: "rust"
            ),
            "assets/goat-icon.png": FilePreviewResult(
                meta: FilePreviewMetaItem(path: "assets/goat-icon.png", totalBytes: 48_320, totalLines: 0, isBinary: true, truncated: false),
                slice: nil,
                syntaxHint: "binary"
            ),
            "fixtures/trace-dump.log": FilePreviewResult(
                meta: FilePreviewMetaItem(
                    path: "fixtures/trace-dump.log",
                    totalBytes: 1_480_000,
                    totalLines: 18_420,
                    isBinary: false,
                    truncated: true,
                    maxPreviewBytes: defaultMaxPreviewBytes,
                    exceedsSizeLimit: true
                ),
                slice: nil,
                syntaxHint: "log"
            ),
        ]
    }

    // MARK: - Terminal Fixtures

    public static func sampleTerminalSessions() -> [TerminalSessionItem] {
        [
            TerminalSessionItem(
                sessionID: "term-build-1",
                environmentID: "mac-studio",
                threadID: "thr-ios-scaffold",
                cwd: "/Users/jun/Developer/goat",
                status: .running,
                dimensions: TerminalDimensions(cols: 96, rows: 28),
                metadata: TerminalMetadata(
                    title: "zsh · swift test",
                    scrollbackLines: 4,
                    scrollbackLimit: 500,
                    altScreen: false,
                    bellCount: 0,
                    lastOutputAtMs: 1_734_500_300_000
                ),
                reconnectGeneration: 1,
                cursor: TerminalCursor(epoch: 1, byteOffset: 248),
                outputLines: [
                    TerminalOutputLine(id: "l1", text: "\u{1B}[36mjun@mac-studio\u{1B}[0m ~/Developer/goat % swift test"),
                    TerminalOutputLine(id: "l2", text: "Building for debugging..."),
                    TerminalOutputLine(id: "l3", text: "\u{1B}[32m✓ Test Suite 'All tests' passed\u{1B}[0m"),
                    TerminalOutputLine(id: "l4", text: "Executed 56 tests, with 0 failures (0.04s)"),
                ]
            ),
            TerminalSessionItem(
                sessionID: "term-relay-2",
                environmentID: "cc-linux-01",
                threadID: "thr-ci-nightly",
                cwd: "/srv/goat/worktrees/nightly",
                status: .error,
                exitCode: nil,
                dimensions: TerminalDimensions(cols: 80, rows: 24),
                metadata: TerminalMetadata(
                    title: "ssh · cc-linux-01",
                    scrollbackLines: 2,
                    scrollbackLimit: 500,
                    altScreen: false,
                    bellCount: 1,
                    lastOutputAtMs: 1_734_499_900_000
                ),
                reconnectGeneration: 2,
                cursor: TerminalCursor(epoch: 2, byteOffset: 1024),
                outputLines: [
                    TerminalOutputLine(id: "r1", text: "\u{1B}[33m[pen-relay]\u{1B}[0m heartbeat timed out after 15s"),
                    TerminalOutputLine(id: "r2", text: "\u{1B}[31mConnection interrupted — tap Reconnect to resume cursor 2:1024\u{1B}[0m"),
                ]
            ),
        ]
    }

    // MARK: - Pull Requests Fixtures

    public static func samplePullRequestDetails() -> [PrDetailItem] {
        [
            PrDetailItem(
                summary: PrSummaryItem(
                    prID: "pr-6436",
                    repo: "goat-si/goat",
                    number: 6436,
                    title: "feat(mobile): add M4-A developer surfaces (Diff, Files, Terminal, PRs)",
                    author: "jun",
                    state: .open,
                    mergeable: .mergeable,
                    headRef: "feat/native-m4a-dev-surfaces-ios-android",
                    baseRef: "goat2",
                    headSHA: "a1b2c3d4e5f67890",
                    observedSeq: 14,
                    watched: true,
                    checkRollup: PrCheckRollupItem(state: .passing, total: 4, passed: 4, failed: 0, pending: 0),
                    commentCount: 2,
                    unresolvedCommentCount: 1,
                    changedFilesCount: 18,
                    additions: 1_240,
                    deletions: 42,
                    updatedAtMs: 1_734_500_400_000
                ),
                body: "Implements 1:1 iOS SSOT and Android mirror screens for Diff Viewer, Files Browser, Terminal, and Pull Requests aligned with M1-H1 domain contracts.",
                url: "https://github.com/goat-si/goat/pull/6436",
                checks: [
                    PrCheckRunItem(checkID: "chk-1", name: "iOS swift test", status: .completed, conclusion: .success),
                    PrCheckRunItem(checkID: "chk-2", name: "iOS Simulator build", status: .completed, conclusion: .success),
                    PrCheckRunItem(checkID: "chk-3", name: "Android unit tests", status: .completed, conclusion: .success),
                    PrCheckRunItem(checkID: "chk-4", name: "Discipline check", status: .completed, conclusion: .success),
                ],
                reviewComments: sampleDiffReviewComments()
            ),
            PrDetailItem(
                summary: PrSummaryItem(
                    prID: "pr-6437",
                    repo: "goat-si/goat",
                    number: 6437,
                    title: "chore(ffi): wire M3-INT UniFFI XCFramework bundle",
                    author: "codex-bot",
                    state: .draft,
                    mergeable: .behind,
                    headRef: "chore/uniffi-xcframework",
                    baseRef: "goat2",
                    headSHA: "f0e1d2c3b4a59687",
                    observedSeq: 8,
                    watched: false,
                    checkRollup: PrCheckRollupItem(state: .pending, total: 3, passed: 1, failed: 0, pending: 2),
                    commentCount: 0,
                    unresolvedCommentCount: 0,
                    changedFilesCount: 6,
                    additions: 180,
                    deletions: 14,
                    updatedAtMs: 1_734_498_000_000
                ),
                body: "Draft scaffolding for XCFramework packaging once M4-A surfaces merge.",
                url: "https://github.com/goat-si/goat/pull/6437",
                checks: [
                    PrCheckRunItem(checkID: "chk-d1", name: "Rust cargo check", status: .completed, conclusion: .success),
                    PrCheckRunItem(checkID: "chk-d2", name: "XCFramework archive", status: .inProgress, conclusion: .pending),
                    PrCheckRunItem(checkID: "chk-d3", name: "16KB ELF alignment", status: .queued, conclusion: .pending),
                ],
                reviewComments: []
            ),
            PrDetailItem(
                summary: PrSummaryItem(
                    prID: "pr-6438",
                    repo: "goat-si/goat",
                    number: 6438,
                    title: "fix(relay): tighten reconnect backoff jitter",
                    author: "reviewer",
                    state: .open,
                    mergeable: .conflicting,
                    headRef: "fix/relay-backoff-jitter",
                    baseRef: "goat2",
                    headSHA: "9988776655443322",
                    observedSeq: 11,
                    watched: true,
                    checkRollup: PrCheckRollupItem(state: .failing, total: 2, passed: 1, failed: 1, pending: 0),
                    commentCount: 1,
                    unresolvedCommentCount: 1,
                    changedFilesCount: 3,
                    additions: 54,
                    deletions: 29,
                    updatedAtMs: 1_734_495_000_000
                ),
                body: "Caps jitter window on degraded Pen Relay channels.",
                url: "https://github.com/goat-si/goat/pull/6438",
                checks: [
                    PrCheckRunItem(checkID: "chk-f1", name: "Unit tests", status: .completed, conclusion: .success),
                    PrCheckRunItem(checkID: "chk-f2", name: "Load soak", status: .completed, conclusion: .failure),
                ],
                reviewComments: [
                    PrReviewCommentItem(
                        commentID: "rc-3",
                        author: "jun",
                        body: "Rebase onto latest goat2 to resolve pen_transport_ffi conflict.",
                        resolved: false,
                        createdAtMs: 1_734_495_100_000,
                        event: .requestChanges
                    ),
                ]
            ),
            PrDetailItem(
                summary: PrSummaryItem(
                    prID: "pr-6435",
                    repo: "goat-si/goat",
                    number: 6435,
                    title: "feat(mobile-ios): implement core 4-screen interactive MVP (M3-A)",
                    author: "jun",
                    state: .merged,
                    mergeable: .unknown,
                    headRef: "feat/mobile-ios-m3a",
                    baseRef: "goat2",
                    headSHA: "b00290548abc80f4",
                    observedSeq: 22,
                    watched: false,
                    checkRollup: PrCheckRollupItem(state: .passing, total: 4, passed: 4, failed: 0, pending: 0),
                    commentCount: 3,
                    unresolvedCommentCount: 0,
                    changedFilesCount: 41,
                    additions: 4_820,
                    deletions: 120,
                    updatedAtMs: 1_734_480_000_000
                ),
                body: "Merged core 4-screen SwiftUI MVP with 56 unit tests.",
                url: "https://github.com/goat-si/goat/pull/6435",
                checks: [
                    PrCheckRunItem(checkID: "chk-m1", name: "goat-ci-result", status: .completed, conclusion: .success),
                ],
                reviewComments: []
            ),
            PrDetailItem(
                summary: PrSummaryItem(
                    prID: "pr-6421",
                    repo: "goat-si/goat",
                    number: 6421,
                    title: "spike(mobile): prototype legacy bridge wrapper",
                    author: "codex-bot",
                    state: .closed,
                    mergeable: .unknown,
                    headRef: "spike/legacy-bridge",
                    baseRef: "goat2",
                    headSHA: "0011223344556677",
                    observedSeq: 5,
                    watched: false,
                    checkRollup: PrCheckRollupItem(state: .cancelled, total: 1, passed: 0, failed: 0, pending: 0, cancelled: 1),
                    commentCount: 0,
                    unresolvedCommentCount: 0,
                    changedFilesCount: 2,
                    additions: 30,
                    deletions: 5,
                    updatedAtMs: 1_734_460_000_000
                ),
                body: "Superseded by clean M1-H1 UniFFI domain handles.",
                url: "https://github.com/goat-si/goat/pull/6421",
                checks: [],
                reviewComments: []
            ),
        ]
    }
}
