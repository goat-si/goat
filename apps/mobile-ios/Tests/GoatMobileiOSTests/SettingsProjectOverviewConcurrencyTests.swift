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
}
