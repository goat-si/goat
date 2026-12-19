import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

/// Opt-in headless PNGs of the Thread Review surfaces for PR evidence (`TEST_RUNNER_GOAT_SNAPSHOT_DIR=<dir>`
/// on an iOS Simulator run). Skips everywhere else; nothing is written to the repository.
@MainActor
final class ThreadReviewSnapshotTests: XCTestCase {
    func testWriteThreadReviewSnapshots() async throws {
        #if canImport(UIKit)
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set TEST_RUNNER_GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)

        let thread = GoatThreadRef(environmentId: "env-preview", threadId: "thr-ios-scaffold")
        let prefs = SettingsPreferences(storage: MemoryPreferenceStorage())

        // 1. Empty review ("No review diffs")
        let emptyClient = PreviewGoatCoreClient()
        emptyClient.configurePreviewReviewSections([], for: thread.threadId)
        let emptyVM = ThreadReviewViewModel(
            thread: thread,
            client: emptyClient,
            preferences: prefs,
            reviewSelection: ThreadReviewSelection(),
            selectionStore: ThreadReviewSelectionStore(),
            commentStore: ThreadReviewCommentSelectionStore(),
            feedbackStore: ThreadGitActionFeedbackStore()
        )
        await emptyVM.load()

        // 2. Populated diff + active range selection bar
        let diffClient = PreviewGoatCoreClient()
        let diffCommentStore = ThreadReviewCommentSelectionStore()
        let diffVM = ThreadReviewViewModel(
            thread: thread,
            client: diffClient,
            preferences: prefs,
            reviewSelection: ThreadReviewSelection(),
            selectionStore: ThreadReviewSelectionStore(),
            commentStore: diffCommentStore,
            feedbackStore: ThreadGitActionFeedbackStore()
        )
        await diffVM.load()
        if let firstFile = diffVM.visibleFiles.first, firstFile.lineRows.count >= 5 {
            diffVM.longPressLine(file: firstFile, lineIndex: 2)
            _ = diffVM.tapLine(file: firstFile, lineIndex: 4)
        }

        // 3. Regular-width split-view auxiliary Changed files pane (RN ReviewSheet.tsx:710)
        let splitVM = ThreadReviewViewModel(
            thread: thread,
            client: diffClient,
            preferences: prefs,
            reviewSelection: ThreadReviewSelection(),
            selectionStore: ThreadReviewSelectionStore(),
            commentStore: ThreadReviewCommentSelectionStore(),
            feedbackStore: ThreadGitActionFeedbackStore()
        )
        await splitVM.load()
        splitVM.isChangedFilesPresented = true
        splitVM.selectedFileID = splitVM.visibleFiles.first?.id

        // 4. Add Comment sheet with range selection
        let commentSheetStore = ThreadReviewCommentSelectionStore()
        if let firstFile = diffVM.visibleFiles.first, firstFile.lineRows.count >= 4 {
            let scope = ReviewCommentSelectionScope(
                sheetID: commentSheetStore.nextSheetID(),
                thread: thread,
                sectionID: "git:branch-range",
                contentKey: "branch-range-hash"
            )
            commentSheetStore.setTarget(
                scope: scope,
                target: ReviewCommentTarget(
                    sectionId: "git:branch-range",
                    sectionTitle: "Changes",
                    filePath: firstFile.path,
                    lines: firstFile.lineRows,
                    startIndex: 2,
                    endIndex: 4
                )
            )
        }

        let phoneSize = CGSize(width: 402, height: 874)
        let padSize = CGSize(width: 960, height: 740)
        for scheme in [ColorScheme.light, .dark] {
            let palette = GoatColorPalette.resolved(for: scheme)
            let suffix = scheme == .dark ? "dark" : "light"

            try render(
                NavigationStack { ThreadReviewScreen(viewModel: emptyVM) }
                    .environment(\.goatPalette, palette)
                    .environment(\.horizontalSizeClass, .compact)
                    .tint(palette.focus.color),
                size: phoneSize,
                scheme: scheme,
                to: directory.appendingPathComponent("review-empty-\(suffix).png")
            )

            try render(
                NavigationStack { ThreadReviewScreen(viewModel: diffVM) }
                    .environment(\.goatPalette, palette)
                    .environment(\.horizontalSizeClass, .compact)
                    .tint(palette.focus.color),
                size: phoneSize,
                scheme: scheme,
                to: directory.appendingPathComponent("review-diff-\(suffix).png")
            )

            try render(
                NavigationStack { ThreadReviewScreen(viewModel: splitVM) }
                    .environment(\.goatPalette, palette)
                    .environment(\.horizontalSizeClass, .regular)
                    .environment(\.threadHeaderLayout, .padSplit)
                    .tint(palette.focus.color),
                size: padSize,
                scheme: scheme,
                to: directory.appendingPathComponent("review-split-changed-files-\(suffix).png")
            )

            try render(
                ThreadReviewCommentSheet(
                    thread: thread,
                    client: diffClient,
                    commentStore: commentSheetStore,
                    preferences: prefs
                )
                .environment(\.goatPalette, palette)
                .tint(palette.focus.color),
                size: phoneSize,
                scheme: scheme,
                to: directory.appendingPathComponent("review-comment-sheet-\(suffix).png")
            )

            let samplePNG = Self.makeSampleAttachmentPNG(size: CGSize(width: 320, height: 220))
            let previewAttachments = [
                ThreadReviewCommentImageAttachment(
                    id: "preview-1",
                    filename: "review-screenshot.png",
                    mimeType: "image/png",
                    data: samplePNG
                ),
                ThreadReviewCommentImageAttachment(
                    id: "preview-2",
                    filename: "diff-callout.png",
                    mimeType: "image/png",
                    data: samplePNG
                ),
            ]
            try render(
                ThreadReviewCommentImagePreview(
                    attachments: previewAttachments,
                    selectedID: .constant("preview-1"),
                    onClose: {}
                )
                .environment(\.goatPalette, palette)
                .tint(palette.focus.color),
                size: phoneSize,
                scheme: scheme,
                to: directory.appendingPathComponent("review-comment-preview-\(suffix).png")
            )
        }
        #else
        throw XCTSkip("Snapshot rendering needs UIKit (run on an iOS Simulator)")
        #endif
    }

    #if canImport(UIKit)
    private static func makeSampleAttachmentPNG(size: CGSize) -> Data {
        let renderer = UIGraphicsImageRenderer(size: size)
        let image = renderer.image { ctx in
            UIColor(red: 0.14, green: 0.24, blue: 0.38, alpha: 1).setFill()
            ctx.fill(CGRect(origin: .zero, size: size))
            UIColor(red: 0.22, green: 0.68, blue: 0.45, alpha: 1).setFill()
            ctx.fill(CGRect(x: 24, y: 28, width: size.width - 48, height: 34))
            UIColor(white: 0.94, alpha: 0.9).setFill()
            ctx.fill(CGRect(x: 24, y: 80, width: size.width - 80, height: 18))
            ctx.fill(CGRect(x: 24, y: 112, width: size.width - 120, height: 18))
        }
        return image.pngData() ?? Data()
    }
    private func render<V: View>(_ view: V, size: CGSize, scheme: ColorScheme, to url: URL) throws {
        let controller = UIHostingController(rootView: view)
        controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = controller.overrideUserInterfaceStyle
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        for _ in 0..<8 {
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
