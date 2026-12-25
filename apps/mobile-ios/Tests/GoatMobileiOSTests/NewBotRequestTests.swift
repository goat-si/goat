import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// The New bot create payload. The colour on screen always goes with it, unlike RN MobileBotProfileSheet.tsx:196-197.
@MainActor
final class NewBotRequestTests: XCTestCase {
    func testCreateSendsTheColourOnScreen() async {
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
        XCTAssertEqual(sent.first?.colorHex, model.colorHex)
        XCTAssertEqual(sent.first?.machineID, "mac-studio")
    }
}
