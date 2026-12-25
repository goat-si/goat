import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

@MainActor
final class S8cNewTaskDraftScreenTests: XCTestCase {
    private let directory = FileManager.default.temporaryDirectory
        .appendingPathComponent("s8c-draft-screen-\(UUID().uuidString)")

    override func setUpWithError() throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    // MARK: - Pure presentation helpers

    func testContextPlacementMatchesRNThreshold() {
        XCTAssertEqual(NewTaskDraftPresentation.compactViewportHeightThreshold, 380)
        XCTAssertEqual(NewTaskDraftPresentation.contextPlacement(viewportHeight: 379.9), .compact)
        XCTAssertEqual(NewTaskDraftPresentation.contextPlacement(viewportHeight: 300), .compact)
        XCTAssertEqual(NewTaskDraftPresentation.contextPlacement(viewportHeight: 380), .hero)
        XCTAssertEqual(NewTaskDraftPresentation.contextPlacement(viewportHeight: 740), .hero)
    }

    func testHeroPresentationForProjectAndScratchDrafts() {
        let projectHero = NewTaskDraftPresentation.hero(isScratch: false, projectTitle: "goat")
        XCTAssertFalse(projectHero.isScratch)
        XCTAssertEqual(projectHero.headline, "What should we build")
        XCTAssertEqual(projectHero.projectPrefix, "in")
        XCTAssertEqual(projectHero.projectButtonLabel, "goat")
        XCTAssertEqual(projectHero.projectSuffix, "?")
        XCTAssertEqual(projectHero.fullSummary, "What should we build in goat?")
        XCTAssertEqual(projectHero.projectAccessibilityLabel, "goat")
        XCTAssertEqual(projectHero.projectAccessibilityHint, "Opens the project picker")
        XCTAssertEqual(projectHero.compactProjectAccessibilityLabel, "Project: goat")

        let scratchHero = NewTaskDraftPresentation.hero(isScratch: true, projectTitle: "Ignored")
        XCTAssertTrue(scratchHero.isScratch)
        XCTAssertEqual(scratchHero.headline, "What should we work on?")
        XCTAssertNil(scratchHero.projectPrefix)
        XCTAssertEqual(scratchHero.projectButtonLabel, "No project")
        XCTAssertNil(scratchHero.projectSuffix)
        XCTAssertEqual(scratchHero.fullSummary, "What should we work on?")
        XCTAssertEqual(scratchHero.projectAccessibilityLabel, "No project")
        XCTAssertEqual(scratchHero.projectAccessibilityHint, "Opens the project picker")
        XCTAssertEqual(scratchHero.compactProjectAccessibilityLabel, "Project: No project")
    }

    func testTheDraftWithoutAProjectIsTranslated() {
        let korean = Locale(identifier: "ko")
        let hero = NewTaskDraftPresentation.hero(isScratch: true, projectTitle: nil, locale: korean)
        XCTAssertEqual(hero.headline, "무엇을 작업할까요?")
        XCTAssertEqual(hero.projectButtonLabel, "프로젝트 없음")
        for language in ["de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"] {
            let locale = Locale(identifier: language)
            let hero = NewTaskDraftPresentation.hero(isScratch: true, projectTitle: nil, locale: locale)
            let machine = NewTaskDraftPresentation.environmentControl(label: "Studio Mac", kind: .desktop, isConnected: true, locale: locale)
            XCTAssertNotEqual(hero.headline, "What should we work on?", language)
            XCTAssertNotEqual(hero.projectButtonLabel, "No project", language)
            XCTAssertNotEqual(machine.displayLabel, "on Studio Mac", language)
            XCTAssertTrue(machine.displayLabel.contains("Studio Mac"), language)
            XCTAssertNotEqual(TerminalL10n.string(.searchMachines, locale: locale), "Search machines", language)
        }
    }

