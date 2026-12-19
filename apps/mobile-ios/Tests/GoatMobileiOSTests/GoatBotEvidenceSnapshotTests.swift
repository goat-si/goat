import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

/// Opt-in headless PNGs of the GOAT Bot states this lane adds (run panel, Select text sheet, first-load failure), drawn
/// through UIHostingController so UIKit text and layout measurement run as in the app. Skips unless GOAT_SNAPSHOT_DIR
/// is set.
@MainActor
final class GoatBotEvidenceSnapshotTests: XCTestCase {
    func testWriteGoatBotEvidence() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        #if canImport(UIKit)
        let viewModel = GoatBotFullViewModel(
            service: PreviewGoatBotFullService(),
            clock: GoatBotFullFixtures.clock,
            now: { GoatBotFullFixtures.referenceDate }
        )
        await viewModel.start()
        await viewModel.loadTask?.value
        await viewModel.homeTask?.value
        viewModel.toggleRunPanel(routineID: "rt-brief", firingID: "f5")
        // The app's own navigation, so controls show or hide the way they do in the app (Channels: P7T1a-05).
        let app = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        GoatAppDestinations.register(into: app.navigator.registry, workspace: app)
        viewModel.navigation = GoatBotRouteScreen.navigation(workspace: app, state: GoatBotRouteState(), openURL: { _ in })

        let failing = ScriptedGoatBotService()
        await failing.setError("listBots", GoatBotServiceError.failed("Computer offline"))
        let failed = GoatBotFullViewModel(service: failing)
        await failed.start()

        // The composer's @ menu over the preview chat (P6G3-04).
        let mentioning = GoatBotFullViewModel(
            service: PreviewGoatBotFullService(),
            clock: GoatBotFullFixtures.clock,
            now: { GoatBotFullFixtures.referenceDate }
        )
        await mentioning.start()
        await mentioning.loadTask?.value
        mentioning.triggerSources = GoatBotRouteScreen.triggerSources(PreviewGoatCoreFixtures.sampleSnapshot)
        mentioning.composerText = "Summarize @"

        // A requested bot that is not listed (P6G3-05).
        let missing = GoatBotFullViewModel(service: PreviewGoatBotFullService())
        missing.requestedBotID = "bot-not-there"
        await missing.start()

        // The roster still loading: no header or composer yet (P8A1-08).
        let slow = ScriptedGoatBotService()
        await slow.hold("listBots")
        let loading = GoatBotFullViewModel(service: slow)
        let loadingStart = Task { await loading.start() }
        await slow.arrived("listBots")

        let message = viewModel.rows.last(where: { !$0.text.isEmpty })?.text ?? ""
        for (theme, palette, scheme) in [("light", GoatColorPalette.light, ColorScheme.light), ("dark", .dark, .dark)] {
            try render(GoatBotRoutinesAndApprovalsView(viewModel: viewModel), palette: palette, scheme: scheme, height: 1500,
                       to: directory.appendingPathComponent("goat-bot-run-panel-\(theme).png"))
            try render(GoatBotSelectTextSheet(text: message, onDone: {}), palette: palette, scheme: scheme,
                       to: directory.appendingPathComponent("goat-bot-select-text-\(theme).png"))
            try render(GoatBotChatView(viewModel: failed), palette: palette, scheme: scheme,
                       to: directory.appendingPathComponent("goat-bot-first-load-failed-\(theme).png"))
            try render(GoatBotChatView(viewModel: mentioning), palette: palette, scheme: scheme,
                       to: directory.appendingPathComponent("goat-bot-mention-menu-\(theme).png"))
            try render(GoatBotChatView(viewModel: missing), palette: palette, scheme: scheme,
                       to: directory.appendingPathComponent("goat-bot-unavailable-\(theme).png"))
            try render(GoatBotChatView(viewModel: loading), palette: palette, scheme: scheme,
                       to: directory.appendingPathComponent("goat-bot-loading-\(theme).png"))
        }
        await slow.release("listBots")
        await loadingStart.value
        #else
        throw XCTSkip("Snapshot rendering needs UIKit")
        #endif
    }

    #if canImport(UIKit)
    private func render(
        _ content: some View,
        palette: GoatColorPalette,
        scheme: ColorScheme,
        height: CGFloat = 844,
        to url: URL
    ) throws {
        let size = CGSize(width: 390, height: height)
        let controller = UIHostingController(rootView: content
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)
            .frame(width: size.width, height: size.height)
            .background(palette.screen.color))
        controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        controller.safeAreaRegions = []
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = controller.overrideUserInterfaceStyle
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        // Two layout passes: onAppear measurements (the reply's Show more) settle in the second.
        for _ in 0..<2 {
            controller.view.setNeedsLayout()
            controller.view.layoutIfNeeded()
            RunLoop.main.run(until: Date().addingTimeInterval(0.05))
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
