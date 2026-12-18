import XCTest
@testable import GoatMobileiOSCore

/// Audit row U1-16 (coordinator decision): RN never blocks launch on a keychain screen.
/// The Keychain cutover runs silently on the happy path; the shell shows cutover UI only when it fails
/// (device locked, keys postponed, or migration failed). Client calls stay gated in every state.
@MainActor
final class CutoverSilentLaunchTests: XCTestCase {
    private func makeGate(protectedDataAvailable: Bool) -> BootstrapCutoverGate {
        let protectedGate = ProtectedDataGate(provider: FakeProtectedDataProvider(available: protectedDataAvailable))
        let reader = LegacyExpoSecureStoreReader(
            accessGroup: GoatAppIdentity.productionCutover.keychainAccessGroup,
            backend: InMemoryKeychainBackend(),
            protectedDataGate: protectedGate
        )
        return BootstrapCutoverGate(
            migrator: LegacyExpoSecureStoreMigrator(
                reader: reader,
                protectedDataGate: protectedGate,
                localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(databasePath: "/nonexistent/db")
            )
        )
    }

    func testColdLaunchShowsTabsBeforeAndAfterSilentMigration() async {
        let ws = WorkspaceViewModel(
            client: PreviewGoatCoreClient(),
            identity: .productionCutover,
            cutoverGate: makeGate(protectedDataAvailable: true)
        )
        XCTAssertEqual(ws.cutoverState, .idle)
        XCTAssertFalse(ws.isBlockedByCutover, "Cold launch must show the tabs, not a cutover gate")

        await ws.refresh()

        guard case .completed = ws.cutoverState else {
            return XCTFail("Expected the silent migration to complete, got \(ws.cutoverState)")
        }
        XCTAssertFalse(ws.isBlockedByCutover)
        XCTAssertFalse(ws.cutoverState.needsAttentionBanner, "A successful cutover shows no banner")
        XCTAssertNotNil(ws.snapshot, "The workspace loads through the gated client once migration completed")
    }

    func testSuccessfulMigrationWithMovedKeysShowsNoBanner() {
        let report = KeychainCutoverReport(
            migratedKeys: ["goat.cloud.credential.v1"],
            postponedKeys: [],
            skippedNotPresentCount: 0,
            protectedDataReady: true
        )
        XCTAssertFalse(KeychainCutoverMigrationState.completed(report).needsAttentionBanner)
    }

    func testOnlyCutoverStatesThatCannotFinishBlockTheShell() {
        let done = KeychainCutoverReport(migratedKeys: [], postponedKeys: [], skippedNotPresentCount: 0, protectedDataReady: true)
        let held = KeychainCutoverReport(migratedKeys: [], postponedKeys: ["k"], skippedNotPresentCount: 0, protectedDataReady: false)
        let expected: [(KeychainCutoverMigrationState, Bool)] = [
            (.idle, false),
            (.migrating, false),
            (.completed(done), false),
            (.waitingForDeviceUnlock, true),
            (.postponed(held), true),
            (.failed("Could not read Pen machine index"), true),
        ]
        for (state, blocks) in expected {
            XCTAssertEqual(state.blocksShell, blocks, "blocksShell for \(state)")
            XCTAssertEqual(state.needsAttentionBanner, blocks, "needsAttentionBanner for \(state)")
        }
    }

    func testLockedDeviceStillShowsHonestCutoverUIAndLoadsNothing() async {
        let ws = WorkspaceViewModel(
            client: PreviewGoatCoreClient(),
            identity: .productionCutover,
            cutoverGate: makeGate(protectedDataAvailable: false)
        )
        await ws.refresh()

        XCTAssertTrue(ws.cutoverState.needsAttentionBanner)
        XCTAssertTrue(ws.isBlockedByCutover, "A cutover that cannot finish must stay visible")
        XCTAssertNil(ws.snapshot, "No workspace data may load before the cutover finished")
    }
}