    func testEnvironmentControlPresentationAndAccessibility() {
        let connected = NewTaskDraftPresentation.environmentControl(
            label: "mac-studio",
            kind: .desktop,
            isConnected: true
        )
        XCTAssertEqual(connected.machineLabel, "mac-studio")
        XCTAssertEqual(connected.displayLabel, "on mac-studio")
        XCTAssertEqual(connected.symbolName, "desktopcomputer")
        XCTAssertTrue(connected.isConnected)
        XCTAssertEqual(connected.accessibilityLabel, "Choose environment, mac-studio, connected")

        let offline = NewTaskDraftPresentation.environmentControl(
            label: "cc-linux-01",
            kind: .server,
            isConnected: false
        )
        XCTAssertEqual(offline.machineLabel, "cc-linux-01")
        XCTAssertEqual(offline.displayLabel, "on cc-linux-01")
        XCTAssertEqual(offline.symbolName, "server.rack")
        XCTAssertFalse(offline.isConnected)
        XCTAssertEqual(offline.accessibilityLabel, "Choose environment, cc-linux-01, offline")

        let fallback = NewTaskDraftPresentation.environmentControl(
            label: nil,
            kind: .laptop,
            isConnected: false
        )
        XCTAssertEqual(fallback.machineLabel, "Environment")
        XCTAssertEqual(fallback.displayLabel, "on Environment")
        XCTAssertEqual(fallback.accessibilityLabel, "Choose environment, Environment, offline")
    }

    func testWorkspaceModeLabelsIconsAndHints() {
        XCTAssertEqual(
            NewTaskDraftPresentation.workspaceLabel(mode: .local, worktreePath: nil),
            "Local"
        )
        XCTAssertFalse(
            NewTaskDraftPresentation.showsWorktreeBadge(mode: .local, worktreePath: nil)
        )
        XCTAssertEqual(
            NewTaskDraftPresentation.workspaceLabel(mode: .local, worktreePath: "/tmp/wt/feat"),
            "Worktree"
        )
        XCTAssertTrue(
            NewTaskDraftPresentation.showsWorktreeBadge(mode: .local, worktreePath: "/tmp/wt/feat")
        )
        XCTAssertEqual(
            NewTaskDraftPresentation.workspaceLabel(mode: .worktree, worktreePath: nil),
            "New worktree"
        )
        XCTAssertTrue(
            NewTaskDraftPresentation.showsWorktreeBadge(mode: .worktree, worktreePath: nil)
        )
        XCTAssertEqual(
            NewTaskDraftPresentation.workspaceToggleAccessibilityHint(mode: .local),
            "Switches to a new worktree"
        )
        XCTAssertEqual(
            NewTaskDraftPresentation.workspaceToggleAccessibilityHint(mode: .worktree),
            "Switches to Local"
        )
    }

    func testBranchLabelAndAccessibilityRules() {
        XCTAssertEqual(
            NewTaskDraftPresentation.branchLabel(
                branchName: "main",
                mode: .local,
                startFromOrigin: false,
                isLoadingBranches: true
            ),
            "Loading branches..."
        )
        XCTAssertEqual(
            NewTaskDraftPresentation.branchAccessibilityLabel(
                branchName: "main",
                mode: .local,
                startFromOrigin: false,
                isLoadingBranches: true
            ),
            "Loading branches..."
        )

        XCTAssertEqual(
            NewTaskDraftPresentation.branchLabel(
                branchName: nil,
                mode: .local,
                startFromOrigin: false,
                isLoadingBranches: false
            ),
            "Choose branch"
        )
        XCTAssertEqual(
            NewTaskDraftPresentation.branchAccessibilityLabel(
                branchName: nil,
                mode: .local,
                startFromOrigin: false,
                isLoadingBranches: false
            ),
            "Branch: Choose branch"
        )

        XCTAssertEqual(
            NewTaskDraftPresentation.branchLabel(
                branchName: "main",
                mode: .local,
                startFromOrigin: false,
                isLoadingBranches: false
            ),
            "main"
        )
        XCTAssertEqual(
            NewTaskDraftPresentation.branchAccessibilityLabel(
                branchName: "main",
                mode: .local,
                startFromOrigin: false,
                isLoadingBranches: false
            ),
            "Branch: main"
        )

        XCTAssertEqual(
            NewTaskDraftPresentation.branchLabel(
                branchName: "main",
                mode: .worktree,
                startFromOrigin: false,
                isLoadingBranches: false
            ),
            "From main"
        )
        XCTAssertEqual(
            NewTaskDraftPresentation.branchAccessibilityLabel(
                branchName: "main",
                mode: .worktree,
                startFromOrigin: false,
                isLoadingBranches: false
            ),
            "Base branch: From main"
        )

        XCTAssertEqual(
            NewTaskDraftPresentation.branchLabel(
                branchName: "main",
                mode: .worktree,
                startFromOrigin: true,
                isLoadingBranches: false
            ),
            "From main (remote)"
        )
        XCTAssertEqual(
            NewTaskDraftPresentation.branchAccessibilityLabel(
                branchName: "main",
                mode: .worktree,
                startFromOrigin: true,
                isLoadingBranches: false
            ),
            "Base branch: From main (remote)"
        )
    }

