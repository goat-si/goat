import Testing
@testable import GoatMobileiOSCore

@Suite("Provider account preview mutation")
struct SettingsProviderPreviewMutationTests {
    @Test func creatingEditingAndRemovingAccountPersists() async throws {
        let client = PreviewGoatCoreClient()
        let original: SettingsProviderJSONValue = .object(["driver": .string("claudeAgent"), "displayName": .string("Work"), "config": .object(["homePath": .string("/work")])])
        _ = try await client.mutateProviderInstance(environmentID: "studio", mutation: .create(instanceID: "claude_work", instance: original))
        let changed: SettingsProviderJSONValue = .object(["driver": .string("claudeAgent"), "displayName": .string("Other"), "config": .object(["homePath": .string("/work"), "modelRoute": .string("opencodex")])])
        let saved = try await client.mutateProviderInstance(environmentID: "studio", mutation: .upsert(instanceID: "claude_work", instance: changed, expectedInstance: original))
        #expect(saved.providers.first { $0.instanceID == "claude_work" }?.displayName == "Other")
        #expect(saved.providers.first { $0.instanceID == "claude_work" }?.modelRoute == "opencodex")
        await #expect(throws: GoatCoreError.self) {
            try await client.mutateProviderInstance(environmentID: "studio", mutation: .upsert(instanceID: "claude_work", instance: original, expectedInstance: original))
        }
        _ = try await client.mutateProviderInstance(environmentID: "studio", mutation: .remove(instanceID: "claude_work"))
        let final = try await client.loadProviderAccounts(environmentID: "studio")
        #expect(!final.providers.contains { $0.instanceID == "claude_work" })
    }
}
