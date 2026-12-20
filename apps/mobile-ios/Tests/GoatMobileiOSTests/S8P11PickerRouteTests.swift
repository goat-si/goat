import XCTest
@testable import GoatMobileiOSCore

/// Pass 11 P11T-02: RN ThreadModelPicker is the catalog alone; back and a pick both close it
/// (ThreadSettingsSheet.tsx:53-62).
@MainActor
final class S8P11PickerRouteTests: XCTestCase {
    func testTheModelPickerRouteIsTheCatalogAlone() {
        XCTAssertEqual(ComposerPickerRouteView.mode(for: .models), .catalog)
        XCTAssertEqual(ComposerPickerRouteView.mode(for: .effort), .twoStage)
        XCTAssertFalse(ComposerPickerSheetMode.catalog.showsCollapse)
        XCTAssertTrue(ComposerPickerSheetMode.catalog.closesOnModelPick)
        XCTAssertTrue(ComposerPickerSheetMode.twoStage.showsCollapse)
        XCTAssertFalse(ComposerPickerSheetMode.twoStage.closesOnModelPick)
    }
}