    func testNoModelCopySendAccessibilityAndDraftAttachmentMenu() {
        XCTAssertEqual(
            NewTaskDraftPresentation.noModelMessage(isConnected: true, hasCatalog: true, machineLabel: "mac-studio"),
            "Your draft is saved on this device. mac-studio has no model available. Install or sign in to a provider there to choose one."
        )
        XCTAssertEqual(
            NewTaskDraftPresentation.noModelMessage(isConnected: false, hasCatalog: true, machineLabel: "mac-studio"),
            "Your draft is saved on this device. Connect to an environment to choose its first model."
        )
        XCTAssertEqual(
            NewTaskDraftPresentation.noModelMessage(isConnected: true, hasCatalog: false, machineLabel: "mac-studio"),
            "Your draft is saved on this device. Connect to an environment to choose its first model."
        )

        XCTAssertEqual(NewTaskDraftPresentation.sendButtonAccessibilityLabel(sendBlockReason: nil), "Send")
        XCTAssertEqual(
            NewTaskDraftPresentation.sendButtonAccessibilityLabel(sendBlockReason: "Wait for the project clone to finish."),
            "Wait for the project clone to finish."
        )

        let menuItems = NewTaskDraftPresentation.draftAttachmentMenuItems()
        XCTAssertEqual(menuItems.map(\.action), [.photoLibrary, .takePhoto, .chooseFiles])
        XCTAssertEqual(menuItems.map(\.title), ["Photo Library", "Take Photo", "Choose Files"])
        XCTAssertFalse(menuItems.contains { $0.action == .mediaStudio || $0.action == .persistence })
    }

    func testAttachmentChipPresentationForUploadLifecycle() {
        let item = ComposerAttachmentItem(
            id: "a1",
            fileName: "report.png",
            mimeType: "image/png",
            sizeLabel: "12 KB",
            localURI: "file:///tmp/report.png"
        )

        let idle = NewTaskDraftPresentation.attachmentChip(
            NewTaskDraftAttachment(item: item, uploadState: .idle)
        )
        XCTAssertNil(idle.statusText)
        XCTAssertFalse(idle.isUploading)
        XCTAssertFalse(idle.isFailed)
        XCTAssertNil(idle.retryAccessibilityLabel)
        XCTAssertEqual(idle.removeAccessibilityLabel, "Remove report.png")

        let uploading = NewTaskDraftPresentation.attachmentChip(
            NewTaskDraftAttachment(item: item, uploadState: .uploading(progress: 0.459))
        )
        XCTAssertEqual(uploading.statusText, "45%")
        XCTAssertTrue(uploading.isUploading)
        XCTAssertFalse(uploading.isFailed)
        XCTAssertNil(uploading.retryAccessibilityLabel)

        let failed = NewTaskDraftPresentation.attachmentChip(
            NewTaskDraftAttachment(item: item, uploadState: .failed("Upload failed. Tap to retry."))
        )
        XCTAssertEqual(failed.statusText, "Retry")
        XCTAssertFalse(failed.isUploading)
        XCTAssertTrue(failed.isFailed)
        XCTAssertEqual(failed.retryAccessibilityLabel, "Retry upload")
        XCTAssertEqual(failed.retryAccessibilityHint, "Upload failed. Tap to retry.")
    }

    func testWorkspaceModeToggleAndSettingsScreensConstruct() async {
        let client = PreviewGoatCoreClient()
        let (vm, _, _) = await makeFixture(client: client, draftId: "toggle-draft")

        XCTAssertEqual(vm.workspace.mode, .local)
        XCTAssertFalse(vm.isScratchDraft)
        XCTAssertTrue(vm.canChooseWorkspace)

        vm.workspace = NewTaskWorkspaceSelection(
            mode: .local,
            branch: NewTaskBranchRef(name: "main", current: true, worktreePath: "/tmp/wt/main"),
            worktreePath: "/tmp/wt/main"
        )
        vm.toggleWorkspaceMode()
        XCTAssertEqual(vm.workspace.mode, .worktree)
        XCTAssertNil(vm.workspace.worktreePath)

        vm.toggleWorkspaceMode()
        XCTAssertEqual(vm.workspace.mode, .local)
        XCTAssertEqual(vm.workspace.worktreePath, "/tmp/wt/main")

        // Verify screens initialize with expected public API.
        _ = NewTaskDraftScreen(viewModel: vm) { _ in }
        _ = NewTaskThreadSettingsScreen(viewModel: vm)
        _ = NewTaskModelPickerScreen(viewModel: vm)
    }

