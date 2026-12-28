import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// Opt-in evidence for a pull request, as in CloudAgentsTests: the start page in Light and Dark.
@MainActor
final class CloudStartSnapshotTests: XCTestCase {
    #if canImport(UIKit)
    private func model(_ computer: CloudStartComputer, handoff: CloudStartPlace? = nil) async -> CloudStartModel {
        let model = CloudStartModel(
            environmentID: "studio", client: computer, handoff: handoff, sessionRules: CloudStartGolden.sessionRules, rules: CloudStartGolden.rules,
            held: CloudAgentsHeldSteps(), now: { 0 }, makeID: { UUID().uuidString }
        )
        await model.load()
        model.message = "Fix the login test"
        return model
    }

    /// Opus 5.6 at Extra High for a repository that the account reaches.
    private func chosen(_ computer: CloudStartComputer) async -> CloudStartModel {
        let model = await model(computer)
        await model.change(.account(.init(providerId: "claudeCloud", providerInstanceId: "claude-1")))
        await model.work(in: CloudStartPlace(repository: "github.com/acme/app"))
        await model.change(.model("claude-opus-5-6"))
        await model.change(.effort("xhigh"))
        return model
    }

    private func pages() async -> [(String, CloudStartModel)] {
        let gone = CloudStartComputer(), lost = await chosen(gone)
        gone.accounts = "modelLost"
        _ = await lost.start()
        let handoff = await model(CloudStartComputer(), handoff: CloudStartPlace(repository: "github.com/acme/app", branch: "fix/login"))
        await handoff.change(.account(.init(providerId: "codexCloud", providerInstanceId: "codex-1")))
        await handoff.change(.model("gpt-6.1-terra"))
        let noEffort = await model(CloudStartComputer())
        await noEffort.change(.account(.init(providerId: "antigravityCloud", providerInstanceId: "antigravity")))
        await noEffort.change(.model("gemini-4-neon"))
        return [("chosen", await chosen(CloudStartComputer())), ("model-gone", lost), ("handoff", handoff), ("no-effort", noEffort)]
    }
    #endif

    func testWriteCloudStartSnapshots() async throws {
        #if canImport(UIKit)
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set TEST_RUNNER_GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { GoatL10n.setActiveLocale(Locale(identifier: "en")) }
        let pages = await pages()
        for scheme in [ColorScheme.light, .dark] {
            for (name, model) in pages {
                try render(model, "ios-cloud-start-\(name)", scheme, to: directory)
            }
            try render(pages[0].1, "ios-cloud-start-large-text", scheme, size: .accessibility2, to: directory)
            GoatL10n.setActiveLocale(Locale(identifier: "ko"))
            try render(pages[1].1, "ios-cloud-start-model-gone-ko", scheme, to: directory)
            GoatL10n.setActiveLocale(Locale(identifier: "en"))
        }
        #else
        throw XCTSkip("Snapshot rendering needs UIKit (run on an iOS Simulator)")
        #endif
    }

    #if canImport(UIKit)
    private func render(_ model: CloudStartModel, _ name: String, _ scheme: ColorScheme, size: DynamicTypeSize = .large, to directory: URL) throws {
        let palette = GoatColorPalette.resolved(for: scheme)
        let page = NavigationStack { CloudStartPage(model: model) { _ in } }
            .environment(\.goatPalette, palette).tint(palette.focus.color).dynamicTypeSize(size)
        let bounds = CGRect(x: 0, y: 0, width: 402, height: 874)
        let window = UIWindow(frame: bounds)
        window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        window.rootViewController = UIHostingController(rootView: page)
        window.makeKeyAndVisible()
        window.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.6))
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        // A test without an app has no render server, so drawHierarchy would write a blank picture.
        let image = UIGraphicsImageRenderer(size: bounds.size, format: format).image { context in
            UITraitCollection.current = window.traitCollection
            window.layer.render(in: context.cgContext)
        }
        let file = directory.appendingPathComponent("\(name)-\(scheme == .dark ? "dark" : "light").png")
        try XCTUnwrap(image.pngData()).write(to: file)
        window.isHidden = true
    }
    #endif
}
