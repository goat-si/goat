import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(AppKit) && !canImport(UIKit)
import AppKit
#endif

/// Opt-in evidence for the pass-8 follow-up, drawn headless on macOS, Light and Dark (run with GOAT_SNAPSHOT_DIR):
/// queued messages ending the thread inside the feed, and Terminal's Attach output line picker.
@MainActor
final class S8Pass8EvidenceTests: XCTestCase {
    func testWriteQueuedFeedAndTerminalPickerSnapshots() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        #if canImport(AppKit) && !canImport(UIKit)
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        _ = NSApplication.shared
        for (themeName, palette, scheme) in [
            ("light", GoatColorPalette.light, ColorScheme.light),
            ("dark", GoatColorPalette.dark, ColorScheme.dark),
        ] {
            let client = PreviewGoatCoreClient()
            let viewModel = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: client)
            await viewModel.load()
            client.simulateOfflineForThreadIDs = ["thr-ios-scaffold"]
            viewModel.draftText = "Ship the release notes once the host is back."
            await viewModel.sendDraft()
            viewModel.draftText = "Then run the full gate again and post the numbers."
            await viewModel.sendDraft()
            try await render(
                NavigationStack { ThreadDetailView(viewModel: viewModel) },
                size: CGSize(width: 402, height: 874), palette: palette, scheme: scheme,
                to: directory.appendingPathComponent("s8-queued-in-feed-\(themeName)-headless.png")
            )

            var selection = TerminalContextSelection(capturedText: """
            $ swift test -j 4
            Building for debugging...
            Build complete! (31.52s)
            Executed 1783 tests, with 39 tests skipped and 0 failures
            $ node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD
            discipline: 0 finding(s)
            """)
            selection.tap(line: 2)
            selection.tap(line: 3)
            try await render(
                TerminalContextSheet(selection: selection) { _ in },
                size: CGSize(width: 402, height: 620), palette: palette, scheme: scheme,
                to: directory.appendingPathComponent("s8-terminal-attach-output-picker-\(themeName)-headless.png")
            )
        }
        #else
        _ = path
        throw XCTSkip("Headless render uses AppKit")
        #endif
    }

    #if canImport(AppKit) && !canImport(UIKit)
    private func render(
        _ view: some View, size: CGSize, palette: GoatColorPalette, scheme: ColorScheme, to url: URL
    ) async throws {
        let root = view
            .tint(palette.focus.color)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)
        let hosting = NSHostingView(rootView: root)
        hosting.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        hosting.frame = NSRect(origin: .zero, size: size)
        let window = NSWindow(contentRect: hosting.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.appearance = hosting.appearance
        window.contentView = hosting
        hosting.layoutSubtreeIfNeeded()
        // Await (do not spin the run loop) so the screen's own .task load can run on the main actor.
        try await Task.sleep(for: .seconds(1.5)) // discipline-allow: test-fixed-sleep opt-in evidence render settles SwiftUI layout; no child process, no deadline under test
        hosting.layoutSubtreeIfNeeded()
        let rep = try XCTUnwrap(hosting.bitmapImageRepForCachingDisplay(in: hosting.bounds))
        hosting.cacheDisplay(in: hosting.bounds, to: rep)
        try XCTUnwrap(rep.representation(using: .png, properties: [:])).write(to: url)
        window.contentView = nil
    }
    #endif
}
