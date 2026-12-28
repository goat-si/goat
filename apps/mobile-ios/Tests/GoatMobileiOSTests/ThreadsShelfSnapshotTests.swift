#if canImport(UIKit) && canImport(GoatClientCore)
import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Opt-in PNGs (TEST_RUNNER_GOAT_SNAPSHOT_DIR=<dir>) of the list that the background fill brought: the Threads shelf closed, and open
/// with its last row and a coordinator's line.
extension LaunchedSheetSnapshotTests {
    func testWriteThreadsShelf() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set TEST_RUNNER_GOAT_SNAPSHOT_DIR to write PNGs")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { GoatL10n.setActiveLocale(Locale(identifier: "en")) }

        let store = MainListFillCoreTests.Store()
        for (index, count) in [480, 104].enumerated() {
            let cards = (0..<count).map { number in
                card("p\(index)-\(number)", Self.work[(number + index * 3) % 8], minutesAgo: Double(40 + number * 37 + index * 20))
                    .merging(["projectId": "p\(index)"]) { $1 }
            }
            store.groups.append((MainListFillTests.project("p\(index)", total: count).merging(["latestActivityAt": iso(40)]) { $1 }, cards))
        }
        var kept = card("kept", "Plan the autumn sale", minutesAgo: 90).merging(["projectId": "p0"]) { $1 }
        kept["settledOverride"] = "active"
        let ask = card("ask", "Publish the release branch", unread: true, minutesAgo: 6).merging(["projectId": "p1"]) { $1 }
        // The host's pages hold them too.
        store.groups[0].cards.insert(kept, at: 0)
        store.groups[1].cards.insert(ask, at: 0)
        store.groups.append((["groupKey": "thread:p0-2", "kind": "thread", "ownerThreadId": "p0-2", "total": 148], []))
        let host = try await LaunchedHost.connect()
        await host.sayHello(LaunchedHost.newHost)
        await host.emit(["type": "projects", "projects": [
            ["id": "p0", "title": "storefront", "workspaceRoot": "/work/storefront"], ["id": "p1", "title": "help-pages", "workspaceRoot": "/work/help-pages"],
        ]])
        await host.emit(["type": "cards_changed", "subId": "cards", "cards": [
            card("run", "Rebuild the storefront", running: true, minutesAgo: 1).merging(["projectId": "p0"]) { $1 },
            ask, kept,
        ]])
        await host.emit(MainListFillTests.rollups(store.groups.map(\.row)))
        await host.emit(["type": "cards_caught_up", "subId": "cards"])
        try await store.serve(host)

        let suite = "shelf-snapshot-\(UUID().uuidString)", defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let workspace = WorkspaceViewModel(client: host.client, identity: .preview, fleetUI: FleetUIStore(defaults: defaults))
        await workspace.refresh()
        let viewModel = ThreadsViewModel(
            preferences: ThreadListPreferencesStore(defaults: defaults), tabFilter: ThreadsTabFilterStore(),
            appPreferences: SettingsPreferences(storage: MemoryPreferenceStorage()), effects: ThreadsPlatformEffects(copy: { _ in }, lightImpact: {})
        )
        viewModel.syncMainListFill(client: host.client)
        await viewModel.loadPage { try await host.client.searchThreads(query: $0) }
        viewModel.noteWorkspaceThreads(workspace.threads)
        await viewModel.loadLifecycle(threads: workspace.threads, client: host.client)
        await viewModel.syncLaunched(client: host.client)
        for isOpen in [false, true] {
            if isOpen { viewModel.toggleShelf(.settled) }
            for (scheme, language) in [(ColorScheme.light, "en"), (.dark, "en"), (.light, "ko"), (.dark, "ko")] {
                try await render(
                    ThreadsTabView(workspace: workspace, viewModel: viewModel), scheme: scheme, locale: Locale(identifier: language),
                    name: "shelf-\(isOpen ? "open" : "closed")-\(language)", height: isOpen ? 1240 : 844, to: directory
                )
            }
        }
        viewModel.byProject = true
        viewModel.syncMainListFill(client: host.client)
        for (scheme, language) in [(ColorScheme.light, "en"), (.dark, "en"), (.light, "ko"), (.dark, "ko")] {
            try await render(
                ThreadsTabView(workspace: workspace, viewModel: viewModel), scheme: scheme, locale: Locale(identifier: language),
                name: "projects-\(language)", height: 1240, to: directory
            )
            // The system draws the menu itself, so this shows its choices in a list.
            try await render(
                List {
                    ThreadListOrganizeChoices(
                        locale: Locale(identifier: language), sort: Binding(get: { viewModel.sort }, set: { viewModel.sort = $0 }),
                        byProject: .constant(true)
                    )
                }, scheme: scheme, locale: Locale(identifier: language), name: "menu-choices-\(language)", height: 420, to: directory
            )
        }
    }
}
#endif
