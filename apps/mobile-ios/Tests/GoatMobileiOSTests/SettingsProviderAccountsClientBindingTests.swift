import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Provider account client binding")
struct SettingsProviderAccountsClientBindingTests {
    @Test func unconfiguredClientFailsInsteadOfInventingAccountData() async {
        let client: any GoatCoreClientProtocol = UnconfiguredGoatCoreClient()
        await #expect(throws: GoatCoreError.self) { try await client.loadProviderAccounts(environmentID: "machine") }
        await #expect(throws: GoatCoreError.self) { try await client.startProviderAuth(environmentID: "machine", instanceID: "codex", methodID: nil) }
        await #expect(throws: GoatCoreError.self) { try await client.logoutProviderAuth(environmentID: "machine", instanceID: "codex") }
    }
    @Test func lockedCutoverBlocksProviderReads() async {
        let provider = FakeProtectedDataProvider(available: false)
        let protectedData = ProtectedDataGate(provider: provider)
        let reader = LegacyExpoSecureStoreReader(
            accessGroup: GoatAppIdentity.productionCutover.keychainAccessGroup,
            backend: InMemoryKeychainBackend(), protectedDataGate: protectedData
        )
        let gate = BootstrapCutoverGate(migrator: LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: protectedData))
        let client = CutoverGatedGoatCoreClient(underlying: PreviewGoatCoreClient(), cutoverGate: gate)
        do {
            _ = try await client.loadProviderAccounts(environmentID: "studio")
            Issue.record("Locked cutover must block provider reads")
        } catch {
            #expect(error.localizedDescription.contains("Unlock your iPhone"))
        }
    }

}
