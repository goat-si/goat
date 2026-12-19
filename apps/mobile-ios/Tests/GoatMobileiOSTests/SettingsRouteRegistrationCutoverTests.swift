import Foundation
import XCTest
@testable import GoatMobileiOSCore

private final class RegistrationNoOpRunner: SuspensionBackgroundTaskRunner, @unchecked Sendable {
    func begin(name: String, expiration: @escaping @Sendable () -> Void) -> Int? { 1 }
    func end(_ taskID: Int) {}
}

private final class BridgeCount: @unchecked Sendable {
    private let lock = NSLock()
    private var value = 0
    func increment() { lock.withLock { value += 1 } }
    var count: Int { lock.withLock { value } }
}

/// P17A-01 (P0). The app registers Settings routes at launch (GoatAppRootView). Reading a capability or building the
/// route table must never create the live client: that opens both stores before the keychain cutover finishes and
/// defeats the fail-closed cutover.
final class SettingsRouteRegistrationCutoverTests: XCTestCase {
    @MainActor
    func testRegisteringSettingsRoutesBeforeCutoverCreatesNoLiveClient() throws {
        let cache = FileManager.default.temporaryDirectory.appendingPathComponent("goat-settings-cutover-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: cache) }
        let bridges = BridgeCount()
        let bootstrap = GoatAppBootstrap(
            identity: .dev,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: RegistrationNoOpRunner(),
            keychainBackend: InMemoryKeychainBackend(),
            cacheDirectoryOverride: cache,
            bridgeFactory: { _, _, _ in bridges.increment(); return FakeNativeClientBridge() }
        )
        // The cutover has not run: nothing may open the stores yet.
        let client = bootstrap.coreClient
        XCTAssertFalse(client.canLoadProviderAccounts)
        let pages = SettingsPageDestinations.live(SettingsPageContext(
            client: client, preferences: SettingsPreferences(storage: MemoryPreferenceStorage()), identity: .dev, machines: { [] }
        ))
        XCTAssertFalse(pages.canOpen(.settingsProviderAccounts), "no provider-account calls before the live client exists")
        XCTAssertNil(bootstrap.resolvedLiveClientIfReady(), "reading a capability created the live client")
        XCTAssertEqual(bridges.count, 0, "a native bridge was built before the cutover")
        let stores = (try? FileManager.default.contentsOfDirectory(atPath: cache.path)) ?? []
        XCTAssertTrue(stores.isEmpty, "stores were created before the cutover: \(stores)")
    }
}
