import XCTest
@testable import GoatMobileiOSCore

/// Pass 7 (P7T1a-10): finishing Add Environment follows RN leaveSettingsPage (settings-navigation.ts:125-136):
/// with columns and the page first beside the Settings list, Environments replaces it; otherwise go back.
@MainActor
final class AddEnvironmentLeaveTests: XCTestCase {
    func testColumnsReplaceTheFinishedPageWithEnvironments() throws {
        let workspace = registeredAppWorkspace()
        let navigator = workspace.navigator
        navigator.usesColumns = true
        XCTAssertTrue(navigator.canOpen(.settingsEnvironments))
        XCTAssertTrue(navigator.openSettings(try XCTUnwrap(GoatRoute.settingsPageRoute(.settingsEnvironmentNew))))
        navigator.leaveSettingsPage(fallback: .settingsEnvironments)
        XCTAssertTrue(navigator.isSettingsOpen)
        XCTAssertEqual(navigator.path.map(\.name), [.settingsEnvironments])
    }

    func testPhoneAndDeeperStacksGoBack() throws {
        let workspace = registeredAppWorkspace()
        let navigator = workspace.navigator
        XCTAssertTrue(navigator.openSettings(try XCTUnwrap(GoatRoute.settingsPageRoute(.settingsEnvironmentNew))))
        navigator.leaveSettingsPage(fallback: .settingsEnvironments)
        XCTAssertEqual(navigator.path, [], "phone: back to the Settings list")

        navigator.usesColumns = true
        XCTAssertTrue(navigator.openSettings(try XCTUnwrap(GoatRoute.settingsPageRoute(.settingsEnvironments))))
        XCTAssertTrue(navigator.navigate(try XCTUnwrap(GoatRoute.settingsPageRoute(.settingsEnvironmentNew))))
        navigator.leaveSettingsPage(fallback: .settingsEnvironments)
        XCTAssertEqual(navigator.path.map(\.name), [.settingsEnvironments], "columns, pushed from Environments: back")
    }
}
