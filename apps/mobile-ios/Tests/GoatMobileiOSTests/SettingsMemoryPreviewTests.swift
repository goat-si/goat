import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory preview")
struct SettingsMemoryPreviewTests {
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
}
