import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// Opt-in screenshots of the Move to project sheet in both palettes; follows Build26ProjectsRoutinesMemorySnapshotTests.
@MainActor
final class ThreadProjectMoveSnapshotTests: XCTestCase {
    #if canImport(UIKit)
    private func write(_ name: String, locale: String, _ change: (inout ThreadSummary) -> Void = { _ in }) async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set TEST_RUNNER_GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let client = PreviewGoatCoreClient()
        let machine = try await client.loadWorkspaceSnapshot().machines[0]
        let projects = try await client.openFleetMachine(environmentId: machine.id)
        var thread = ThreadSummary(
            id: HostScopedThreadID.format(environmentID: machine.id, threadID: "thr-move"), title: "Sort the release notes", projectName: "",
            machineName: machine.name, previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: machine.id,
            projectID: ThreadProjectMove.targets(in: projects, query: "").first?.id ?? ""
        )
        change(&thread)
        for scheme in [ColorScheme.light, .dark] {
            let palette = GoatColorPalette.resolved(for: scheme)
            let size = CGSize(width: 402, height: 640)
            let sheet = ThreadProjectMoveSheet(thread: thread, client: client, onClose: {}, onMoved: {})
                .environment(\.goatPalette, palette).environment(\.locale, Locale(identifier: locale)).tint(palette.primary.color)
            let controller = UIHostingController(rootView: sheet)
            let window = UIWindow(frame: CGRect(origin: .zero, size: size))
            window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
            window.rootViewController = controller
            window.makeKeyAndVisible()
            controller.view.frame = window.bounds
            // discipline-allow: test-fixed-sleep the sheet loads its projects and settles before the picture
            try await Task.sleep(for: .milliseconds(900))
            controller.view.layoutIfNeeded()
            let format = UIGraphicsImageRendererFormat()
            format.scale = 2
            format.opaque = true
            let image = UIGraphicsImageRenderer(size: size, format: format).image { controller.view.layer.render(in: $0.cgContext) }
            try XCTUnwrap(image.pngData())
                .write(to: directory.appendingPathComponent("ios-move-to-project-\(name)-\(scheme == .dark ? "dark" : "light").png"))
            window.isHidden = true
        }
    }

    func testTheProjectsOfTheComputer() async throws { try await write("list", locale: "en") }
    func testTheProjectsInKorean() async throws { try await write("list-ko", locale: "ko") }
    func testARunningThreadSaysWhyItStays() async throws { try await write("running", locale: "en") { $0.isBusyOnHost = true } }
    #endif
}
