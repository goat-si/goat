import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory import update baseline")
struct SettingsMemoryLegacyImportBaselineTests {
    @Test func baselineReportsLocalEditsAndComparisonUsesCurrentBody() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let space = "00000000-0000-4000-8000-000000000001"
        let discovered = try await client.importLegacyMemory(environmentID: environment, input: .discover(memorySpaceId: space, format: "codex"))
        guard case .discover(let sources) = discovered, let source = sources.first else { Issue.record("Expected source"); return }
        let preview = try await client.importLegacyMemory(environmentID: environment,
            input: .preview(memorySpaceId: space, sourceId: source.sourceId, includeTurnStartFit: nil))
        guard case .preview(_, let session, let items) = preview, let item = items.first, let fingerprint = item.sourceFingerprint else { Issue.record("Expected preview"); return }
        let applied = try await client.importLegacyMemory(environmentID: environment, input: .apply(memorySpaceId: space,
            sourceId: source.sourceId, sessionId: session, operationId: "00000000-0000-4000-8000-000000000083",
            items: [.init(sourceItemKey: item.sourceItemKey, sourceFingerprint: fingerprint, scope: .user)]))
        guard case .apply(let receipt, _) = applied, let created = receipt.items.first,
              let memoryID = created.memoryId, let revision = created.revisionId else { Issue.record("Expected creation"); return }
        let current = try await client.readLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space, memoryId: memoryID))
        let payload = try #require(current.payload)
        _ = try await client.upsertLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space,
            operationId: "00000000-0000-4000-8000-000000000084", memoryId: memoryID, expectedHeads: [revision], scope: .user,
            assertionKind: "fact", payload: .init(text: "Synthetic local edit", evidence: payload.evidence,
                derivedFromMemoryRevisions: payload.derivedFromMemoryRevisions), baseBoundary: nil))
        let baseline = try await client.importLegacyMemory(environmentID: environment, input: .baseline(memorySpaceId: space, after: nil))
        guard case .baseline(_, let entries, _) = baseline else { Issue.record("Expected baseline"); return }
        #expect(entries.first?.locallyEdited == true)
        let comparison = try await client.importLegacyMemory(environmentID: environment, input: .compare(memorySpaceId: space,
            sourceId: source.sourceId, sessionId: session, sourceItemKey: item.sourceItemKey, sourceFingerprint: fingerprint))
        guard case .compare(let sourceText, let savedText) = comparison else { Issue.record("Expected comparison"); return }
        #expect(sourceText == "Synthetic memory body" && savedText == "Synthetic local edit")
    }
}
