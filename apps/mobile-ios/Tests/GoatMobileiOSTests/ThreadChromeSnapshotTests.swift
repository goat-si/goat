import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

/// Opt-in headless PNGs of the thread header for PR evidence (`TEST_RUNNER_GOAT_SNAPSHOT_DIR=<dir>` on an iOS
/// Simulator run). Every destination is wired with a no-op so the header shows all of RN's items; the app wires them
/// through the shell's navigator. Without the variable the case skips and nothing is written.
@MainActor
final class ThreadChromeSnapshotTests: XCTestCase {
    private func outputDirectory() throws -> URL {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set TEST_RUNNER_GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let url = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    private static var allWired: ThreadChromeDestinations {
        ThreadChromeDestinations(
            openReview: {}, openGitOverview: {}, openFiles: {}, openTerminal: { _ in }, openNewTerminal: { _ in },
            runProjectScript: { _ in }, openChangeRequest: { _ in true }, pullBranch: {},
            runGitAction: { _ in }, confirmGitAction: { _ in }, mergeBack: {}, copyThread: {}, openSideChat: {},
            backToMainThread: {}, archiveSideChat: {}, openComputerUseHistory: {}, followThread: {}, stopFollowing: {},
            startNewTask: {}, openHistorySearch: { _ in }
        )
    }

    private struct Host: View {
        let palette: GoatColorPalette
        let scheme: ColorScheme
        let layout: ThreadHeaderLayout
        let viewModel: ThreadDetailViewModel

        var body: some View {
            // Same root tint as the app (`GoatAppRootView.swift:33`).
            NavigationStack {
                ThreadDetailView(
                    viewModel: viewModel,
                    destinations: ThreadChromeSnapshotTests.allWired,
                    boardService: PreviewThreadBoardService()
                )
            }
            .tint(palette.focus.color)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)
            .environment(\.threadHeaderLayout, layout)
        }
    }

    func testWriteThreadHeaderSnapshots() throws {
        let directory = try outputDirectory()
        #if canImport(UIKit)
        var written: [String] = []
        for (themeName, palette, scheme) in [
            ("light", GoatColorPalette.light, ColorScheme.light),
            ("dark", GoatColorPalette.dark, ColorScheme.dark),
        ] {
            for (device, size, layout) in [
                ("iphone", CGSize(width: 402, height: 874), ThreadHeaderLayout.phone),
                ("ipad", CGSize(width: 820, height: 1180), ThreadHeaderLayout.padSplit),
            ] {
                let viewModel = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: PreviewGoatCoreClient())
                let file = directory.appendingPathComponent("s6-thread-header-\(device)-\(themeName)-headless@2x.png")
                try render(Host(palette: palette, scheme: scheme, layout: layout, viewModel: viewModel), size: size, scheme: scheme, to: file)
                written.append(file.lastPathComponent)
            }
        }
        XCTAssertEqual(written.count, 4)
        #else
        _ = directory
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
        controller.view.layoutIfNeeded()
        // Lets the thread and header snapshots load from the preview client before drawing.
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 1.0))
        controller.view.layoutIfNeeded()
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
