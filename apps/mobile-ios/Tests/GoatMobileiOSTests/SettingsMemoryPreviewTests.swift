import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory preview")
struct SettingsMemoryPreviewTests {
    @Test func settingsFeedReflectsMutations() async throws {
        let client = PreviewGoatCoreClient()
        let stream = try await client.subscribeMemorySettings(environmentID: "synthetic-selected-tunnel")
        var iterator = stream.makeAsyncIterator()
        let initial = try #require(try await iterator.next())
        #expect(initial.settings.memoryEnabled)
        try await client.updateMemorySettings(environmentID: "synthetic-selected-tunnel", patch: .init(memoryEnabled: false))
        let changed = try #require(try await iterator.next())
        #expect(!changed.settings.memoryEnabled)
        #expect(changed.settings.episodicRetention == initial.settings.episodicRetention)
    }
    @Test func previewReturnsReadableHostFiles() async throws {
        let client: any GoatCoreClientProtocol = PreviewGoatCoreClient()
        let snapshot = try await client.loadHostMemorySnapshot(environmentID: "synthetic-selected-tunnel")
        #expect(snapshot.available)
        let file = try #require(snapshot.files.first)
        let document = try await client.readHostMemoryFile(environmentID: "synthetic-selected-tunnel", path: file.path)
        #expect(document.path == file.path)
        #expect(!document.content.isEmpty)
    }

    @Test func previewPropagatesConfiguredErrors() async throws {
        let client = PreviewGoatCoreClient()
        client.forcedError = .environmentOffline(environmentID: "synthetic-selected-tunnel")
        do {
            _ = try await client.loadHostMemorySnapshot(environmentID: "synthetic-selected-tunnel")
            Issue.record("Expected the configured error")
        } catch let error as GoatCoreError {
            #expect(error == .environmentOffline(environmentID: "synthetic-selected-tunnel"))
        }
    }

    @Test func previewGoat2FileCallsReadTheSameFixture() async throws {
        let client: any GoatCoreClientProtocol = PreviewGoatCoreClient()
        let files = try await client.listMemoryFiles(environmentID: "synthetic-selected-tunnel", includeConflicts: true)
        let file = try #require(files.first)
        let document = try await client.readMemoryFile(
            environmentID: "synthetic-selected-tunnel", path: file.path, includeHistory: true
        )
        #expect(document.path == file.path)
        #expect(document.content == "Synthetic memory body")
    }
}