    // MARK: - Opt-in Light/Dark snapshot evidence

    func testRenderDraftScreenEvidence() async throws {
        let outputDir = try snapshotOutputDirectory()
        let phone = CGSize(width: 393, height: 852)

        let projectVM = try await makeProjectDraftForRender()
        let scratchVM = try await makeScratchDraftForRender()
        let (fleetVM, cleanupFleet) = try await makeFleetDraftForRender()
        defer { cleanupFleet() }

        let cases: [(String, NewTaskDraftViewModel)] = [
            ("s8c_draft_project", projectVM),
            ("s8c_draft_scratch", scratchVM),
            ("s8c_draft_fleet_uploads", fleetVM),
        ]

        var writtenCount = 0
        for (scheme, slug) in [(ColorScheme.light, "light"), (.dark, "dark")] {
            let palette = GoatColorPalette.resolved(for: scheme)
            for (name, vm) in cases {
                let screen = NavigationStack {
                    NewTaskDraftScreen(viewModel: vm) { _ in }
                }
                try render(
                    screen,
                    palette: palette,
                    scheme: scheme,
                    size: phone,
                    to: outputDir.appendingPathComponent("\(name)_\(slug).png")
                )
                writtenCount += 1
            }
        }
        XCTAssertEqual(writtenCount, 6)
    }

    // MARK: - Fixtures & render helper

    private func makeStore() -> NewTaskDraftStore {
        NewTaskDraftStore(
            fileURL: directory.appendingPathComponent("drafts-\(UUID().uuidString)/drafts.json"),
            scheduler: { _, work in work() }
        )
    }

    private func makeFixture(
        client: PreviewGoatCoreClient,
        draftId: String,
        environmentId: String? = "mac-studio",
        projectId: String? = "proj-goat"
    ) async -> (NewTaskDraftViewModel, NewTaskFlowStore, PreviewGoatCoreClient) {
        let store = makeStore()
        store.update(draftId) {
            $0.environmentId = environmentId
            $0.projectId = projectId
        }
        let flow = NewTaskFlowStore(client: client, store: store)
        await flow.loadContext()
        let vm = NewTaskDraftViewModel(draftId: draftId, flow: flow, onOpenThread: { _ in })
        return (vm, flow, client)
    }

    private func makeProjectDraftForRender() async throws -> NewTaskDraftViewModel {
        let client = PreviewGoatCoreClient()
        var ctx = client.newTaskContext
        ctx.supportsAttachmentImport = true
        client.newTaskContext = ctx
        let (vm, _, _) = await makeFixture(
            client: client,
            draftId: "render-project",
            environmentId: "mac-studio",
            projectId: "proj-goat"
        )
        vm.workspace = NewTaskWorkspaceSelection(
            mode: .local,
            branch: NewTaskBranchRef(name: "main", current: true, isDefault: true)
        )
        return vm
    }

    private func makeScratchDraftForRender() async throws -> NewTaskDraftViewModel {
        let client = PreviewGoatCoreClient()
        var ctx = client.newTaskContext
        ctx.supportsAttachmentImport = true
        client.newTaskContext = ctx
        let (vm, _, _) = await makeFixture(
            client: client,
            draftId: "render-scratch",
            environmentId: "mac-studio",
            projectId: newTaskNoProjectStartLocationID
        )
        return vm
    }

