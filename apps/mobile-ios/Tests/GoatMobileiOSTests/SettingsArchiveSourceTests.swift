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
