import Foundation
import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Opt-in headless Light and Dark evidence renders of the Threads tab showing one Unsent row in each state
/// (Draft with default-branch fallback, Sends on reconnect, Upload failed with Retry, Not sent, plus a hidden
/// sending-now creation) alongside Priority and active Threads (`GOAT_SNAPSHOT_DIR`).
@MainActor
final class S8ThreadsPendingSnapshotTests: XCTestCase {
    private let directory = FileManager.default.temporaryDirectory
        .appendingPathComponent("s8-pending-snap-\(UUID().uuidString)")

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    private func outputDirectory() throws -> URL {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write s8-prB1 Threads pending evidence PNGs")
        }
        let url = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    func testWriteThreadsPendingStatesSnapshots() async throws {
        let outDir = try outputDirectory()
        let size = CGSize(width: 390, height: 844)

        let machines = [
            MachineSummary(id: "mac-studio", name: "mac-studio", transportLabel: "Direct LAN", status: .online, activeThreadCount: 2),
            MachineSummary(id: "macbookpro2", name: "macbookpro2", transportLabel: "Tailscale", status: .online, activeThreadCount: 1),
            MachineSummary(id: "cc-linux-01", name: "cc-linux-01", transportLabel: "Pen Relay", status: .offline, activeThreadCount: 0),
        ]
        let priorityThread = ThreadSummary(
            id: "thr-priority-1", title: "Keychain Cutover Contract", projectName: "goat",
            machineName: "mac-studio", previewText: "", runState: .needsApproval, unreadCount: 1,
            isPinned: false, machineID: "mac-studio", status: .approval,
            projectID: "proj-goat", projectTitle: "goat", projectWorkspaceRoot: "/Users/jun/Developer/goat",
            updatedAt: Date().addingTimeInterval(-300)
        )
        let activeThread = ThreadSummary(
            id: "thr-active-1", title: "Markdown Diff Renderer Benchmarks", projectName: "goat",
            machineName: "mac-studio", previewText: "", runState: .idle, unreadCount: 0,
            isPinned: false, machineID: "mac-studio", status: .ready,
            projectID: "proj-goat", projectTitle: "goat", projectWorkspaceRoot: "/Users/jun/Developer/goat",
            updatedAt: Date().addingTimeInterval(-3_600)
        )
        let snapshot = WorkspaceSnapshot(
            accountInitials: "J", activeMachine: machines[0], machines: machines, bots: [],
            threads: [priorityThread, activeThread], inboxItems: [], librarySections: []
        )
        let client = PreviewGoatCoreClient(snapshot: snapshot, page2Threads: [], messagesByThreadID: [:])
        var context = client.newTaskContext
        context.projects.append(
            NewTaskProjectOption(
                id: "proj-goat-linux", environmentId: "cc-linux-01", title: "goat",
                workspaceRoot: "/srv/goat", repositoryIdentity: "goat-si/goat"
            )
        )
        client.newTaskContext = context

        let suite = "s8-pending-snap-\(UUID().uuidString)"
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let defaults = UserDefaults(suiteName: suite)!

        let navigator = GoatNavigator(registry: GoatDestinationRegistry())
        let workspace = WorkspaceViewModel(client: client, identity: .preview, navigator: navigator, fleetUI: FleetUIStore(defaults: defaults))
        await workspace.refresh()

        let clock = LockedClock(Date(timeIntervalSince1970: 1_700_000_000))
        let store = NewTaskDraftStore(
            fileURL: directory.appendingPathComponent("drafts.json"),
            scheduler: { _, work in work() },
            now: { clock.current }
        )
        let baseDate = Date(timeIntervalSince1970: 1_700_000_000)

        // 5. Native-only unresolved submission ("Not sent") - oldest pending
        clock.current = baseDate.addingTimeInterval(100)
        store.update("d-not-sent") {
            $0.environmentId = "mac-studio"
            $0.projectId = "proj-goat"
            $0.text = "Unconfirmed submission recovery"
            $0.workspace = NewTaskWorkspaceSelection(mode: .local, branch: NewTaskBranchRef(name: "main"))
        }
        _ = try store.beginSubmission("d-not-sent", threadId: "thr-ns", commandId: "cmd-ns", messageId: "msg-ns", createdAt: baseDate)
        // 4. Upload failed ("Upload failed" with Retry button)
        clock.current = baseDate.addingTimeInterval(200)
        store.update("d-upload-failed") {
            $0.environmentId = "macbookpro2"
            $0.projectId = "proj-goat-mbp"
            $0.text = "Attach simulator capture to review"
            $0.workspace = NewTaskWorkspaceSelection(mode: .local, branch: NewTaskBranchRef(name: "fix/upload"))
        }
        _ = try store.beginSubmission("d-upload-failed", threadId: "thr-uf", commandId: "cmd-uf", messageId: "msg-uf", createdAt: baseDate)
        // 3. Queued waiting for reconnect ("Sends on reconnect") - newest pending
        clock.current = baseDate.addingTimeInterval(300)
        store.update("d-queued") {
            $0.environmentId = "cc-linux-01"
            $0.projectId = "proj-goat-linux"
            $0.text = "Run nightly Linux benchmark"
            $0.workspace = NewTaskWorkspaceSelection(mode: .local, branch: NewTaskBranchRef(name: "goat2"))
        }
        _ = try store.beginSubmission("d-queued", threadId: "thr-q", commandId: "cmd-q", messageId: "msg-q", createdAt: baseDate)
        // 2. Sending now (must stay hidden)
        clock.current = baseDate.addingTimeInterval(350)
        store.update("d-sending") {
            $0.environmentId = "mac-studio"
            $0.projectId = "proj-goat"
            $0.text = "Hidden sending creation"
        }
        _ = try store.beginSubmission("d-sending", threadId: "thr-send", commandId: "cmd-send", messageId: "msg-send", createdAt: baseDate)
        // 1. Draft (no stored branch -> resolves default branch "main" via loadMissingBranches)
        clock.current = baseDate.addingTimeInterval(400)
        store.update("d-draft") {
            $0.environmentId = "mac-studio"
            $0.projectId = "proj-goat"
            $0.text = "Polish pending row chrome"
            $0.workspace = NewTaskWorkspaceSelection(mode: .worktree, branch: nil)
        }

        let flow = NewTaskDestinations.register(
            into: navigator.registry, workspace: workspace, store: store,
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            listPreferences: { ThreadListPreferencesStore(defaults: defaults) }
        )
        await flow.loadContext()

        let pendingList = try XCTUnwrap(workspace.pendingNewTaskDrafts)
        pendingList.setSubmissionState(.sendingNow, forDraftId: "d-sending")
        pendingList.setSubmissionState(
            .outboxCommitted(
                threadRef: GoatThreadRef(environmentId: "cc-linux-01", threadId: "thr-q"),
                outboxEntryID: NewTaskPendingDrafts.outboxEntryID(forMessageId: "msg-q"),
                environmentConnected: false,
                canOperate: false,
                outboxStatus: .queued
            ),
            forDraftId: "d-queued"
        )
        pendingList.setSubmissionState(
            .outboxCommitted(
                threadRef: GoatThreadRef(environmentId: "macbookpro2", threadId: "thr-uf"),
                outboxEntryID: NewTaskPendingDrafts.outboxEntryID(forMessageId: "msg-uf"),
                environmentConnected: true,
                canOperate: true,
                outboxStatus: .failed("Attachment upload failed"),
                waitReason: .uploadRetryExhausted
            ),
            forDraftId: "d-upload-failed"
        )
        pendingList.setSubmissionState(.unresolved, forDraftId: "d-not-sent")
        await pendingList.loadMissingBranches()

        XCTAssertEqual(pendingList.drafts.map(\.statusLabel), ["Draft", "Sends on reconnect", "Upload failed", "Not sent"])
        XCTAssertFalse(pendingList.drafts.contains { $0.draftId == "d-sending" })

        let vm = ThreadsViewModel(
            preferences: ThreadListPreferencesStore(defaults: defaults),
            tabFilter: ThreadsTabFilterStore(),
            effects: ThreadsPlatformEffects(copy: { _ in }, lightImpact: {})
        )
        vm.fleetUI = workspace.fleetUI
        await ThreadListFixtures.loadHostPage(vm, client)
        await vm.loadLifecycle(threads: vm.listedThreads(snapshot: workspace.snapshot), client: client)

        let destinations = ThreadsTabDestinations(
            newThread: {}, newTerminal: {}, openTerminal: { _ in },
            openMachines: {}, addConnection: {}, canOpenRoute: { _ in true }
        )

        for (themeName, palette, scheme) in [
            ("light", GoatColorPalette.light, ColorScheme.light),
            ("dark", GoatColorPalette.dark, ColorScheme.dark),
        ] {
            let view = ThreadsTabView(workspace: workspace, destinations: destinations, viewModel: vm)
                .environment(\.goatPalette, palette)
                .environment(\.colorScheme, scheme)
            let file = outDir.appendingPathComponent("s8-prB1-threads-pending-\(themeName)@2x.png")
            try render(view, size: size, scheme: scheme, to: file)
            XCTAssertTrue(FileManager.default.fileExists(atPath: file.path))
        }
    }

