import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory import recovery")
struct SettingsMemoryLegacyImportRecoveryTests {
    private let environment = "synthetic-selected-tunnel"
    private let space = "00000000-0000-4000-8000-000000000001"
    private func selection(_ client: PreviewGoatCoreClient, operationID: String) async throws -> GoatCoreLegacyMemoryImportInput {
        let discovered = try await client.importLegacyMemory(environmentID: environment, input: .discover(memorySpaceId: space, format: "codex"))
        guard case .discover(let sources) = discovered, let source = sources.first else { throw GoatCoreError.rpcFailure(message: "Preview source unavailable") }
        let preview = try await client.importLegacyMemory(environmentID: environment, input: .preview(memorySpaceId: space, sourceId: source.sourceId, includeTurnStartFit: nil))
        guard case .preview(_, let session, let items) = preview, let item = items.first, let fingerprint = item.sourceFingerprint else {
            throw GoatCoreError.rpcFailure(message: "Preview item unavailable")
        }
        return .apply(memorySpaceId: space, sourceId: source.sourceId, sessionId: session, operationId: operationID,
            items: [.init(sourceItemKey: item.sourceItemKey, sourceFingerprint: fingerprint, scope: .user)])
    }
    @Test func identicalApplyRetriesRecoverTheSameReceipt() async throws {
        let client = PreviewGoatCoreClient()
        let operation = "00000000-0000-4000-8000-000000000081"
        let request = try await selection(client, operationID: operation)
        let first = try await client.importLegacyMemory(environmentID: environment, input: request)
        let retry = try await client.importLegacyMemory(environmentID: environment, input: request)
        #expect(first == retry)
        guard case .apply(let spaceID, let source, let session, let id, let items) = request, let item = items.first else { Issue.record("Expected apply"); return }
        let changed = GoatCoreLegacyMemoryImportInput.apply(memorySpaceId: spaceID, sourceId: source, sessionId: session, operationId: id,
            items: [.init(sourceItemKey: item.sourceItemKey, sourceFingerprint: String(repeating: "b", count: 64), scope: .user)])
        do {
            _ = try await client.importLegacyMemory(environmentID: environment, input: changed)
            Issue.record("A reused operation ID with a different selection must fail")
        } catch let error as GoatCoreLegacyMemoryError { #expect(error.code == .operationIdReused) }
    }
    @Test func grantLossRetiresUnfinishedPreview() async throws {
        let client = PreviewGoatCoreClient()
        let request = try await selection(client, operationID: "00000000-0000-4000-8000-000000000082")
        try client.setPreviewLegacyMemoryAccess(environmentID: environment,
            snapshot: .init(authenticated: true, permissions: ["memory:write"], proxiedByHub: false, isGoat2Pen: false))
        try client.setPreviewLegacyMemoryAccess(environmentID: environment,
            snapshot: .init(authenticated: true, permissions: ["memory:write", "filesystem:read"], proxiedByHub: false, isGoat2Pen: false))
        do {
            _ = try await client.importLegacyMemory(environmentID: environment, input: request)
            Issue.record("The retired preview must not be applied")
        } catch let error as GoatCoreLegacyMemoryImportError { #expect(error.issue == .sourceChanged) }
    }
}
