import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Opt-in headless PR evidence for the workspace shell (`GOAT_SNAPSHOT_DIR=<dir>`, `TEST_RUNNER_GOAT_SNAPSHOT_DIR` on
/// an iOS Simulator run). Without the variable every case skips and nothing is written.
///
/// Account menu rows and the dock's composer pill appear only for registered screens; these renders register
/// stand-ins for every route the shell opens so every RN entry point shows. The stand-ins are never on screen.
@MainActor
final class S1ShellEvidenceRenderTests: XCTestCase {
    private func outputDirectory() throws -> URL {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let url = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    private func workspace(snapshot: WorkspaceSnapshot = TestGoatCoreClient.sampleSnapshot) async -> WorkspaceViewModel {
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { _ in })
        let suite = "S1ShellEvidenceRenderTests.\(UUID().uuidString)"
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let workspace = WorkspaceViewModel(
            client: TestGoatCoreClient(snapshot: snapshot), identity: .preview, navigator: navigator,
            fleetUI: FleetUIStore(defaults: UserDefaults(suiteName: suite)!)
        )
        await workspace.refresh()
        for item in AccountMenuItem.allCases {
            navigator.registry.register(item.routeName) { _ in EmptyView() }
        }
        for name: GoatRouteName in [.goatBot, .newTaskProject] {
            navigator.registry.register(name) { _ in EmptyView() }
        }
        return workspace
    }

    func testRenderShellEvidence() async throws {
        let directory = try outputDirectory()
        let phone = CGSize(width: 393, height: 852)
        let pad = CGSize(width: 1180, height: 820)
        var written: [String] = []

        for (scheme, slug) in [(ColorScheme.light, "light"), (.dark, "dark")] {
            let palette = GoatColorPalette.resolved(for: scheme)
            for tab in WorkspaceTab.allCases {
                let model = await workspace()
                model.selectedTab = tab
                try render(WorkspaceShellView(viewModel: model), palette: palette, scheme: scheme, size: phone,
                           to: directory.appendingPathComponent("s1_phone_\(tab.rawValue)_\(slug).png"))
                written.append("phone_\(tab.rawValue)")
            }

            let menu = await workspace()
            menu.selectedTab = .threads
            menu.presentAccountMenu()
            try render(WorkspaceShellView(viewModel: menu), palette: palette, scheme: scheme, size: phone,
                       to: directory.appendingPathComponent("s1_phone_account_menu_\(slug).png"))

            let sample = TestGoatCoreClient.sampleSnapshot
            let unselected = WorkspaceSnapshot(
                accountInitials: sample.accountInitials, activeMachine: nil, machines: sample.machines,
                bots: sample.bots, threads: sample.threads, inboxItems: sample.inboxItems,
                librarySections: sample.librarySections
            )
            let picker = await workspace(snapshot: unselected)
            picker.presentAccountMenu()
            picker.selectAccountMenuItem(.mediaStudio)
            try render(WorkspaceShellView(viewModel: picker), palette: palette, scheme: scheme, size: phone,
                       to: directory.appendingPathComponent("s1_phone_account_menu_media_machines_\(slug).png"))

            for slot in [WorkspaceSlot.tab(.bots), .tab(.threads), .tab(.inbox), .tab(.library), .settings] {
                let model = await workspace()
                model.navigator.usesColumns = true
                // The empty Settings detail shows only when the default page (Environments) has no screen.
                model.navigator.registry.unregister(.settingsEnvironments)
                switch slot {
                case .tab(let tab): model.navigator.selectTab(tab)
                case .settings: model.navigator.selectSettingsTab()
                }
                let name: String
                switch slot {
                case .tab(let tab): name = tab.rawValue
                case .settings: name = "settings"
                }
                try render(
                    WorkspacePadShell(viewModel: model, collapsed: false).environment(model.navigator),
                    palette: palette, scheme: scheme, size: pad,
                    to: directory.appendingPathComponent("s1_pad_\(name)_empty_detail_\(slug).png")
                )
            }

            let threadOpen = await workspace()
            threadOpen.navigator.usesColumns = true
            threadOpen.openThread(id: "thr-ios-scaffold", machineID: "mac-studio")
            try render(
                WorkspacePadShell(viewModel: threadOpen, collapsed: false).environment(threadOpen.navigator),
                palette: palette, scheme: scheme, size: pad,
                to: directory.appendingPathComponent("s1_pad_threads_thread_open_\(slug).png")
            )

            // The preview fleet: two online hosts and a relay on a degraded route, counted as online like RN.
            let relay = MachineSummary(id: "cc-linux-01", name: "cc-linux-01", transportLabel: "Pen Relay", status: .degraded,
                                       activeThreadCount: 1, routeKind: .penRelay, hostAddress: "relay.pen.goat.si", latencyMillis: 88)
            let degradedFleet = WorkspaceSnapshot(
                accountInitials: sample.accountInitials, activeMachine: relay, machines: sample.machines + [relay],
                bots: sample.bots, threads: sample.threads, inboxItems: sample.inboxItems,
                librarySections: sample.librarySections
            )
            for tab in [WorkspaceTab.bots, .threads] {
                let model = await workspace(snapshot: degradedFleet)
                model.selectedTab = tab
                try render(WorkspaceShellView(viewModel: model), palette: palette, scheme: scheme, size: phone,
                           to: directory.appendingPathComponent("s1_phone_\(tab.rawValue)_degraded_relay_\(slug).png"))
            }
            let degradedMenu = await workspace(snapshot: degradedFleet)
            degradedMenu.selectedTab = .threads
            degradedMenu.presentAccountMenu()
            try render(WorkspaceShellView(viewModel: degradedMenu), palette: palette, scheme: scheme, size: phone,
                       to: directory.appendingPathComponent("s1_phone_account_menu_degraded_relay_\(slug).png"))

            // Pass 7: a machine picked in Machines, then All machines: Media Studio lists machines again.
            let allMachines = await workspace()
            allMachines.fleetUI.recordPick("cc-linux-01", from: .threads)
            allMachines.fleetUI.recordPick(nil, from: .threads)
            allMachines.selectedTab = .threads
            allMachines.presentAccountMenu()
            allMachines.selectAccountMenuItem(.mediaStudio)
            try render(WorkspaceShellView(viewModel: allMachines), palette: palette, scheme: scheme, size: phone,
                       to: directory.appendingPathComponent("s1_phone_account_menu_media_after_all_machines_\(slug).png"))

            // Pass 7: Pair a machine in the Machines sheet on Bots opens Add Environment under the Settings tab.
            // The real Add Environment page; the Settings list stays a stand-in (its hub needs an app bundle).
            let pairing = await workspace()
            pairing.navigator.registry.register(.settings) { _ in EmptyView() }
            GoatAppDestinations.registerAddEnvironment(into: pairing.navigator.registry, workspace: pairing)
            pairing.selectedTab = .bots
            pairing.presentPairing()
            XCTAssertTrue(pairing.navigator.isSettingsOpen)
            try render(WorkspaceShellView(viewModel: pairing).environment(pairing.navigator),
                       palette: palette, scheme: scheme, size: phone,
                       to: directory.appendingPathComponent("s1_phone_bots_pair_machine_add_environment_\(slug).png"))
        }
        XCTAssertEqual(written.count, 8)
    }

    private func render<V: View>(_ view: V, palette: GoatColorPalette, scheme: ColorScheme, size: CGSize, to url: URL) throws {
        let root = view
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)
            .frame(width: size.width, height: size.height)
            .background(palette.screen.color)
        #if canImport(UIKit)
        let controller = UIHostingController(rootView: root)
        controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = controller.overrideUserInterfaceStyle
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        controller.view.layoutIfNeeded()
        // Let SwiftUI finish its first layout pass and the snapshot load before drawing.
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.6))
        controller.view.layoutIfNeeded()
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        format.opaque = true
        let image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
            // Hostless xctest has no render server for drawHierarchy; CALayer rendering draws the SwiftUI layers.
            controller.view.layer.render(in: UIGraphicsGetCurrentContext()!)
        }
        try XCTUnwrap(image.pngData()).write(to: url)
        window.isHidden = true
        #elseif canImport(AppKit)
        let hosting = NSHostingView(rootView: root)
        hosting.frame = CGRect(origin: .zero, size: size)
        hosting.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        let window = NSWindow(contentRect: hosting.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.appearance = hosting.appearance
        window.contentView = hosting
        hosting.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.6))
        let rep = try XCTUnwrap(hosting.bitmapImageRepForCachingDisplay(in: hosting.bounds))
        hosting.cacheDisplay(in: hosting.bounds, to: rep)
        try XCTUnwrap(rep.representation(using: .png, properties: [:])).write(to: url)
        #endif
    }
}