    private func render<V: View>(_ view: V, size: CGSize, scheme: ColorScheme, to url: URL) throws {
        #if canImport(UIKit)
        let controller = UIHostingController(rootView: view)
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
        let image = UIGraphicsImageRenderer(size: size, format: format).image { ctx in
            controller.view.layer.render(in: ctx.cgContext)
        }
        try XCTUnwrap(image.pngData()).write(to: url)
        window.isHidden = true
        #elseif canImport(AppKit)
        _ = NSApplication.shared
        let hosting = NSHostingView(rootView: view)
        hosting.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        hosting.frame = NSRect(origin: .zero, size: size)
        let window = NSWindow(
            contentRect: NSRect(origin: .zero, size: size),
            styleMask: [.borderless],
            backing: .buffered,
            defer: false
        )
        window.appearance = hosting.appearance
        window.contentView = hosting
        hosting.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.4))
        hosting.layoutSubtreeIfNeeded()
        let rep = try XCTUnwrap(
            NSBitmapImageRep(
                bitmapDataPlanes: nil,
                pixelsWide: Int(size.width * 2),
                pixelsHigh: Int(size.height * 2),
                bitsPerSample: 8,
                samplesPerPixel: 4,
                hasAlpha: true,
                isPlanar: false,
                colorSpaceName: .deviceRGB,
                bytesPerRow: 0,
                bitsPerPixel: 0
            )
        )
        rep.size = size
        hosting.cacheDisplay(in: hosting.bounds, to: rep)
        let cgImage = try XCTUnwrap(rep.cgImage)
        let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
        CGImageDestinationAddImage(destination, cgImage, nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        window.orderOut(nil)
        #else
        let renderer = ImageRenderer(content: view.frame(width: size.width, height: size.height))
        renderer.scale = 2
        let cgImage = try XCTUnwrap(renderer.cgImage)
        let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
        CGImageDestinationAddImage(destination, cgImage, nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        #endif
    }
}

private final class LockedClock: @unchecked Sendable {
    private let lock = NSLock()
    private var value: Date

    init(_ initial: Date) { self.value = initial }

    var current: Date {
        get { lock.withLock { value } }
        set { lock.withLock { value = newValue } }
    }
}
