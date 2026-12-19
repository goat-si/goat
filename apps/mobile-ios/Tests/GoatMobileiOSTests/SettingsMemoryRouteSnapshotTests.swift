import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

@MainActor
final class SettingsMemoryRouteSnapshotTests: XCTestCase {
    func testWriteMemoryRouteSnapshots() async throws {
        #if canImport(UIKit)
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let online = SettingsMachineRecord(id: "synthetic-selected-tunnel", label: "Test hub", status: .online)
        let offline = SettingsMachineRecord(id: "two", label: "Two", status: .offline)
        let knownOffline = SettingsMachineRecord(id: online.id, label: online.label, status: .offline)
        let fixtures: [(String, [String: String], [SettingsMachineRecord], SettingsMemoryRouteViewModel.Tab?, Bool)] = [
            ("chooser", [:], [online, offline], nil, true),
            ("invalid", ["memoryId": "bad"], [online], nil, true),
            ("offline", ["environmentId": "two"], [offline], nil, true),
            ("loading", ["environmentId": online.id], [online], nil, true),
            ("failure", ["environmentId": online.id], [online], nil, true),
            ("connected-overview", ["environmentId": online.id], [online], .overview, true),
            ("connected-history", ["environmentId": online.id], [online], .history, true),
            ("connected-configure", ["environmentId": online.id], [online], .configure, true),
            ("offline-known", ["environmentId": online.id], [online], nil, true),
            ("legacy-browser", ["environmentId": online.id], [online], nil, false),
            ("legacy-detail", ["environmentId": online.id, "memorySpaceId": "00000000-0000-4000-8000-000000000001", "memoryId": "00000000-0000-4000-8000-000000000002"], [online], nil, false),
            ("legacy-no-permission", ["environmentId": online.id], [online], nil, false)
        ]
        for (name, params, machines, tab, isGoat2) in fixtures {
            for scheme in [ColorScheme.light, .dark] {
                let client = PreviewGoatCoreClient()
                if isGoat2 {
                    try client.setPreviewLegacyMemoryAccess(
                        environmentID: online.id,
                        snapshot: .init(authenticated: true, permissions: ["memory:read", "memory:write"], proxiedByHub: false, isGoat2Pen: true)
                    )
                } else if name == "legacy-no-permission" {
                    try client.setPreviewLegacyMemoryAccess(
                        environmentID: online.id,
                        snapshot: .init(authenticated: true, permissions: [], proxiedByHub: false, isGoat2Pen: false)
                    )
                }
                if name == "failure" { client.forcedError = .rpcFailure(message: "Synthetic failure") }
                let model = SettingsMemoryRouteViewModel(params: params, machines: machines, client: client)
                if name != "loading" { await model.load() }
                if let tab { model.selectedTab = tab }
                if name == "offline-known" { await model.updateMachines([knownOffline]) }
                let palette = GoatColorPalette.resolved(for: scheme)
                let page = SettingsMemoryRouteView(model: model, canOpen: { _ in false }, onOpen: { _ in })
                let root = NavigationStack { page.snapshotContent }
                    .environment(\.goatPalette, palette).tint(palette.focus.color)
                let suffix = scheme == .dark ? "dark" : "light"
                try render(root, scheme: scheme, to: directory.appendingPathComponent("settings-memory-\(name)-\(suffix).png"))
                model.stop()
            }
        }
        #else
        throw XCTSkip("Snapshot rendering needs UIKit")
        #endif
    }

    #if canImport(UIKit)
    private func render<V: View>(_ view: V, scheme: ColorScheme, to url: URL) throws {
        let controller = UIHostingController(rootView: view)
        controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        let size = CGSize(width: 402, height: 1000)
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
