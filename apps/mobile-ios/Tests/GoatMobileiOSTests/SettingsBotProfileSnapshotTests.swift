import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

@MainActor
final class SettingsBotProfileSnapshotTests: XCTestCase {
    func testWriteProfileStates() async throws {
        #if canImport(UIKit)
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let client = PreviewGoatCoreClient()
        let loaded = SettingsBotProfileModel(load: { try await client.loadBotProfileSettings(environmentID: "studio") }, rename: { _, _, _ in })
        let offline = SettingsBotProfileModel(load: {
            .init(environmentID: "studio", connected: false, writable: true, supportsProfileEditing: true, canManage: true, supportsMemoryIsolation: true,
                  bots: [.init(id: "main", name: "GOAT Bot", isMain: true, archived: false)])
        }, rename: { _, _, _ in })
        let failed = SettingsBotProfileModel(load: { throw GoatCoreError.coreBindingNotAttached(operation: "profile") }, rename: { _, _, _ in })
        await loaded.refresh(); await offline.refresh(); await failed.refresh()
        for (name, model) in [("loaded", loaded), ("offline", offline), ("error", failed)] {
            for scheme in [ColorScheme.light, .dark] {
                let palette = GoatColorPalette.resolved(for: scheme)
                let root = NavigationStack { List {
                    SettingsBotProfileSection(model: model)
                    SettingsBotMemorySection(model: model)
                    SettingsBotMembersSection(model: model)
                } }.environment(\.goatPalette, palette).tint(palette.focus.color)
                let size = CGSize(width: 402, height: 1100)
                let controller = UIHostingController(rootView: root)
                controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
                let window = UIWindow(frame: CGRect(origin: .zero, size: size))
                window.overrideUserInterfaceStyle = controller.overrideUserInterfaceStyle
                window.rootViewController = controller; window.makeKeyAndVisible()
                controller.view.frame = window.bounds; controller.view.layoutIfNeeded()
                let format = UIGraphicsImageRendererFormat(); format.scale = 2; format.opaque = true
                let image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
                    controller.view.layer.render(in: UIGraphicsGetCurrentContext()!)
                }
                let suffix = scheme == .dark ? "dark" : "light"
                try XCTUnwrap(image.pngData()).write(to: directory.appendingPathComponent("settings-bot-profile-\(name)-\(suffix).png"))
                window.isHidden = true
            }
        }
        #else
        throw XCTSkip("Snapshot rendering needs UIKit (run on an iOS Simulator)")
        #endif
    }
}
