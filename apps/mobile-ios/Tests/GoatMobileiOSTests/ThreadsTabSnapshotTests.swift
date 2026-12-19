import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#endif

/// Opt-in headless PNGs of the Threads tab for PR evidence (`TEST_RUNNER_GOAT_SNAPSHOT_DIR=<dir>` on an iOS
/// Simulator run). States a person reaches by gesture (search open, Terminals on, swipe revealed, long-press menu)
/// are built from injected state. Without the variable the case skips and nothing is written.
@MainActor
final class ThreadsTabSnapshotTests: XCTestCase {
    private func outputDirectory() throws -> URL {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set TEST_RUNNER_GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let url = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    private func viewModel(expanded: Bool) -> ThreadsViewModel {
        let suite = "threads-snapshot-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defaults.removePersistentDomain(forName: suite)
        let vm = ThreadsViewModel(preferences: ThreadListPreferencesStore(defaults: defaults), tabFilter: ThreadsTabFilterStore(),
                                  effects: ThreadsPlatformEffects(copy: { _ in }, lightImpact: {}))
        if expanded { for shelf in ThreadListShelf.allCases { vm.toggleShelf(shelf) } }
        return vm
    }

    private func loadedWorkspace(_ client: PreviewGoatCoreClient, vm: ThreadsViewModel) async -> WorkspaceViewModel {
        let workspace = isolatedWorkspace(client)
        await workspace.refresh()
        await ThreadListFixtures.loadHostPage(vm, client)
        await vm.loadLifecycle(threads: vm.listedThreads(snapshot: workspace.snapshot), client: client)
        await vm.loadLinkedPullRequests(threads: vm.listedThreads(snapshot: workspace.snapshot), client: client)
        await vm.loadTerminals(client: client)
        return workspace
    }

    /// Each state gets its own Machines sheet pick: `FleetUIStore` keeps the pick in its defaults, and the standard
    /// suite would carry one state's pick into the others and into later runs on the same simulator.
    private func isolatedWorkspace(_ client: PreviewGoatCoreClient) -> WorkspaceViewModel {
        let suite = "threads-snapshot-fleet-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defaults.removePersistentDomain(forName: suite)
        return WorkspaceViewModel(client: client, identity: .preview, fleetUI: FleetUIStore(defaults: defaults))
    }

    private func emptySnapshot(machines: [MachineSummary]) -> WorkspaceSnapshot {
        WorkspaceSnapshot(accountInitials: "J", activeMachine: machines.first, machines: machines, bots: [], threads: [],
                          inboxItems: [], librarySections: [])
    }

    func testWriteThreadsTabSnapshots() async throws {
        let directory = try outputDirectory()
        #if canImport(UIKit)
        let size = CGSize(width: 390, height: 844)
        let destinations = ThreadsTabDestinations(newThread: {}, newTerminal: {}, openTerminal: { _ in },
                                                  openMachines: {}, addConnection: {}, canOpenRoute: { _ in true })
        var shots: [(String, AnyView)] = []

        let listVM = viewModel(expanded: true)
        let listWorkspace = await loadedWorkspace(PreviewGoatCoreClient(), vm: listVM)
        shots.append(("list-shelves", AnyView(ThreadsTabView(workspace: listWorkspace, destinations: destinations, viewModel: listVM))))

        let collapsedVM = viewModel(expanded: false)
        let collapsedWorkspace = await loadedWorkspace(PreviewGoatCoreClient(), vm: collapsedVM)
        shots.append(("list-collapsed", AnyView(ThreadsTabView(workspace: collapsedWorkspace, destinations: destinations, viewModel: collapsedVM))))

        let searchVM = viewModel(expanded: false)
        let searchWorkspace = await loadedWorkspace(PreviewGoatCoreClient(), vm: searchVM)
        searchVM.openSearch(entryOffset: nil)
        searchVM.searchQuery = "keychian"
        await ThreadListFixtures.loadHostPage(searchVM, PreviewGoatCoreClient())
        shots.append(("search-open", AnyView(ThreadsTabView(workspace: searchWorkspace, destinations: destinations, viewModel: searchVM))))

        // R7-08: the host says more matches wait, so search offers Show more.
        let searchMoreVM = viewModel(expanded: false)
        let searchMoreClient = PreviewGoatCoreClient()
        let searchMoreWorkspace = await loadedWorkspace(searchMoreClient, vm: searchMoreVM)
        searchMoreVM.openSearch(entryOffset: nil)
        searchMoreVM.searchQuery = "keychain"
        await searchMoreVM.loadPage(fetch: { query in
            let page = try await searchMoreClient.searchThreads(query: query)
            return ThreadPageResult(items: page.items, nextCursor: "more", hasMore: true, totalCount: page.items.count + 40)
        })
        shots.append(("search-show-more", AnyView(ThreadsTabView(workspace: searchMoreWorkspace, destinations: destinations, viewModel: searchMoreVM))))

        // R7-07: a page the host could not answer reads Load failed · Retry, with no fallback list.
        let failedVM = viewModel(expanded: false)
        let failedWorkspace = await loadedWorkspace(PreviewGoatCoreClient(), vm: failedVM)
        await failedVM.loadPage(fetch: { _ in throw GoatCoreError.rpcFailure(message: "offline") })
        shots.append(("paging-load-failed", AnyView(ThreadsTabView(workspace: failedWorkspace, destinations: destinations, viewModel: failedVM))))

        let terminalsVM = viewModel(expanded: false)
        let terminalsWorkspace = await loadedWorkspace(PreviewGoatCoreClient(), vm: terminalsVM)
        terminalsVM.toggleTerminals()
        shots.append(("terminals-roster", AnyView(ThreadsTabView(workspace: terminalsWorkspace, destinations: destinations, viewModel: terminalsVM))))

        let scopedVM = viewModel(expanded: false)
        // A picked machine with no threads: RN's "No threads in {scope}" (`HomeScreen.tsx:976-980`).
        let busyMachine = MachineSummary(id: "mac-studio", name: "mac-studio", transportLabel: "Direct LAN", status: .online,
                                         activeThreadCount: 0)
        let idleMachine = MachineSummary(id: "cc-linux-01", name: "cc-linux-01", transportLabel: "Tailscale", status: .online,
                                         activeThreadCount: 0)
        let busyThread = ThreadSummary(id: "thr-busy", title: "Keychain Cutover Contract", projectName: "goat",
                                       machineName: "mac-studio", previewText: "", runState: .idle, unreadCount: 0,
                                       isPinned: false, machineID: "mac-studio")
        let scopedSnapshot = WorkspaceSnapshot(accountInitials: "J", activeMachine: busyMachine,
                                               machines: [busyMachine, idleMachine], bots: [], threads: [busyThread],
                                               inboxItems: [], librarySections: [])
        let scopedClient = PreviewGoatCoreClient(snapshot: scopedSnapshot, page2Threads: [], messagesByThreadID: [:])
        let scopedWorkspace = await loadedWorkspace(scopedClient, vm: scopedVM)
        // The tab attaches the shared Machines sheet pick before any filter change (ThreadsTabView.makeViewModel).
        scopedVM.fleetUI = scopedWorkspace.fleetUI
        scopedVM.selectMachine("cc-linux-01")
        // The machine pick changes the page scope; load that page as the tab does after a pick.
        await ThreadListFixtures.loadHostPage(scopedVM, scopedClient)
        shots.append(("empty-scope", AnyView(ThreadsTabView(workspace: scopedWorkspace, destinations: destinations, viewModel: scopedVM))))

        // P12O2-07: a saved project key no listed project carries reads as All projects, chip unselected, full list.
        let staleVM = viewModel(expanded: false)
        let staleClient = PreviewGoatCoreClient()
        let staleWorkspace = await loadedWorkspace(staleClient, vm: staleVM)
        staleVM.fleetUI = staleWorkspace.fleetUI
        staleVM.selectProject("mac-studio:p1")
        await ThreadListFixtures.loadHostPage(staleVM, staleClient)
        shots.append(("stale-project", AnyView(ThreadsTabView(workspace: staleWorkspace, destinations: destinations, viewModel: staleVM))))

        // A woke ready row (Priority, Woke label) and a queued send (tray icon), from the list state the lifecycle call
        // reports (`isWoke`, `hasQueuedSend`).
        let wokeVM = viewModel(expanded: true)
        let wokeClient = PreviewGoatCoreClient()
        let wokeState = PreviewThreadListState.state(for: wokeClient)
        wokeState.lock.withLock {
            wokeState.lifecycles["thr-page2-markdown"] = ThreadListLifecycle(isWoke: true)
            wokeState.lifecycles["thr-page2-push"] = ThreadListLifecycle(isWorking: true, branch: "main", hasQueuedSend: true)
        }
        let wokeWorkspace = await loadedWorkspace(wokeClient, vm: wokeVM)
        shots.append(("woke-queued", AnyView(ThreadsTabView(workspace: wokeWorkspace, destinations: destinations, viewModel: wokeVM))))

        // P14B-07/09: after Clear read threads the failed Nightly row has been read, so it leaves Priority and reads as
        // ready with its time (RN `resolveThreadListRowStatus`).
        let clearedVM = viewModel(expanded: true)
        let clearedClient = PreviewGoatCoreClient()
        let clearedWorkspace = await loadedWorkspace(clearedClient, vm: clearedVM)
        let clearedThreads = clearedVM.listedThreads(snapshot: clearedWorkspace.snapshot)
        await clearedVM.clearReadThreads(threads: clearedThreads, client: clearedClient) {
            await clearedWorkspace.refresh()
            await ThreadListFixtures.loadHostPage(clearedVM, clearedClient)
        }
        shots.append(("priority-cleared", AnyView(ThreadsTabView(workspace: clearedWorkspace, destinations: destinations, viewModel: clearedVM))))

        let hubClient = PreviewGoatCoreClient(snapshot: emptySnapshot(machines: []), page2Threads: [], messagesByThreadID: [:])
        let hubVM = viewModel(expanded: false)
        shots.append(("empty-connect-hub", AnyView(ThreadsTabView(workspace: await loadedWorkspace(hubClient, vm: hubVM), destinations: destinations, viewModel: hubVM))))

        let machine = MachineSummary(id: "mac-studio", name: "mac-studio", transportLabel: "Direct LAN", status: .online, activeThreadCount: 0)
        let noThreadsClient = PreviewGoatCoreClient(snapshot: emptySnapshot(machines: [machine]), page2Threads: [], messagesByThreadID: [:])
        let noThreadsVM = viewModel(expanded: false)
        shots.append(("empty-no-threads", AnyView(ThreadsTabView(workspace: await loadedWorkspace(noThreadsClient, vm: noThreadsVM), destinations: destinations, viewModel: noThreadsVM))))

        let offlineClient = PreviewGoatCoreClient()
        offlineClient.forcedError = .rpcFailure(message: "This phone is offline or cannot reach your machine. Check your network, then retry.")
        let offlineVM = viewModel(expanded: false)
        shots.append(("empty-unavailable", AnyView(ThreadsTabView(workspace: await loadedWorkspace(offlineClient, vm: offlineVM), destinations: destinations, viewModel: offlineVM))))

        let loadingVM = viewModel(expanded: false)
        shots.append(("empty-loading", AnyView(ThreadsTabView(workspace: isolatedWorkspace(PreviewGoatCoreClient()), destinations: destinations, viewModel: loadingVM))))

        // Today's trunk: only registered routes, so no Terminals chip and no Scan QR code (pass 4 rule).
        let trunkVM = viewModel(expanded: false)
        let trunkWorkspace = await loadedWorkspace(PreviewGoatCoreClient(), vm: trunkVM)
        shots.append(("list-registered-routes-only", AnyView(ThreadsTabView(workspace: trunkWorkspace, viewModel: trunkVM))))
        let trunkHubVM = viewModel(expanded: false)
        let trunkHubWorkspace = await loadedWorkspace(
            PreviewGoatCoreClient(snapshot: emptySnapshot(machines: []), page2Threads: [], messagesByThreadID: [:]), vm: trunkHubVM)
        shots.append(("empty-connect-hub-registered-routes-only", AnyView(ThreadsTabView(workspace: trunkHubWorkspace, viewModel: trunkHubVM))))

        let rows = listVM.layout(threads: listVM.listedThreads(snapshot: listWorkspace.snapshot), selectedThreadID: nil).rows
        if let card = rows.first(where: { $0.id == "thr-page2-push" }), let slim = rows.first(where: { $0.id == "thr-pen-route" }) {
            shots.append(("swipe-revealed", AnyView(ThreadsSwipeEvidence(rows: [card, slim], lifecycle: listVM.lifecycle))))
            shots.append(("long-press-menu", AnyView(ThreadsMenuEvidence(row: card, lifecycle: listVM.lifecycle))))
        }

        var written: [String] = []
        for (themeName, palette, scheme) in [
            ("light", GoatColorPalette.light, ColorScheme.light),
            ("dark", GoatColorPalette.dark, ColorScheme.dark),
        ] {
            for (name, view) in shots {
                let file = directory.appendingPathComponent("s3-threads-\(name)-\(themeName)@2x.png")
                try render(view.environment(\.goatPalette, palette).environment(\.colorScheme, scheme), size: size,
                           scheme: scheme, to: file)
                written.append(file.lastPathComponent)
            }
        }
        XCTAssertEqual(written.count, shots.count * 2)
        #else
        _ = directory
        throw XCTSkip("UIKit rendering only")
        #endif
    }

    #if canImport(UIKit)
    private func render<V: View>(_ view: V, size: CGSize, scheme: ColorScheme, to url: URL) throws {
        let controller = UIHostingController(rootView: view)
        controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = controller.overrideUserInterfaceStyle
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        controller.view.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.8))
        controller.view.layoutIfNeeded()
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

/// Constructed evidence of the revealed left swipe: the row slid left with the actions `ThreadRowActionResolver`
/// gives it, drawn like the system's trailing swipe actions. A headless render cannot drive the real gesture.
private struct ThreadsSwipeEvidence: View {
    @Environment(\.goatPalette) private var palette
    let rows: [ThreadListRowModel]
    let lifecycle: ThreadListLifecycleSnapshot

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Headless: left swipe revealed (constructed)").font(.caption).foregroundStyle(palette.foregroundMuted.color)
            ForEach(rows) { row in
                let ctx = ThreadRowActionContext(row: row, capabilities: lifecycle.capabilities(forMachine: row.thread.machineID),
                                                 calls: lifecycle.calls, presets: lifecycle.presets(forMachine: row.thread.machineID))
                let swipe = ThreadRowActionResolver.swipe(ctx)
                HStack(spacing: 0) {
                    ThreadRowView(row: row, swipe: swipe, menu: [], showsPreview: false, snoozeWakeLabel: nil,
                                  onOpen: {}, onAction: { _ in })
                        .frame(width: 230, alignment: .leading)
                        .clipped()
                    if let primary = swipe.primary {
                        action(primary.label, primary.systemImage, primary.destructive ? palette.danger.color : ThreadRowView.swipeTint(palette, primary: true))
                    }
                    if swipe.snooze != nil { action("Snooze", "clock", ThreadRowView.swipeTint(palette, primary: false)) }
                }
                .frame(height: row.variant == .slim ? 52 : 72)
                .background(palette.screen.color)
            }
            Spacer()
        }
        .padding(.top, 60)
        .background(palette.screen.color)
    }

    private func action(_ label: String, _ symbol: String, _ tint: Color) -> some View {
        VStack(spacing: 4) {
            Image(systemName: symbol).font(.body.weight(.semibold))
            Text(label).font(.caption.weight(.semibold))
        }
        .foregroundStyle(.white)
        .frame(width: 80)
        .frame(maxHeight: .infinity)
        .background(tint)
    }
}

