import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

/// Opt-in headless Bots tab PNGs. Skips unless GOAT_SNAPSHOT_DIR is set.
@MainActor
final class BotsTabSnapshotTests: XCTestCase {
    func testWriteBotsTabSnapshots() throws {
        let directory = try outputDirectory()
        #if canImport(UIKit)
        var written: [String] = []
        for (themeName, palette, scheme) in [
            ("light", GoatColorPalette.light, ColorScheme.light),
            ("dark", GoatColorPalette.dark, ColorScheme.dark),
        ] {
            let shots: [(String, CGSize, AnyView)] = [
                ("bots-populated", CGSize(width: 390, height: 980), AnyView(populated(palette))),
                ("bots-only-bot", CGSize(width: 390, height: 360), AnyView(onlyBot(palette))),
                ("bots-pair", CGSize(width: 390, height: 420), AnyView(BotsPairCard(onScan: {}))),
                ("bots-offline", CGSize(width: 390, height: 280), AnyView(card(offlineStrip()))),
                ("bots-load-failed", CGSize(width: 390, height: 280), AnyView(card(failedStrip()))),
                ("bots-pending", CGSize(width: 390, height: 340), AnyView(pending())),
                ("bots-new-bot-more", CGSize(width: 390, height: 820), AnyView(newBot())),
            ]
            for (name, size, view) in shots {
                let file = directory.appendingPathComponent(name + "-" + themeName + ".png")
                try render(Host(palette: palette, scheme: scheme) { view }, size: size, scheme: scheme, to: file)
                written.append(file.lastPathComponent)
            }
        }
        XCTAssertEqual(written.count, 14)
        #else
        _ = directory
        throw XCTSkip("Snapshot rendering needs UIKit")
        #endif
    }

