import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// P4S4-05: with no create-bot call, Create is disabled (RN canSubmit needs manage.canCreate,
/// MobileBotCreationForm.tsx:47) instead of enabling and failing.
@MainActor
final class NewBotCreateAvailabilityTests: XCTestCase {
    private func model(canCreate: Bool) -> NewBotSheetModel {
        NewBotSheetModel(
            openedOnMachineID: "mac-studio",
            machineName: "mac-studio",
            onlineMachines: [NewBotSheetModel.MachineChoice(id: "mac-studio", name: "mac-studio")],
            takenNames: [],
            canCreate: canCreate
        )
    }

    func testCreateIsDisabledWithoutACreateCall() {
        XCTAssertFalse(model(canCreate: false).canSubmit)
        XCTAssertTrue(model(canCreate: true).canSubmit)
    }

    func testAppRoutesHaveNoCreateCallYet() {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        XCTAssertNil(BotsTabRoutes.attached(to: workspace).createBot)
    }
}
