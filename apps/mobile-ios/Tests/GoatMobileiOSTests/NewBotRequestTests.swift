import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// The New bot create payload follows RN MobileBotProfileSheet.tsx:191-200.
@MainActor
final class NewBotRequestTests: XCTestCase {
    func testCreateSendsNoColourWhenColourEditingIsOff() async {
        let model = NewBotSheetModel(
            openedOnMachineID: "mac-studio",
            machineName: "mac-studio",
            onlineMachines: [NewBotSheetModel.MachineChoice(id: "mac-studio", name: "mac-studio")],
            takenNames: []
        )
        var sent: [NewBotRequest] = []
        let outcome = await model.submit(using: { request in
            sent.append(request)
            return BotCreateResult(botID: "bot-new", machineID: request.machineID, sessionThreadID: nil)
        })
        guard case .success = outcome else { return XCTFail("create should succeed") }
        XCTAssertEqual(sent.count, 1)
        XCTAssertNil(sent.first?.colorHex)
        XCTAssertEqual(sent.first?.machineID, "mac-studio")
    }
}