    private func makeFleetDraftForRender() async throws -> (NewTaskDraftViewModel, @MainActor () -> Void) {
        let client = PreviewGoatCoreClient()
        var ctx = client.newTaskContext
        ctx.supportsAttachmentImport = true
        ctx.projects.append(
            NewTaskProjectOption(
                id: "proj-fleet",
                environmentId: "cc-linux-01",
                title: "fleet-app",
                workspaceRoot: "/srv/fleet-app",
                repositoryIdentity: "goat-si/fleet-app"
            )
        )
        client.newTaskContext = ctx

        let gate = RenderFleetUploadGate()
        client.fleetUploadHandler = { transportId, attachment, progress in
            try await gate.handle(transportId: transportId, attachment: attachment, progress: progress)
        }

        let (vm, _, _) = await makeFixture(
            client: client,
            draftId: "render-fleet",
            environmentId: "cc-linux-01",
            projectId: "proj-fleet"
        )
        vm.workspace = NewTaskWorkspaceSelection(
            mode: .worktree,
            branch: NewTaskBranchRef(name: "main", isDefault: true),
            startFromOrigin: true
        )
        vm.text = "Deploy the new telemetry patch"

        let uploadingFile = directory.appendingPathComponent("diagram.png")
        let failedFile = directory.appendingPathComponent("crash.log")
        try Data("png".utf8).write(to: uploadingFile)
        try Data("log".utf8).write(to: failedFile)

        vm.addAttachment(
            ComposerAttachmentItem(
                id: "att-uploading",
                fileName: "diagram.png",
                mimeType: "image/png",
                sizeLabel: "42 KB",
                localURI: uploadingFile.absoluteString
            )
        )
        vm.addAttachment(
            ComposerAttachmentItem(
                id: "att-failed",
                fileName: "crash.log",
                mimeType: "text/plain",
                sizeLabel: "8 KB",
                localURI: failedFile.absoluteString
            )
        )

        // Wait for both upload states before rendering.
        await waitUntilPolled("upload progress and failure") {
            let isUploading: Bool
            if case .uploading(let p) = vm.uploadState(for: "att-uploading"), p > 0 {
                isUploading = true
            } else {
                isUploading = false
            }
            let isFailed: Bool
            if case .failed = vm.uploadState(for: "att-failed") {
                isFailed = true
            } else {
                isFailed = false
            }
            return isUploading && isFailed
        }

        return (vm, { gate.cancelPending() })
    }

    private func snapshotOutputDirectory() throws -> URL {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let url = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    private func render<V: View>(
        _ view: V,
        palette: GoatColorPalette,
        scheme: ColorScheme,
        size: CGSize,
        to url: URL
    ) throws {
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
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.4))
        controller.view.layoutIfNeeded()
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        format.opaque = true
        let image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
            controller.view.layer.render(in: UIGraphicsGetCurrentContext()!)
        }
        try XCTUnwrap(image.pngData()).write(to: url)
        window.isHidden = true
        #elseif canImport(AppKit)
        let hosting = NSHostingView(rootView: root)
        hosting.frame = CGRect(origin: .zero, size: size)
        hosting.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        let window = NSWindow(
            contentRect: hosting.frame,
            styleMask: [.borderless],
            backing: .buffered,
            defer: false
        )
        window.appearance = hosting.appearance
        window.contentView = hosting
        hosting.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.4))
        let rep = try XCTUnwrap(hosting.bitmapImageRepForCachingDisplay(in: hosting.bounds))
        hosting.cacheDisplay(in: hosting.bounds, to: rep)
        try XCTUnwrap(rep.representation(using: .png, properties: [:])).write(to: url)
        #endif
    }
}

private final class RenderFleetUploadGate: @unchecked Sendable {
    private let lock = NSLock()
    private var pending: [CheckedContinuation<NewTaskUploadedAttachment, any Error>] = []

    func handle(
        transportId _: String,
        attachment: ComposerAttachmentItem,
        progress: @escaping @Sendable (Double) -> Void
    ) async throws -> NewTaskUploadedAttachment {
        if attachment.id == "att-failed" {
            throw NSError(
                domain: "S8cRenderTest",
                code: 1,
                userInfo: [NSLocalizedDescriptionKey: "Upload failed. Tap to retry."]
            )
        }
        progress(0.45)
        return try await withCheckedThrowingContinuation { continuation in
            lock.withLock { pending.append(continuation) }
        }
    }

    func cancelPending() {
        let items = lock.withLock { () -> [CheckedContinuation<NewTaskUploadedAttachment, any Error>] in
            defer { pending.removeAll() }
            return pending
        }
        for continuation in items {
            continuation.resume(throwing: CancellationError())
        }
    }
}
