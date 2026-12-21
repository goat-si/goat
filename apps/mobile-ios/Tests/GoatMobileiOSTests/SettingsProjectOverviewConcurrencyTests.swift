import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
@Suite("Settings project overview concurrency")
struct SettingsProjectOverviewConcurrencyTests {
    private func makeSnapshot(goatTitle: String = "goat", notesTitle: String = "notes") -> SettingsProjectOverviewSnapshot {
        let studio = SettingsProjectOverviewEnvironment(
            id: "studio", label: "Mac Studio", displayURL: "studio.local",
            isConnected: true, canOperate: true, canReadFilesystem: true, canWriteSettings: true,
            supportsProjectOrganization: true, supportsProjectSettingsOverrides: true,
            defaultProjectScripts: [], projectSettingsFolded: true
        )
        let goatMember = SettingsProjectOverviewMember(
            projectID: "p1", environmentID: "studio", title: goatTitle, hasCustomTitle: goatTitle != "goat",
            workspaceRoot: "/studio/goat", repositoryCanonicalKey: "repo:goat",
            repositoryDisplayName: "goat-si/goat", repositoryName: "goat"
        )
        let notesMember = SettingsProjectOverviewMember(
            projectID: "p3", environmentID: "studio", title: notesTitle, hasCustomTitle: notesTitle != "notes",
            workspaceRoot: "/studio/notes"
        )
        let goatGroup = SettingsProjectOverviewGroup(
            key: "repo:goat", label: goatTitle == "goat" ? "goat-si/goat" : goatTitle,
            representative: goatMember, members: [goatMember], pinned: false, archived: false
        )
        let notesGroup = SettingsProjectOverviewGroup(
            key: "local:notes", label: notesTitle,
            representative: notesMember, members: [notesMember], pinned: false, archived: false
        )
        return SettingsProjectOverviewSnapshot(
            environments: [studio],
            groups: [goatGroup, notesGroup],
            threads: [],
            olderSettledByEnvironment: [
                "studio": SettingsProjectOlderSettledState(
                    environmentID: "studio", beforeMs: 1_000, countsByProjectID: [:], sideChatCountsByProjectID: [:]
                )
            ]
        )
    }

    @Test func completedRenameDoesNotEraseAnotherProjectsDraft() async {
        let gate = RemovalGate()
        let client = StubProjectOverviewClient(snapshot: makeSnapshot())
        client.onUpdateStart = { _, projectID, _ in
            if projectID == "p1" {
                await gate.arriveAndWait()
            }
        }
        let scope = SettingsScopeStore()
        scope.selection.selectProject("repo:goat")
        let model = SettingsProjectOverviewModel(client: client, scopeStore: scope)
        await model.refresh()

        model.draftName = "GOAT Renamed"
        let saveTask = Task { await model.saveName() }
        await gate.waitUntilStarted()
        #expect(model.isSavingName)

        // Change selected project and type a new draft while the previous project's rename is still in flight.
        scope.selection.selectProject("local:notes")
        model.syncScopeIdentity()
        model.draftName = "Notes Draft"
        #expect(!model.isSavingName)
        #expect(model.canSaveName)

        await gate.release()
        await saveTask.value

        // The new project's draft must survive the older rename finishing.
        #expect(model.draftName == "Notes Draft")

        // Returning to the saved project shows its own draft was cleared.
        scope.selection.selectProject("repo:goat")
        model.syncScopeIdentity()
        #expect(model.draftName == nil)
    }

    @Test func staleSnapshotLoadReleasedOutOfOrderDoesNotOverwriteNewerSnapshot() async {
        let load1Gate = RemovalGate()
        let load2Gate = RemovalGate()
        let staleSnapshot = makeSnapshot(goatTitle: "Stale Name")
        let freshSnapshot = makeSnapshot(goatTitle: "Fresh Name")
        let callCounter = LoadCallCounter()

        let client = StubProjectOverviewClient(snapshot: staleSnapshot)
        client.onLoadSnapshot = {
            let callIndex = await callCounter.next()
            if callIndex == 1 {
                await load1Gate.arriveAndWait()
                return staleSnapshot
            }
            await load2Gate.arriveAndWait()
            return freshSnapshot
        }

        let scope = SettingsScopeStore()
        scope.selection.selectProject("repo:goat")
        let model = SettingsProjectOverviewModel(client: client, scopeStore: scope)

        let firstLoad = Task { await model.refresh() }
        await load1Gate.waitUntilStarted()

        let secondLoad = Task { await model.refresh() }
        await load2Gate.waitUntilStarted()

        // Release the newer load first, then the older load out of order.
        await load2Gate.release()
        await secondLoad.value
        #expect(model.displayName == "Fresh Name")
        #expect(!model.isLoading)

        await load1Gate.release()
        await firstLoad.value
        #expect(model.displayName == "Fresh Name")
        #expect(model.snapshot == freshSnapshot)
        #expect(!model.isLoading)
    }

    @Test func staleSnapshotLoadIsDroppedAfterScopeChange() async {
        let initialSnapshot = makeSnapshot(goatTitle: "Initial Name")
        let staleSnapshot = makeSnapshot(goatTitle: "Stale Name")
        let staleGate = RemovalGate()
        let callCounter = LoadCallCounter()

        let client = StubProjectOverviewClient(snapshot: initialSnapshot)
        client.onLoadSnapshot = {
            let callIndex = await callCounter.next()
            if callIndex == 1 {
                return initialSnapshot
            }
            await staleGate.arriveAndWait()
            return staleSnapshot
        }

        let scope = SettingsScopeStore()
        scope.selection.selectProject("repo:goat")
        let model = SettingsProjectOverviewModel(client: client, scopeStore: scope)
        await model.refresh()
        #expect(model.displayName == "Initial Name")

        let staleLoad = Task { await model.refresh() }
        await staleGate.waitUntilStarted()

        // Changing scope bumps request generation so the in-flight snapshot is dropped.
        scope.selection.selectProject("local:notes")
        model.syncScopeIdentity()

        await staleGate.release()
        await staleLoad.value

        let goatTitle = model.snapshot?.groups.first(where: { $0.key == "repo:goat" })?.representative.title
        #expect(goatTitle == "Initial Name")
        #expect(!model.isLoading)
    }
}

private actor LoadCallCounter {
    private var count = 0

    func next() -> Int {
        count += 1
        return count
    }
}