/// Constructed evidence of the long-press menu: the lifted row over a dimmed list with the menu
/// `ThreadRowActionResolver.menu` builds, drawn like the system context menu.
private struct ThreadsMenuEvidence: View {
    @Environment(\.goatPalette) private var palette
    let row: ThreadListRowModel
    let lifecycle: ThreadListLifecycleSnapshot

    var body: some View {
        let ctx = ThreadRowActionContext(row: row, capabilities: lifecycle.capabilities(forMachine: row.thread.machineID),
                                         calls: lifecycle.calls, presets: lifecycle.presets(forMachine: row.thread.machineID))
        let entries = ThreadRowActionResolver.menu(ctx)
        VStack(alignment: .leading, spacing: 12) {
            Text("Headless: long-press menu (constructed)").font(.caption).foregroundStyle(palette.foregroundMuted.color)
            ThreadRowView(row: row, swipe: ThreadRowSwipe(primary: nil, snooze: nil), menu: [], showsPreview: false,
                          snoozeWakeLabel: nil, onOpen: {}, onAction: { _ in })
                .background(palette.card.color, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            VStack(spacing: 0) {
                ForEach(entries) { entry in
                    HStack {
                        Text(entry.title).foregroundStyle(entry.destructive ? palette.danger.color : palette.foreground.color)
                        Spacer()
                        if !entry.children.isEmpty { Image(systemName: "chevron.right").font(.caption) }
                        if let image = entry.systemImage { Image(systemName: image) }
                    }
                    .font(.body)
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 16)
                    .frame(height: 40)
                    .opacity(entry.disabled ? 0.4 : 1)
                    Divider()
                }
            }
            .frame(width: 260)
            .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            Spacer()
        }
        .padding(.horizontal, 16)
        .padding(.top, 60)
        .background(palette.screen.color.opacity(0.85))
    }
}
