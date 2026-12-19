import XCTest
@testable import GoatMobileiOSCore

/// Keeper walk of trunk bcd45dae60 (iPhone 17e): the composer model pill opened a blank routed sheet. The routed
/// picker is `ComposerModelPickerSheet`, which sizes its own sheet (the compact effort height, then large for the
/// models, RN ThreadSettingsStages.tsx:45-49); the host's fit-to-contents sizing pinned the presented
/// NavigationStack to its ideal height, which UIKit's stack does not have, so nothing drew.
final class S8PickerSheetSizingTests: XCTestCase {
    func testThePickerRoutesSizeTheirOwnSheet() {
        for name in [GoatRouteName.threadSettingsSheet, .threadModelPicker, .newTaskThreadSettings, .newTaskModelPicker] {
            XCTAssertEqual(GoatSheetSizing.sizing(for: name), .content, "\(name) must not get the host's detents")
        }
    }

    func testOtherSheetsKeepTheHostsDetents() {
        XCTAssertEqual(GoatSheetSizing.sizing(for: .threadQueue), .host)
        XCTAssertEqual(GoatSheetSizing.sizing(for: .gitOverview), .host)
        // The route table still says what RN says.
        XCTAssertEqual(GoatRouteName.threadSettingsSheet.presentation, .formSheet(detents: [.fitToContents], grabberVisible: true))
    }
}
