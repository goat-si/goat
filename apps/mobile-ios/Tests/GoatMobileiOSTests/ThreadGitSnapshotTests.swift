import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

/// Opt-in headless PNG snapshots for native Git sheets (`TEST_RUNNER_GOAT_SNAPSHOT_DIR=<dir>` on an iOS
/// Simulator run). Skips everywhere else; nothing is written to the repository.
@MainActor
final class ThreadGitSnapshotTests: XCTestCase {
    func testWriteThreadGitSnapshots() async throws {
        #if canImport(UIKit)
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set TEST_RUNNER_GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)

        let thread = GoatThreadRef(environmentId: "env-studio", threadId: "thr-ios-scaffold")
        let feedbackStore = ThreadGitActionFeedbackStore()

        // 1. GitOverview — clean main without origin (matching RN golden light-GitOverview--sheet-default.png)
        let cleanClient = PreviewGoatCoreClient()
        let cleanStatus = PreviewReviewAndGitBacking.sampleCleanMainNoOriginStatus()
        cleanClient.configurePreviewGitStatus(cleanStatus, for: thread.threadId)
        let overviewCleanVM = GitOverviewViewModel(
            thread: thread,
            client: cleanClient,
            feedbackStore: feedbackStore,
            initialStatus: cleanStatus
        )

        // 2. GitOverview — dirty + behind upstream (showing Pull latest row, U5-34)
        let behindClient = PreviewGoatCoreClient()
        let behindStatus = ThreadGitStatusSnapshot(
            isRepo: true,
            refName: "feat/ios-review-git",
            isDefaultRef: false,
            hasPrimaryRemote: true,
            hasUpstream: true,
            hasWorkingTreeChanges: true,
            workingTreeFiles: [
                ThreadGitWorkingTreeFile(path: "Sources/Features/Git/GitOverviewSheetView.swift", insertions: 42, deletions: 6),
                ThreadGitWorkingTreeFile(path: "Tests/GoatMobileiOSTests/ThreadGitTests.swift", insertions: 84, deletions: 0),
            ],
            aheadCount: 1,
            behindCount: 2,
            aheadOfDefaultCount: 2,
            pr: nil,
            sourceControlProviderKind: .github,
            worktreePath: "/Users/dev/goat/worktrees/feat-ios-review-git",
            projectId: "proj-goat",
            repository: "goat-si/goat",
            linkedPullRequests: [
                ThreadGitLinkedPullRequest(
                    repository: "goat-si/goat",
                    number: 6596,
                    url: "https://github.com/goat-si/goat/pull/6596",
                    title: "Native Review & Git sheets parity",
                    state: "open",
                    additions: 42,
                    deletions: 6,
                    isWatching: true
                ),
            ],
            capabilities: ThreadGitCapabilities(
                canLinkPullRequests: true,
                canWatchPullRequests: true
            )
        )
        behindClient.configurePreviewGitStatus(behindStatus, for: thread.threadId)
        let overviewBehindVM = GitOverviewViewModel(
            thread: thread,
            client: behindClient,
            feedbackStore: feedbackStore,
            initialStatus: behindStatus
        )

        // 3. GitCommit — single message editor + changed files list (U5-33)
        let commitVM = GitCommitViewModel(
            thread: thread,
            client: behindClient,
            feedbackStore: feedbackStore,
            initialStatus: behindStatus
        )

        // 4. GitBranches — default main only + existing branch cards (matching RN golden)
        let branchesClient = PreviewGoatCoreClient()
        branchesClient.configurePreviewGitStatus(cleanStatus, for: thread.threadId)
        let branchesVM = GitBranchesViewModel(
            thread: thread,
            client: branchesClient,
            feedbackStore: feedbackStore,
            initialStatus: cleanStatus,
            initialBranches: [
                ThreadGitBranchEntry(name: "main", current: true, isDefault: true, isRemote: false, worktreePath: nil),
            ]
        )

