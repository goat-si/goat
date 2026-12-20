import Foundation
import Testing
@testable import GoatMobileiOSCore

/// The production archive source lists the client's archived threads (ThreadSummary.isArchived) and unarchives them.
@MainActor
@Suite("Settings archive source")
struct SettingsArchiveSourceTests {
    @Test func listsOnlyArchivedThreadsAcrossPagesAndUnarchiveRemovesThem() async throws {
        let client = PreviewGoatCoreClient()
        let snapshot = try await client.loadWorkspaceSnapshot()
        let target = try #require(snapshot.threads.first { !$0.isArchived })
        _ = try await client.setThreadArchived(threadID: target.id, isArchived: true)

        let source = GoatClientArchivedThreadsSource(client: client, pageSize: 2)
        let archived = try await source.load(query: "", machineID: nil)
        #expect(archived.contains { $0.id == target.id })
        #expect(!archived.isEmpty)
        #expect(archived.allSatisfy { thread in snapshot.threads.contains { $0.id == thread.id && $0.id != target.id ? $0.isArchived : true } })
        #expect(archived.first { $0.id == target.id }?.title == target.title)

        try await source.unarchive(threadID: target.id)
        let after = try await source.load(query: "", machineID: nil)
        #expect(!after.contains { $0.id == target.id })
    }
}

extension SettingsArchiveSourceTests {
    /// Pass-10 P10T1-07. RN titles an archive group with the project record (archivedThreadList.ts:60-63) and sorts
    /// by archivedAt ?? updatedAt (:24-27). A live client fills projectName with the project id when it has no
    /// record, so the header must use the Threads lane's projectLabel (never an id), and updatedAt must reach the sort.
    @Test func headerNeverShowsAProjectIdAndUpdatedAtReachesTheSort() async throws {
        let projectID = "6f1c2a9e-4d3b-4f7a-9c11-2b8e5d0a7c44"
        let sample = PreviewGoatCoreFixtures.sampleSnapshot
        let missing = ThreadSummary(id: "missing", title: "No record", projectName: projectID, machineName: "Studio",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, isArchived: true, machineID: "studio",
            projectID: projectID, updatedAt: Date(timeIntervalSince1970: 300))
        let titled = ThreadSummary(id: "titled", title: "With record", projectName: projectID, machineName: "Studio",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, isArchived: true, machineID: "studio",
            projectID: projectID, projectTitle: "goat2", updatedAt: Date(timeIntervalSince1970: 100))
        let snapshot = WorkspaceSnapshot(accountInitials: sample.accountInitials, activeMachine: sample.activeMachine,
            machines: sample.machines, bots: sample.bots, threads: [missing, titled], inboxItems: [], librarySections: [])
        let source = GoatClientArchivedThreadsSource(client: PreviewGoatCoreClient(snapshot: snapshot, page2Threads: []))
        let archived = try await source.load(query: "", machineID: nil)
        #expect(archived.map(\.id) == ["missing", "titled"])
        #expect(archived.allSatisfy { !$0.projectTitle.contains(projectID) })
        #expect(archived.first { $0.id == "titled" }?.projectTitle == "goat2")
        #expect(archived.first { $0.id == "missing" }?.archivedAt == Date(timeIntervalSince1970: 300))
        #expect(archived.first { $0.id == "titled" }?.archivedAt == Date(timeIntervalSince1970: 100))
    }
}
