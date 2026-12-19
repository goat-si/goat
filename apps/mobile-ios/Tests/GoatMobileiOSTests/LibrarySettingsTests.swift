import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class LibrarySettingsTests: XCTestCase {
    @MainActor
    func testNotificationPrivacyDefaultsToSafeGenericAndAppearanceUpdatesWorkspace() async {
        let client = PreviewGoatCoreClient()
        let libraryVM = LibraryViewModel()

        await libraryVM.load(using: client, identity: .preview)

        // Lock-screen default MUST strictly be safe_generic
        XCTAssertEqual(libraryVM.notificationPrivacy, .safeGeneric)
        XCTAssertEqual(libraryVM.notificationPrivacy.rawValue, "safe_generic")

        await libraryVM.updateNotificationPrivacy(.senderAndTitle, using: client)
        XCTAssertEqual(libraryVM.notificationPrivacy, .senderAndTitle)

        // Appearance update saves (the app root reads the saved appearance from SettingsPreferences).
        let saved = await libraryVM.updateAppearance(.dark, using: client)
        XCTAssertEqual(saved, .dark)
        XCTAssertEqual(saved?.colorScheme, .dark)
    }

    @MainActor
    func testClearVolatileCacheZeroesVolatileBytesWhilePreservingDurableMetadata() async {
        let client = PreviewGoatCoreClient()
        let libraryVM = LibraryViewModel()

        await libraryVM.load(using: client, identity: .preview)
        guard let before = libraryVM.settings?.storage else {
            return XCTFail("Expected storage breakdown")
        }
        XCTAssertGreaterThan(before.totalVolatileBytes, 0)
        let durableBefore = before.durableMetadataCount
        let credentialsBefore = before.pairedMachineCredentialsCount
        XCTAssertGreaterThan(durableBefore, 0)
        XCTAssertGreaterThan(credentialsBefore, 0)

        await libraryVM.clearVolatileCache(using: client)
        guard let after = libraryVM.settings?.storage else {
            return XCTFail("Expected updated storage breakdown")
        }
        XCTAssertEqual(after.totalVolatileBytes, 0)
        XCTAssertEqual(after.volatileRenderCacheBytes, 0)
        XCTAssertEqual(after.volatileMediaThumbnailBytes, 0)
        XCTAssertEqual(after.volatileOfflineThreadsBytes, 0)
        // Durable metadata & paired credentials MUST stay completely intact
        XCTAssertEqual(after.durableMetadataCount, durableBefore)
        XCTAssertEqual(after.pairedMachineCredentialsCount, credentialsBefore)
        XCTAssertEqual(libraryVM.cacheClearState, .cleared(preservedDurableCount: durableBefore))

        // Diagnostics checks
        XCTAssertEqual(libraryVM.settings?.diagnostics.bundleIdentifier, GoatAppIdentity.preview.bundleIdentifier)
        XCTAssertEqual(libraryVM.settings?.diagnostics.penChannelLabel, "RELEASE")
        XCTAssertTrue(libraryVM.settings?.diagnostics.sqliteSuspensionSummary.contains("NO_CKPT_ON_CLOSE=1") == true)
    }
}
