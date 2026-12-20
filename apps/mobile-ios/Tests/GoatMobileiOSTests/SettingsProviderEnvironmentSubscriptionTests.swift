import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Provider environment subscription binding")
struct SettingsProviderEnvironmentSubscriptionTests {
    @Test func unattachedClientFailsInsteadOfInventingUpdates() async {
        let client: any GoatCoreClientProtocol = UnconfiguredGoatCoreClient()
        await #expect(throws: GoatCoreError.self) { try await client.subscribeProviderAccounts(environmentID: "machine") }
    }
    @Test func lockedCutoverBlocksSubscription() async {
        let provider = FakeProtectedDataProvider(available: false)
        let protectedData = ProtectedDataGate(provider: provider)
        let reader = LegacyExpoSecureStoreReader(accessGroup: GoatAppIdentity.productionCutover.keychainAccessGroup,
                                                backend: InMemoryKeychainBackend(), protectedDataGate: protectedData)
        let gate = BootstrapCutoverGate(migrator: LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: protectedData))
        let client = CutoverGatedGoatCoreClient(underlying: PreviewGoatCoreClient(), cutoverGate: gate)
        do {
            _ = try await client.subscribeProviderAccounts(environmentID: "studio")
            Issue.record("Locked cutover must block provider subscriptions")
        } catch {
            #expect(error.localizedDescription.contains("Unlock your iPhone"))
        }
    }
}