    /// The whole tab (header included) on a preview workspace: populated, no machine, every machine offline, and the
    /// first load still pending.
    func testWriteBotsTabFullScreens() async throws {
        let directory = try outputDirectory()
        #if canImport(UIKit)
        let base = PreviewGoatCoreFixtures.sampleSnapshot
        let bots = [bot("bot-main", name: "GOAT")] + (1...9).map { bot("b" + String($0), name: "Bot " + String($0)) }
        let offlineMachines = base.machines.map {
            MachineSummary(id: $0.id, name: $0.name, transportLabel: $0.transportLabel, status: .offline, activeThreadCount: 0)
        }
        func snapshot(machines: [MachineSummary], active: MachineSummary?, bots: [BotRosterItem]) -> WorkspaceSnapshot {
            WorkspaceSnapshot(
                accountInitials: base.accountInitials, activeMachine: active, machines: machines, bots: bots,
                threads: base.threads, inboxItems: base.inboxItems, librarySections: base.librarySections
            )
        }
        let screens: [(String, WorkspaceSnapshot, Bool)] = [
            ("bots-tab-populated", snapshot(machines: base.machines, active: base.activeMachine, bots: bots), true),
            ("bots-tab-pair", snapshot(machines: [], active: nil, bots: []), true),
            ("bots-tab-offline", snapshot(machines: offlineMachines, active: offlineMachines.first, bots: bots), true),
            ("bots-tab-pending", snapshot(machines: base.machines, active: base.activeMachine, bots: bots), false),
        ]
        var written = 0
        for (themeName, palette, scheme) in [
            ("light", GoatColorPalette.light, ColorScheme.light),
            ("dark", GoatColorPalette.dark, ColorScheme.dark),
        ] {
            for (name, snapshot, load) in screens {
                let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(snapshot: snapshot), identity: .preview)
                // The app's registrations, so controls show or hide the way they do in the app.
                GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
                if load { await workspace.refresh() }
                let file = directory.appendingPathComponent(name + "-" + themeName + ".png")
                try render(
                    Host(palette: palette, scheme: scheme) { BotsTabView(workspace: workspace) },
                    size: CGSize(width: 390, height: 844),
                    scheme: scheme,
                    to: file
                )
                written += 1
            }
        }
        XCTAssertEqual(written, screens.count * 2)
        #else
        _ = directory
        throw XCTSkip("Snapshot rendering needs UIKit")
        #endif
    }

    private func outputDirectory() throws -> URL {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let url = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    private struct Host<Content: View>: View {
        let palette: GoatColorPalette
        let scheme: ColorScheme
        @ViewBuilder let content: () -> Content
        var body: some View {
            content()
                .environment(\.goatPalette, palette)
                .environment(\.colorScheme, scheme)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
                .background(palette.screen.color)
        }
    }

    private func bot(_ id: String, name: String) -> BotRosterItem {
        BotRosterItem(
            id: id, name: name, roleSummary: "Helps with reviews", machineName: "Studio",
            activityState: .idle, needsYou: false, unreadCount: 0, activeThreadID: nil
        )
    }

    private func populated(_ palette: GoatColorPalette) -> some View {
        let bots = [bot("bot-main", name: "GOAT")] + (1...10).map { bot("b" + String($0), name: "Bot " + String($0)) }
        let sections = BotRosterSections.resolve(
            entries: BotRosterEntry.entries(from: bots), customPinnedIds: nil, showAll: false
        )
        return BotsRosterColumn(
            botsByID: Dictionary(uniqueKeysWithValues: bots.map { ($0.id, $0) }),
            sections: sections,
            onlyBot: false,
            showAll: false,
            onOpen: { _ in },
            onPin: { _ in },
            onUnpin: { _ in },
            onToggleMore: {}
        )
        .environment(\.goatPalette, palette)
    }

    private func onlyBot(_ palette: GoatColorPalette) -> some View {
        let bots = [bot("bot-main", name: "GOAT")]
        let sections = BotRosterSections.resolve(
            entries: BotRosterEntry.entries(from: bots), customPinnedIds: nil, showAll: false
        )
        return BotsRosterColumn(
            botsByID: ["bot-main": bots[0]],
            sections: sections,
            onlyBot: true,
            showAll: false,
            onOpen: { _ in },
            onPin: { _ in },
            onUnpin: { _ in },
            onToggleMore: {}
        )
        .environment(\.goatPalette, palette)
    }

    private func offlineStrip() -> BotsConnectionStrip {
        if case .roster(let strip?) = BotsBodyState.resolve(
            BotsBodyInput(phase: .loaded, hasSnapshot: true, machineCount: 1, onlineCount: 0)
        ) {
            return strip
        }
        fatalError("offline strip")
    }

    private func failedStrip() -> BotsConnectionStrip {
        if case .roster(let strip?) = BotsBodyState.resolve(
            BotsBodyInput(phase: .failed("Bots did not answer."), hasSnapshot: true, machineCount: 1, onlineCount: 0, activeMachineName: "Studio")
        ) {
            return strip
        }
        fatalError("failed strip")
    }

    private func card(_ strip: BotsConnectionStrip) -> some View {
        BotsConnectionCard(strip: strip, onRecover: {})
    }

    private func pending() -> some View {
        guard case .pending(let body) = BotsBodyState.resolve(BotsBodyInput(phase: .loading)) else {
            return BotsPendingSkeleton(bodyState: BotsPendingBody(
                facePlaceholders: 3, rowPlaceholders: 0, showsMorePlaceholder: false,
                syncingLine: BotsBodyState.syncingLine, recovery: nil
            ), showRecovery: false, onRecover: {})
        }
        return BotsPendingSkeleton(bodyState: body, showRecovery: false, onRecover: {})
    }

    private func newBot() -> some View {
        let model = NewBotSheetModel(
            openedOnMachineID: "studio",
            machineName: "Studio",
            onlineMachines: [
                .init(id: "studio", name: "Studio"),
                .init(id: "mini", name: "Mini"),
            ],
            takenNames: ["GOAT"],
            seed: "snapshot",
            moreOpen: true,
            canCreate: false
        )
        return NewBotSheet(model: model, onCancel: {}, onSubmit: {})
    }

    #if canImport(UIKit)
    private func render<V: View>(_ view: V, size: CGSize, scheme: ColorScheme, to url: URL) throws {
        let controller = UIHostingController(rootView: view)
        controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        controller.safeAreaRegions = []
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = controller.overrideUserInterfaceStyle
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        controller.view.setNeedsLayout()
        controller.view.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
        controller.view.layoutIfNeeded()
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        format.opaque = true
        let image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
            controller.view.layer.render(in: UIGraphicsGetCurrentContext()!)
        }
        let data = try XCTUnwrap(image.pngData())
        try data.write(to: url)
        window.isHidden = true
    }
    #endif
}
