import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(AppKit) && !canImport(UIKit)
import AppKit
#endif

/// Opt-in evidence: the real thread screen with its pending approval and question cards, drawn headless at the
/// height left above the keyboard (874 pt iPhone minus RN's 336 pt keyboard estimate), Light and Dark.
/// Run with GOAT_SNAPSHOT_DIR set (`swift test` on macOS).
@MainActor
final class S8KeyboardEvidenceTests: XCTestCase {
    func testWriteKeyboardHeightThreadSnapshots() throws {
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
            let viewModel = ThreadDetailViewModel(threadID: "thr-keychain", client: PreviewGoatCoreClient())
            let size = CGSize(width: 402, height: 874 - 336)
            let root = NavigationStack { ThreadDetailView(viewModel: viewModel) }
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
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 1.5))
            hosting.layoutSubtreeIfNeeded()
            let rep = try XCTUnwrap(hosting.bitmapImageRepForCachingDisplay(in: hosting.bounds))
            hosting.cacheDisplay(in: hosting.bounds, to: rep)
            let data = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
            try data.write(to: directory.appendingPathComponent("s8-thread-pending-keyboard-up-\(themeName)-headless.png"))
            window.contentView = nil
        }
        #else
        _ = path
        throw XCTSkip("Headless render uses AppKit")
        #endif
    }
}
