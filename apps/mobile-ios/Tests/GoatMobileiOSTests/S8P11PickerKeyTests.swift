import XCTest
@testable import GoatMobileiOSCore

/// Pass 11 P11T-03 on the routed picker sheets.
@MainActor
final class S8P11PickerKeyTests: XCTestCase {
    /// With no models at all the list says so, even on the Favorites tab (RN ThreadSettingsModelStage.tsx:36-44).
    func testNoModelsSaysNoAvailableModelsOnFavorites() {
        let state = ComposerPickerState(models: [], config: ComposerConfiguration(), stage: .models)
        XCTAssertEqual(state.activeTab, .favorites)
        XCTAssertEqual(state.emptyStateText(locale: Locale(identifier: "en")), "No available models")
    }

    /// A thread whose view model has no machine id keeps that key, so the routed sheet finds the same, loaded view
    /// model instead of making an idle one.
    func testTheRouteKeepsTheViewModelsMachineKey() async {
        let viewModel = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: TestGoatCoreClient())
        await viewModel.load()
        XCTAssertNil(viewModel.machineID)
        XCTAssertEqual(ComposerPickerNavigation.threadRef(for: viewModel).environmentId, "")
    }
}
