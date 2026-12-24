import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// Opt-in screenshots of the banner in both palettes; follows SettingsProviderAccountsSnapshotTests.
@MainActor
final class RemoteVaultSnapshotTests: XCTestCase {
    func testWriteRemoteVaultSnapshots() throws {
        #if canImport(UIKit)
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set TEST_RUNNER_GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let item = RemoteVaultItem(id: "sec_1", label: "npm release", origin: "https://www.npmjs.com", hostID: "a", hostName: "Mac Studio")
        let refused = SecretVaultL10n.remoteVault(.approveThere, host: "Mac Studio", machine: "Linux B")
        for scheme in [ColorScheme.light, .dark] {
            let palette = GoatColorPalette.resolved(for: scheme)
            let view = VStack(spacing: 20) {
                RemoteVaultLocationPanel(items: [item], machine: "Linux B", maySend: true, perform: { _ in nil })
                RemoteVaultLocationPanel(items: [item], machine: "Linux B", maySend: false, perform: { _ in nil })
                RemoteVaultLocationPanel(items: [item], machine: "Linux B", maySend: true, notice: refused, perform: { _ in nil })
                Spacer(minLength: 0)
            }
            .padding(20)
            .background(palette.sheet.color)
            .environment(\.goatPalette, palette)
            try render(view, scheme: scheme, to: directory.appendingPathComponent("remote-vault-\(scheme == .dark ? "dark" : "light").png"))
        }
        #else
        throw XCTSkip("Snapshot rendering needs UIKit (run on an iOS Simulator)")
        #endif
    }

    #if canImport(UIKit)
    private func render<V: View>(_ view: V, scheme: ColorScheme, to url: URL) throws {
        let size = CGSize(width: 402, height: 960)
        let controller = UIHostingController(rootView: view)
        controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = controller.overrideUserInterfaceStyle
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.6))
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
