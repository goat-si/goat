import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// Opt-in Light & Dark headless renders of `NewTerminalSheetView` across its key states.
/// Set `TEST_RUNNER_GOAT_SNAPSHOT_DIR` (or `GOAT_SNAPSHOT_DIR`) to emit PNGs.
@MainActor
final class NewTerminalSheetSnapshotTests: XCTestCase {
    func testWriteNewTerminalSheetSnapshots() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to render NewTerminalSheet snapshots")
        }
        #if canImport(UIKit)
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)

        let states: [(String, NewTerminalSheetViewModel)] = [
            ("ready-single", makeSingleMachineReadyVM()),
            ("many-machines", makeManyMachinesVM()),
            ("machine-notice", makeOfflineHubNoticeVM()),
            ("empty-unpaired", makeUnpairedVM()),
            ("unattached", await makeUnattachedVM()),
        ]

        let devices: [(String, CGSize)] = [
            ("iphone", CGSize(width: 393, height: 852)),
            ("ipad", CGSize(width: 820, height: 1180)),
        ]
        let themes: [(String, GoatColorPalette, ColorScheme)] = [
            ("light", .light, .light),
            ("dark", .dark, .dark),
        ]

        for (stateName, vm) in states {
            let targetDevices = stateName == "many-machines" ? devices : [devices[0]]
            for (deviceName, size) in targetDevices {
                for (themeName, palette, scheme) in themes {
                    let view = NewTerminalSheetView(viewModel: vm)
                        .environment(\.goatPalette, palette)
                        .environment(\.colorScheme, scheme)
                    let controller = UIHostingController(rootView: view)
                    controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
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
                    let image = UIGraphicsImageRenderer(size: size, format: format).image { context in
                        controller.view.layer.render(in: context.cgContext)
                    }
                    let fileName = "s6t-new-terminal-\(stateName)-\(deviceName)-\(themeName)-headless@2x.png"
                    try XCTUnwrap(image.pngData()).write(to: directory.appendingPathComponent(fileName))
                    window.isHidden = true
                }
            }
        }
        #else
        _ = path
        throw XCTSkip("Snapshot rendering needs UIKit")
        #endif
    }

    private func makeIsolatedLastMachineStore() -> LastExecutionMachineStore {
        let suite = "goat.s6t.snapshot.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defaults.removePersistentDomain(forName: suite)
        return LastExecutionMachineStore(defaults: defaults)
    }

    private func makeSingleMachineReadyVM() -> NewTerminalSheetViewModel {
        let client = PreviewGoatCoreClient()
        let vm = NewTerminalSheetViewModel(client: client, folderMemory: TerminalLauncherFolderMemory(), lastMachineStore: makeIsolatedLastMachineStore())
        let studio = TerminalLauncherMachineInfo(id: "mac-studio", nodeId: "mac-studio", label: "Mac Studio", isAwake: true)
        vm.applySnapshotForTesting(TerminalLauncherSnapshot(
            machines: [studio],
            threads: [
                TerminalLauncherThreadInfo(threadId: "t1", environmentId: "mac-studio", worktreePath: "/Users/jun/Developer/goat", updatedAtMs: 3_000),
                TerminalLauncherThreadInfo(threadId: "t2", environmentId: "mac-studio", worktreePath: "/Users/jun/Developer/goat/apps/mobile-ios", updatedAtMs: 2_000),
                TerminalLauncherThreadInfo(threadId: "t3", environmentId: "mac-studio", worktreePath: "/Users/jun/Developer/kache", updatedAtMs: 1_000),
            ],
            executionConfig: TerminalLauncherExecutionConfig(primaryEnvironmentId: "mac-studio", localNodeId: "mac-studio", localName: "Mac Studio")
        ))
        return vm
    }

    private func makeManyMachinesVM() -> NewTerminalSheetViewModel {
        let client = PreviewGoatCoreClient()
        let vm = NewTerminalSheetViewModel(client: client, folderMemory: TerminalLauncherFolderMemory(), lastMachineStore: makeIsolatedLastMachineStore())
        let machines = [
            TerminalLauncherMachineInfo(id: "mac-studio", nodeId: "mac-studio", label: "Mac Studio", isAwake: true),
            TerminalLauncherMachineInfo(id: "mbp-16", nodeId: "mbp-16", label: "MacBook Pro", isAwake: true),
            TerminalLauncherMachineInfo(id: "goat2-fleet-remote:mac-studio:cc-05", label: "cc-05", isAwake: true),
            TerminalLauncherMachineInfo(id: "goat2-fleet-remote:mac-studio:cc-09", label: "cc-09", isAwake: true),
            TerminalLauncherMachineInfo(id: "linux-box", nodeId: "linux-box", label: "Linux Build Box", isAwake: false),
            TerminalLauncherMachineInfo(id: "locked-mac", nodeId: "locked-mac", label: "Ops Mini", isAwake: true, canOperateTerminal: false),
        ]
        let threads = [
            TerminalLauncherThreadInfo(threadId: "t1", environmentId: "mac-studio", worktreePath: "/Users/jun/Developer/goat", updatedAtMs: 4_000),
            TerminalLauncherThreadInfo(threadId: "t2", environmentId: "mbp-16", worktreePath: "/Users/jun/Projects/notes", updatedAtMs: 3_000),
            TerminalLauncherThreadInfo(threadId: "goat2-remote:cc-05:t3", environmentId: "mac-studio", remoteMachineNodeId: "cc-05", worktreePath: "/srv/relay", updatedAtMs: 2_000),
        ]
        vm.applySnapshotForTesting(TerminalLauncherSnapshot(
            machines: machines,
            threads: threads,
            executionConfig: TerminalLauncherExecutionConfig(primaryEnvironmentId: "mac-studio", localNodeId: "mac-studio", localName: "Mac Studio")
        ))
        return vm
    }

    private func makeOfflineHubNoticeVM() -> NewTerminalSheetViewModel {
        let client = PreviewGoatCoreClient()
        let vm = NewTerminalSheetViewModel(client: client, folderMemory: TerminalLauncherFolderMemory(), lastMachineStore: makeIsolatedLastMachineStore())
        let machines = [
            TerminalLauncherMachineInfo(id: "mac-studio", nodeId: "mac-studio", label: "Mac Studio", isAwake: true),
            TerminalLauncherMachineInfo(id: "lab-hub", nodeId: "lab-hub", label: "Lab Hub", isAwake: false),
        ]
        vm.applySnapshotForTesting(TerminalLauncherSnapshot(
            machines: machines,
            threads: [TerminalLauncherThreadInfo(threadId: "t1", environmentId: "mac-studio", worktreePath: "/Users/jun/Developer/goat", updatedAtMs: 1_000)],
            executionConfig: TerminalLauncherExecutionConfig(
                primaryEnvironmentId: "mac-studio",
                localNodeId: "mac-studio",
                localName: "Mac Studio",
                hubNodeId: "lab-hub",
                fleetKnown: true,
                defaultExecutionMachineSetting: "hub",
                settingsKnown: true,
                settingsReadFailed: false
            )
        ))
        return vm
    }

    private func makeUnpairedVM() -> NewTerminalSheetViewModel {
        let client = PreviewGoatCoreClient()
        let vm = NewTerminalSheetViewModel(client: client, folderMemory: TerminalLauncherFolderMemory(), lastMachineStore: makeIsolatedLastMachineStore())
        vm.applySnapshotForTesting(TerminalLauncherSnapshot(
            machines: [],
            threads: [],
            executionConfig: TerminalLauncherExecutionConfig(primaryEnvironmentId: nil)
        ))
        return vm
    }

    private func makeUnattachedVM() async -> NewTerminalSheetViewModel {
        let vm = NewTerminalSheetViewModel(client: UnconfiguredGoatCoreClient(), folderMemory: TerminalLauncherFolderMemory())
        await vm.load()
        return vm
    }
}
