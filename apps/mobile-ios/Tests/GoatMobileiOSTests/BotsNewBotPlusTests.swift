import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// P5A2-03: with no paired machine RN's New bot opens Add Environment (BotsTabScreen.tsx:624-649). While that route
/// is not registered the plus is hidden; once registered it shows and pushes Add Environment. Every other state keeps
/// the plus.
final class BotsNewBotPlusTests: XCTestCase {
    private func context(hasMachine: Bool, loading: Bool = false, online: Bool = true) -> BotsNewBotContext {
        BotsNewBotContext(
            loadingCatalog: loading,
            hasMachine: hasMachine,
            syncing: false,
            activeMachineID: hasMachine ? "mac-studio" : nil,
            activeMachineName: hasMachine ? "mac-studio" : nil,
            activeMachineOnline: online
        )
    }

    func testNoMachineHidesThePlusUntilAddEnvironmentIsRegistered() {
        XCTAssertFalse(BotsNewBotGate.plusVisible(context(hasMachine: false), addEnvironmentAvailable: false))
        XCTAssertTrue(BotsNewBotGate.plusVisible(context(hasMachine: false), addEnvironmentAvailable: true))
    }

    func testOtherStatesKeepThePlus() {
        XCTAssertTrue(BotsNewBotGate.plusVisible(context(hasMachine: true), addEnvironmentAvailable: false))
        XCTAssertTrue(BotsNewBotGate.plusVisible(context(hasMachine: true, online: false), addEnvironmentAvailable: false))
        XCTAssertTrue(BotsNewBotGate.plusVisible(context(hasMachine: false, loading: true), addEnvironmentAvailable: false))
    }
}
