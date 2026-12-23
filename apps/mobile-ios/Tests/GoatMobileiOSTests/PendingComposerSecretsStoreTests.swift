import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class PendingComposerSecretsStoreTests: XCTestCase {
    private final class TestClock {
        var now = ContinuousClock.now
        func advance(_ seconds: Int) { now = now.advanced(by: .seconds(seconds)) }
    }

    private let secret = ["test", "only", "value"].joined(separator: "-")

    func testValuesSurviveAShortVisitElsewhereAndAreDroppedAfterTwoMinutes() {
        let clock = TestClock()
        let store = PendingComposerSecretsStore(retention: SecretRetention(now: { clock.now }))
        let chip = store.add(name: "API_KEY", value: secret, to: "t1")
        store.leave("t1")
        clock.advance(119)
        store.enter("t1")
        XCTAssertEqual(store.readyValue(chip.id), secret)

        store.leave("t1")
        clock.advance(60)
        store.leave("t1")
        clock.advance(61)
        store.enter("t1")
        XCTAssertNil(store.readyValue(chip.id))
        XCTAssertTrue(store.chips(in: "t1").isEmpty)
    }

    func testAKeyIsReadyOnlyAfterDispatchAndOnlyForALaterValueRequestInItsThread() {
        let store = PendingComposerSecretsStore()
        let chip = store.add(name: "API_KEY", value: secret, to: "t1")
        XCTAssertTrue(store.readySecrets(in: "t1", requestID: "new", kind: .value).isEmpty)
        store.markDispatched([chip.id], in: "t1", openRequestIDs: ["old"])
        XCTAssertEqual(store.readySecrets(in: "t1", requestID: "new", kind: .value).map(\.name), ["API_KEY"])
        XCTAssertTrue(store.readySecrets(in: "t1", requestID: "old", kind: .value).isEmpty)
        XCTAssertTrue(store.readySecrets(in: "t2", requestID: "new", kind: .value).isEmpty)
        for kind in [SecretFieldKind.login, .code, .card] {
            XCTAssertTrue(store.readySecrets(in: "t1", requestID: "new", kind: kind).isEmpty)
        }
        store.remove(chip.id, from: "t1")
        XCTAssertNil(store.readyValue(chip.id))
    }

    func testAChipAddedDuringASendStaysInTheComposer() {
        let store = PendingComposerSecretsStore()
        let first = store.add(name: "A", value: secret, to: "t1")
        let second = store.add(name: "A", value: secret, to: "t1")
        XCTAssertEqual(second.name, "A_2")
        store.markDispatched([first.id], in: "t1", openRequestIDs: [])
        XCTAssertEqual(store.chips(in: "t1").map(\.name), ["A_2"])
    }

    func testNothingPrintsOrPersistsTheValue() throws {
        let store = PendingComposerSecretsStore()
        let chip = store.add(name: "API_KEY", value: secret, to: "t1")
        var dumped = ""
        dump(SecretBytes(secret), to: &dumped)
        dump(SecretRequestForm(value: secret), to: &dumped)
        for text in [dumped, "\(chip)", "\(SecretBytes(secret))", "\(SecretRequestForm(value: secret))", chip.messageToken] {
            XCTAssertFalse(text.contains(secret), text)
        }
        XCTAssertEqual(chip.messageToken, "[secret:API_KEY]")
        let defaults = UserDefaults.standard.dictionaryRepresentation().values.map { "\($0)" }.joined()
        XCTAssertFalse(defaults.contains(secret))
    }

    func testRequestFormsFollowTheSameLimit() {
        let clock = TestClock()
        let store = SecretRequestDraftStore(retention: SecretRetention(now: { clock.now }))
        store.setForm(SecretRequestForm(value: secret), scope: "t1", requestID: "r1")
        store.leave("t1")
        clock.advance(30)
        store.enter("t1")
        XCTAssertEqual(store.form(scope: "t1", requestID: "r1").value, secret)
        XCTAssertEqual(store.form(scope: "t1", requestID: "r2").value, "")
        store.keepOnly([], in: "t1")
        XCTAssertEqual(store.form(scope: "t1", requestID: "r1").value, "")
        store.setForm(SecretRequestForm(value: secret), scope: "t1", requestID: "r1")
        store.leave("t1")
        clock.advance(120)
        store.expireIfDue("t1")
        XCTAssertEqual(store.form(scope: "t1", requestID: "r1").value, "")
    }
}
