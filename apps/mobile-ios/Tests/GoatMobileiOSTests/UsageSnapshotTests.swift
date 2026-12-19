import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

@MainActor
final class UsageSnapshotTests: XCTestCase {
    func testWriteUsageSnapshots() async throws {
        #if canImport(UIKit) && DEBUG
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let now = Date(timeIntervalSince1970: 1_797_694_440)
        let snapshot = try await PreviewUsageService().loadUsage(window: usageRangeWindow(.sevenDays, now: now, timeZone: .gmt))
        // 1D shows what a 1D load returns: today's day and its hours.
        let today = try await PreviewUsageService().loadUsage(window: usageRangeWindow(.oneDay, now: now, timeZone: .gmt))
        let names = ["usage-fleet", "usage-remaining", "usage-tokens-bar-7d", "usage-tokens-line-7d",
                     "usage-tokens-heatmap-30d", "usage-tokens-1d", "usage-empty"]
        for name in names {
            let initial = name == "usage-empty" ? UsageSnapshot.noEnvironments : name == "usage-tokens-1d" ? today : snapshot
            let model = UsageViewModel(now: now, timeZone: .gmt, initialSnapshot: initial)
            if name == "usage-remaining" { model.selectTab(.limits) }
            if name.hasPrefix("usage-tokens") || name == "usage-empty" { model.selectTab(.usage) }
            if name == "usage-tokens-line-7d" { model.selectChartKind(.line) }
            if name == "usage-tokens-heatmap-30d" { model.selectRange(.thirtyDays) }
            if name == "usage-tokens-1d" { model.selectRange(.oneDay) }
            for scheme in [ColorScheme.light, .dark] {
                let palette = GoatColorPalette.resolved(for: scheme)
                let view = NavigationStack { UsageScreenView(viewModel: model, onSelectMachine: { _ in }, onManageChatGPTUsage: {}) }
                    .environment(\.goatPalette, palette)
                    .tint(palette.focus.color)
                let suffix = scheme == .dark ? "dark" : "light"
                try render(view, size: CGSize(width: 402, height: 1500), scheme: scheme,
                           to: directory.appendingPathComponent("\(name)-\(suffix).png"))
            }
        }
        #else
        throw XCTSkip("Snapshot rendering needs a Debug iOS Simulator build")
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
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.6))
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
