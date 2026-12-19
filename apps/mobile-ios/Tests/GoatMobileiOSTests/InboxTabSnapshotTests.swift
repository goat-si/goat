import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

/// Opt-in headless Inbox PNGs. Skips unless `GOAT_SNAPSHOT_DIR` is set, matching ComposerPickerSnapshotTests.
@MainActor
final class InboxTabSnapshotTests: XCTestCase {
    func testWriteInboxLightAndDarkSnapshots() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)

        #if canImport(UIKit)
        let populated = PreviewGoatCoreFixtures.sampleSnapshot
        let empty = WorkspaceSnapshot(
            accountInitials: populated.accountInitials,
            activeMachine: populated.activeMachine,
            machines: populated.machines,
            bots: populated.bots,
            threads: populated.threads,
            inboxItems: [],
            librarySections: populated.librarySections,
            hasMoreThreads: populated.hasMoreThreads,
            nextThreadsCursor: populated.nextThreadsCursor
        )
        let shots: [(String, WorkspaceSnapshot, (InboxViewModel) -> Void)] = [
            ("grouped", populated, { _ in }),
            ("expanded-approval", populated, { $0.expandedItemID = "dec-1" }),
            ("expanded-question", populated, { $0.expandedItemID = "dec-ask-2" }),
            ("expanded-decision", populated, { $0.expandedItemID = "dec-decision-3" }),
            ("expanded-handoff", populated, { $0.expandedItemID = "dec-handoff-4" }),
            ("expanded-secret", populated, { $0.expandedItemID = "dec-secret-5" }),
            ("undo", populated, { model in
                guard let item = populated.inboxItems.first(where: { $0.id == "dec-1" }) else { return }
                model.stageApproval(
                    item: item,
                    action: .approve,
                    queue: populated.inboxItems,
                    client: PreviewGoatCoreClient(snapshot: populated)
                )
            }),
            ("focus", populated, { $0.viewMode = .focus }),
            ("empty", empty, { _ in }),
        ]
        var written: [String] = []
        for (theme, palette, scheme) in [
            ("light", GoatColorPalette.light, ColorScheme.light),
            ("dark", GoatColorPalette.dark, ColorScheme.dark),
        ] {
            for (name, snapshot, configure) in shots {
                let client = PreviewGoatCoreClient(snapshot: snapshot)
                let workspace = WorkspaceViewModel(client: client, identity: .preview)
                // The app's registrations, so the clock shows the way it does in the app.
                GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
                await workspace.refresh()
                let model = InboxViewModel(scheduler: ManualInboxUndoScheduler())
                configure(model)
                let view = InboxTabView(workspace: workspace, viewModel: model)
                    .environment(\.goatPalette, palette)
                    .environment(\.colorScheme, scheme)
                    .frame(width: 390, height: 844)
                let file = directory.appendingPathComponent("inbox-\(name)-\(theme).png")
                try render(view, size: CGSize(width: 390, height: 844), scheme: scheme, to: file)
                written.append(file.lastPathComponent)
            }
        }
        XCTAssertEqual(written.count, shots.count * 2)

        // The Decision inbox route the clock pushes: the loaded preview history, and a workspace whose load failed.
        for (theme, palette, scheme) in [
            ("light", GoatColorPalette.light, ColorScheme.light),
            ("dark", GoatColorPalette.dark, ColorScheme.dark),
        ] {
            let loaded = WorkspaceViewModel(client: PreviewGoatCoreClient(snapshot: populated), identity: .preview)
            await loaded.refresh()
            let history = DecisionHistoryViewModel(service: DecisionInboxRouteScreen.service(for: loaded))
            await history.load()
            let failed = WorkspaceViewModel(client: UnconfiguredGoatCoreClient(), identity: .preview)
            await failed.refresh()
            guard case .failed = failed.loadState else { return XCTFail("The unattached client must fail the workspace load") }
            for (name, workspace, model) in [
                ("decision-inbox", loaded, history),
                ("decision-inbox-failed", failed, DecisionHistoryViewModel(service: DecisionInboxRouteScreen.service(for: failed))),
            ] {
                // No NavigationStack: in the app the shell's navigation bar draws the title.
                let view = DecisionInboxRouteScreen(workspace: workspace, viewModel: model)
                    .environment(\.goatPalette, palette)
                    .environment(\.colorScheme, scheme)
                    .frame(width: 390, height: 844)
                let file = directory.appendingPathComponent("inbox-\(name)-\(theme).png")
                try render(view, size: CGSize(width: 390, height: 844), scheme: scheme, to: file)
            }
            // The Decisions route (RN DecisionsRouteScreen): the queue on the preview workspace, and the not-attached
            // notice on the app's default client.
            for (name, workspace) in [("decisions", loaded), ("decisions-unattached", failed)] {
                let view = DecisionsRouteScreen(workspace: workspace)
                    .environment(\.goatPalette, palette)
                    .environment(\.colorScheme, scheme)
                    .frame(width: 390, height: 844)
                try render(view, size: CGSize(width: 390, height: 844), scheme: scheme,
                           to: directory.appendingPathComponent("inbox-\(name)-\(theme).png"))
            }
        }
        #else
        _ = directory
        throw XCTSkip("Snapshot rendering needs UIKit")
        #endif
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
