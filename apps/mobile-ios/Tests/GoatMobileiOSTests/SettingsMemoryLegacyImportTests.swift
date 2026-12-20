import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy import")
struct SettingsMemoryLegacyImportTests {
    @Test func previewDoesNotApplyAndStatusPreservesReceipt() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let space = "00000000-0000-4000-8000-000000000001"
        let discover = try await client.importLegacyMemory(environmentID: environment, input: .discover(memorySpaceId: space, format: "codex"))
        guard case .discover(let sources) = discover, let source = sources.first else { Issue.record("Expected a discover result"); return }
        let preview = try await client.importLegacyMemory(environmentID: environment, input: .preview(memorySpaceId: space, sourceId: source.sourceId, includeTurnStartFit: nil))
        guard case .preview(_, let session, let items) = preview, let first = items.first, let fingerprint = first.sourceFingerprint else {
            Issue.record("Expected a previewed item"); return
        }
        let operation = "00000000-0000-4000-8000-000000000030"
        let apply = try await client.importLegacyMemory(environmentID: environment,
            input: .apply(memorySpaceId: space, sourceId: source.sourceId, sessionId: session, operationId: operation,
                items: [.init(sourceItemKey: first.sourceItemKey, sourceFingerprint: fingerprint,
                    scope: .project(projectKey: .repository(groupingKey: "repo-key")),
                    project: .init(environmentId: environment, projectId: "synthetic-project"))]))
        let status = try await client.importLegacyMemory(environmentID: environment, input: .status(memorySpaceId: space, operationId: operation))
        guard case .apply(let applied, _) = apply, case .status(let recovered, _) = status else { Issue.record("Expected receipts"); return }
        #expect(applied == recovered)
        let created = try #require(applied.items.first)
        let memoryID = try #require(created.memoryId)
        let revisionID = try #require(created.revisionId)
        let read = try await client.readLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space, memoryId: memoryID))
        #expect(read.status == "active" && read.payload?.text == "Synthetic memory body")
        _ = try await client.forgetLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space,
            operationId: "00000000-0000-4000-8000-000000000031", memoryId: memoryID, expectedHeads: [revisionID]))
        let afterForget = try await client.importLegacyMemory(environmentID: environment,
            input: .preview(memorySpaceId: space, sourceId: source.sourceId, includeTurnStartFit: nil))
        guard case .preview(_, _, let forgottenItems) = afterForget else { Issue.record("Expected a preview result"); return }
        #expect(forgottenItems.first?.priorOutcome == "suppressed" && forgottenItems.first?.title == nil)
    }
    @Test func importRequiresFilesystemAndMemoryWrite() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        try client.setPreviewLegacyMemoryAccess(environmentID: environment,
            snapshot: .init(authenticated: true, permissions: ["memory:write"], proxiedByHub: false, isGoat2Pen: false))
        do {
            _ = try await client.importLegacyMemory(environmentID: environment,
                input: .discover(memorySpaceId: "00000000-0000-4000-8000-000000000001", format: "codex"))
            Issue.record("Expected filesystem:read permission failure")
        } catch let error as GoatCoreLegacyMemoryAuthorizationError { #expect(error.requiredPermission == "filesystem:read") }
    }

}
