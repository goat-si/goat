import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// Headless Light & Dark PNG snapshot harness for Settings > Scheduled tasks CRUD list, GOAT 2 editor,
/// read-only signed webhook, and once-only signing-secret sheet (runs when `GOAT_SNAPSHOT_DIR` is set).
@MainActor
final class SettingsScheduledTaskCrudSnapshotTests: XCTestCase {
    func testWriteScheduledTasksCrudSnapshots() async throws {
        #if canImport(UIKit)
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)

        let client = PreviewGoatCoreClient()
        let target = SettingsScheduledTasksTarget(id: "preview", label: "Mac Studio")
        let crudWritable = SettingsScheduledTasksModel(client: client, targets: [target], hasAvailableTargets: true)
        await crudWritable.refresh(target)

        let loaded = try await client.loadScheduledTasks(environmentID: "preview")
        let crudReadOnly = SettingsScheduledTasksModel(
            targets: [target],
            hasAvailableTargets: true,
            load: { _ in
                GoatScheduledTasksResult(
                    tasks: loaded.tasks,
                    projects: loaded.projects,
                    timeZone: loaded.timeZone,
                    canToggle: true,
                    canRunNow: true,
                    mobileRoutineCrud: true,
                    canWrite: false
                )
            },
            setEnabled: { _, _, _ in },
            runNow: { _, _ in }
        )
        await crudReadOnly.refresh(target)

        let env = SettingsScheduledTaskEditorEnvironment(
            id: "preview",
            label: "Mac Studio",
            projects: loaded.projects,
            timeZone: loaded.timeZone
        )
        let createEditor = SettingsScheduledTaskEditorModel(
            session: SettingsScheduledTaskEditorSession(
                environmentID: "preview",
                environmentLabel: "Mac Studio",
                task: nil,
                projects: loaded.projects,
                timeZone: loaded.timeZone,
                mobileRoutineCrud: true,
                canWrite: true,
                availableEnvironments: [env]
            ),
            client: client
        )
        let editEditor = SettingsScheduledTaskEditorModel(
            session: SettingsScheduledTaskEditorSession(
                environmentID: "preview",
                environmentLabel: "Mac Studio",
                task: loaded.tasks.first(where: { $0.id == "daily" }),
                projects: loaded.projects,
                timeZone: loaded.timeZone,
                mobileRoutineCrud: true,
                canWrite: true,
                availableEnvironments: [env]
            ),
            client: client
        )
        let webhookEditor = SettingsScheduledTaskEditorModel(
            session: SettingsScheduledTaskEditorSession(
                environmentID: "preview",
                environmentLabel: "Mac Studio",
                task: loaded.tasks.first(where: { $0.id == "hook" }),
                projects: loaded.projects,
                timeZone: loaded.timeZone,
                mobileRoutineCrud: true,
                canWrite: true,
                availableEnvironments: [env]
            ),
            client: client
        )

        let cases: [(String, AnyView)] = [
            ("scheduled-tasks-crud-list", AnyView(NavigationStack { SettingsScheduledTasksPage(model: crudWritable) })),
            ("scheduled-tasks-crud-readonly", AnyView(NavigationStack { SettingsScheduledTasksPage(model: crudReadOnly) })),
            ("scheduled-tasks-editor-create", AnyView(NavigationStack { SettingsScheduledTaskEditorPage(model: createEditor) })),
            ("scheduled-tasks-editor-edit", AnyView(NavigationStack { SettingsScheduledTaskEditorPage(model: editEditor) })),
            ("scheduled-tasks-editor-webhook", AnyView(NavigationStack { SettingsScheduledTaskEditorPage(model: webhookEditor) })),
            ("scheduled-tasks-webhook-secret-once", AnyView(WebhookSecretOnceSheet(secret: "whsec_snapshot_preview_only", onCopy: {}, onClose: {}))),
        ]

        for (name, root) in cases {
            for scheme in [ColorScheme.light, .dark] {
                // The app tints its root with the palette's focus color (GoatAppRootView), so toolbar items render as in the app.
                let palette = GoatColorPalette.resolved(for: scheme)
                let view = root.environment(\.goatPalette, palette).tint(palette.focus.color)
                let controller = UIHostingController(rootView: view)
                controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
                let size = CGSize(width: 402, height: 1000)
                let window = UIWindow(frame: CGRect(origin: .zero, size: size))
                window.rootViewController = controller
                window.makeKeyAndVisible()
                controller.view.frame = window.bounds
                controller.view.layoutIfNeeded()
                // discipline-allow: test-fixed-sleep layout settles before a headless render; no child process or deadline
                try? await Task.sleep(for: .milliseconds(600))
                let format = UIGraphicsImageRendererFormat()
                format.scale = 2
                let image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
                    controller.view.layer.render(in: UIGraphicsGetCurrentContext()!)
                }
                let suffix = scheme == .dark ? "dark" : "light"
                try XCTUnwrap(image.pngData()).write(to: directory.appendingPathComponent("\(name)-\(suffix).png"))
                window.isHidden = true
            }
        }
        #else
        throw XCTSkip("Snapshot rendering needs UIKit")
        #endif
    }
}
