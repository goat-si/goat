import XCTest
@testable import GoatMobileiOSCore

/// Pass 7 (P7T1a-03): Pair machine from a tab opens Settings with Add Environment (RN openSettings,
/// BotsTabScreen.tsx:966, ThreadListFilters.tsx:470, InboxTabScreen.tsx:1609, LibraryTabScreen.tsx:718);
/// from a Settings page it pushes inside Settings (SettingsEnvironmentsRouteScreen.tsx:407).
@MainActor
final class AddEnvironmentEntryTests: XCTestCase {
    func testPairMachineFromATabOpensSettingsWithAddEnvironment() throws {
        let workspace = registeredAppWorkspace()
        workspace.navigator.selectTab(.threads)
        workspace.presentPairing()
        XCTAssertTrue(workspace.navigator.isSettingsOpen)
        XCTAssertEqual(workspace.navigator.path.map(\.name), [.settingsEnvironmentNew])
    }

    func testPairMachineFromASettingsPagePushesInsideSettings() throws {
        let workspace = registeredAppWorkspace()
        let environments = try XCTUnwrap(GoatRoute.settingsPageRoute(.settingsEnvironments))
        XCTAssertTrue(workspace.navigator.openSettings(environments))
        workspace.presentPairing()
        XCTAssertTrue(workspace.navigator.isSettingsOpen)
        XCTAssertEqual(workspace.navigator.path.map(\.name), [.settingsEnvironments, .settingsEnvironmentNew])
    }
}
