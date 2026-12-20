import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class LiveRoutineCapabilityTests: XCTestCase {
    func testCapabilityIsPerEnvironmentAndRevokedOnDisconnect() {
        let store = LiveGoatCoreClientBotSettingsStore()
        XCTAssertFalse(store.snapshot(for: "a").mobileRoutineCrud)
        _ = store.handleFrame("host_status", root: ["mobileRoutineCrud": true], environmentID: "a")
        XCTAssertTrue(store.snapshot(for: "a").mobileRoutineCrud)
        XCTAssertFalse(store.snapshot(for: "b").mobileRoutineCrud)
        _ = store.handleFrame("host_status", root: [:], environmentID: "a")
        XCTAssertFalse(store.snapshot(for: "a").mobileRoutineCrud)
        _ = store.handleFrame("host_status", root: ["mobileRoutineCrud": true], environmentID: "a")
        store.clearEnvironment("a")
        XCTAssertFalse(store.snapshot(for: "a").mobileRoutineCrud)
    }

    func testMalformedCapabilityFailsClosed() throws {
        let store = LiveGoatCoreClientBotSettingsStore()
        for json in ["{\"mobileRoutineCrud\":1}", "{\"mobileRoutineCrud\":\"true\"}", "{\"mobileRoutineCrud\":null}"] {
            let object = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any])
            _ = store.handleFrame("host_status", root: object, environmentID: "a")
            XCTAssertFalse(store.snapshot(for: "a").mobileRoutineCrud)
        }
    }
}