        // 5. GitConfirm — default branch push confirmation
        let defaultAheadStatus = ThreadGitStatusSnapshot(
            isRepo: true,
            refName: "main",
            isDefaultRef: true,
            hasPrimaryRemote: true,
            hasUpstream: true,
            hasWorkingTreeChanges: false,
            aheadCount: 2,
            behindCount: 0,
            capabilities: ThreadGitCapabilities()
        )
        let confirmClient = PreviewGoatCoreClient()
        confirmClient.configurePreviewGitStatus(defaultAheadStatus, for: thread.threadId)
        let confirmVM = GitConfirmViewModel(
            thread: thread,
            confirmAction: .push,
            client: confirmClient,
            feedbackStore: feedbackStore,
            initialStatus: defaultAheadStatus
        )

        // 6. GitOverview — M3-A after Commit, push & PR (shows View PR + Linked PR #6599)
        let afterCreatePRClient = PreviewGoatCoreClient()
        let m3aThread = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-ios-scaffold")
        _ = try await afterCreatePRClient.runThreadGitAction(
            thread: m3aThread,
            input: ThreadGitActionRequest(action: .commitPushPR)
        )
        let overviewAfterPRVM = GitOverviewViewModel(
            thread: m3aThread,
            client: afterCreatePRClient,
            feedbackStore: feedbackStore
        )
        await overviewAfterPRVM.load()
        let snapshotRegistry = GoatDestinationRegistry()
        snapshotRegistry.register(.pullRequest) { _ in EmptyView() }
        let snapshotNavigator = GoatNavigator(registry: snapshotRegistry)

        for scheme in [ColorScheme.light, .dark] {
            let palette = GoatColorPalette.resolved(for: scheme)
            let suffix = scheme == .dark ? "dark" : "light"

            try render(
                NavigationStack { GitOverviewSheetView(viewModel: overviewCleanVM) }
                    .environment(\.goatPalette, palette)
                    .tint(palette.focus.color),
                size: CGSize(width: 402, height: 640),
                scheme: scheme,
                to: directory.appendingPathComponent("git-overview-clean-\(suffix).png")
            )

            try render(
                NavigationStack { GitOverviewSheetView(viewModel: overviewBehindVM) }
                    .environment(\.goatPalette, palette)
                    .tint(palette.focus.color),
                size: CGSize(width: 402, height: 820),
                scheme: scheme,
                to: directory.appendingPathComponent("git-overview-behind-\(suffix).png")
            )

            try render(
                NavigationStack { GitOverviewSheetView(viewModel: overviewAfterPRVM) }
                    .environment(snapshotNavigator)
                    .environment(\.goatPalette, palette)
                    .tint(palette.focus.color),
                size: CGSize(width: 402, height: 820),
                scheme: scheme,
                to: directory.appendingPathComponent("git-overview-after-create-pr-\(suffix).png")
            )

            try render(
                NavigationStack { GitCommitSheetView(viewModel: commitVM) }
                    .environment(\.goatPalette, palette)
                    .tint(palette.focus.color),
                size: CGSize(width: 402, height: 760),
                scheme: scheme,
                to: directory.appendingPathComponent("git-commit-\(suffix).png")
            )

            try render(
                NavigationStack { GitBranchesSheetView(viewModel: branchesVM) }
                    .environment(\.goatPalette, palette)
                    .tint(palette.focus.color),
                size: CGSize(width: 402, height: 760),
                scheme: scheme,
                to: directory.appendingPathComponent("git-branches-\(suffix).png")
            )

            try render(
                GitConfirmSheetView(viewModel: confirmVM)
                    .environment(\.goatPalette, palette)
                    .tint(palette.focus.color),
                size: CGSize(width: 402, height: 520),
                scheme: scheme,
                to: directory.appendingPathComponent("git-confirm-\(suffix).png")
            )
        }
        #else
        throw XCTSkip("Snapshot rendering needs UIKit (run on an iOS Simulator)")
        #endif
    }

    #if canImport(UIKit)
    private func render<V: View>(_ view: V, size: CGSize, scheme: ColorScheme, to url: URL) throws {
        let controller = UIHostingController(rootView: view)
        controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = controller.overrideUserInterfaceStyle
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        for _ in 0..<3 {
            controller.view.setNeedsLayout()
            controller.view.layoutIfNeeded()
            RunLoop.main.run(mode: .default, before: .distantPast)
        }
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        format.opaque = true
        let image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
            controller.view.layer.render(in: UIGraphicsGetCurrentContext()!)
        }
        try XCTUnwrap(image.pngData()).write(to: url)
        window.isHidden = true
    }
    #endif
}
