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
                     "usage-tokens-heatmap-30d", "usage-tokens-1d", "usage-empty", "usage-remaining-empty", "usage-tokens-all-machines", "usage-tokens-peer", "usage-remaining-peer"]
        for name in names {
            var initial = name.hasSuffix("empty") ? UsageSnapshot.noEnvironments : name == "usage-tokens-1d" ? today : snapshot
            if name == "usage-tokens-all-machines", let environment = snapshot.environments.first {
                initial.fleetTotals = environment.totals
                initial.fleetProviders = environment.providers
                initial.fleetDaily = environment.daily
                initial.fleetLedgerMachines = [.init(id: "studio", name: "Mac Studio", status: .reporting, totals: environment.totals)]
            }
            let model = UsageViewModel(now: now, timeZone: .gmt, initialSnapshot: initial)
            if name == "usage-remaining" { model.selectTab(.limits) }
            if name == "usage-remaining-empty" || name == "usage-remaining-peer" { model.selectTab(.limits) }
            if name.hasSuffix("-peer"), let peer = initial.peers.first { model.selectPeer(peer) }
            if name.hasPrefix("usage-tokens") || name == "usage-empty" { model.selectTab(.usage) }
            if name == "usage-tokens-line-7d" { model.selectChartKind(.line); model.tapDay("2026-12-19") }
            if name == "usage-tokens-all-machines" { model.selectAllMachines() }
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
        for name in ["usage-account", "usage-account-missing"] {
            for scheme in [ColorScheme.light, .dark] {
                let palette = GoatColorPalette.resolved(for: scheme)
                var accountSnapshot = snapshot
                accountSnapshot.environments[0].limits[0].zeroSpendCap = true
                accountSnapshot.environments[0].limits[0].windows[0].kind = "rolling"
                accountSnapshot.environments[0].limits[0].windows[0].restoresPercent = 20
                let account = accountSnapshot.environments[0].limits[0]
                let params = ["accountKey": name == "usage-account" ? account.id : "missing", "environmentIds": "studio,laptop",
                              "windowId": account.windows[0].id, "windowKind": "rolling"]
                let model = UsageAccountViewModel(request: .init(.settingsUsageAccount, params: params), initialSnapshot: accountSnapshot)
                let view = NavigationStack { UsageAccountPage(model: model) }.environment(\.goatPalette, palette)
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
