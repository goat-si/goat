import XCTest
@testable import GoatMobileiOSCore

final class RemoteVaultTests: XCTestCase {
    private let site = "https://deploy.example"
    private var item: [String: Any] {
        ["itemId": "sec_1", "label": "DEPLOY_KEY", "canonicalOrigin": site, "kind": "secret", "hostId": "node-a",
         "hostName": "Mac Studio", "updatedAt": "2026-12-24T00:00:00Z", "allowCrossMachineAutoTransfer": false]
    }

    private func parse(_ items: [[String: Any]]) -> [RemoteVaultItem] {
        RemoteVaultItem.parse(["remoteVault": ["items": items]], origin: site)
    }

    func testReadsNameAndPlace() {
        let expected = RemoteVaultItem(id: "sec_1", label: "DEPLOY_KEY", origin: site, hostID: "node-a", hostName: "Mac Studio")
        XCTAssertEqual(parse([item]), [expected])
        XCTAssertEqual(RemoteVaultItem.parse(["value": ["remoteVault": ["items": [item]]]], origin: site), [expected])
        XCTAssertEqual(parse(Array(repeating: item, count: 40)).count, 16)
    }

    func testDropsAnythingElse() {
        let changes: [[String: Any]] = [
            ["value": "canary"], ["username": "alice"], ["ciphertext": "x"], ["canonicalOrigin": "https://deploy.example:8443"],
            ["kind": "login"], ["hostId": " "], ["label": 5],
        ]
        for change in changes { XCTAssertEqual(parse([item.merging(change) { $1 }]), [], "\(change.keys)") }
        XCTAssertEqual(RemoteVaultItem.parse(nil, origin: site), [])
        XCTAssertEqual(RemoteVaultItem.parse(["remoteVault": ["items": "x"]], origin: site), [])
    }

    func testOnlyOneValueCanBeSent() {
        XCTAssertTrue(RemoteVaultItem.maySend(kind: .value))
        for kind in [SecretFieldKind.login, .code, .card] { XCTAssertFalse(RemoteVaultItem.maySend(kind: kind)) }
        XCTAssertTrue(RemoteVaultItem.mayHelp(kind: .login, delivery: nil, origin: site))
        XCTAssertFalse(RemoteVaultItem.mayHelp(kind: .code, delivery: nil, origin: site))
        XCTAssertFalse(RemoteVaultItem.mayHelp(kind: .value, delivery: "file", origin: site))
        XCTAssertFalse(RemoteVaultItem.mayHelp(kind: .value, delivery: nil, origin: nil))
    }

    func testWireShapeOfTheActions() throws {
        let item = try XCTUnwrap(parse([item]).first)
        XCTAssertEqual(RemoteVaultAction.runThere(item).payload as NSDictionary, [
            "type": "run_there", "vaultHost": ["nodeId": "node-a", "name": "Mac Studio"], "itemId": "sec_1",
        ])
        XCTAssertEqual(RemoteVaultAction.sendOnce(item).payload as NSDictionary, [
            "type": "transfer_once", "vaultHost": ["nodeId": "node-a", "name": "Mac Studio"], "itemId": "sec_1", "canonicalOrigin": site,
        ])
    }

    func testALostAnswerDoesNotClaimThatNothingWasSent() {
        func failure(_ reason: String) -> RemoteVaultFailure { RemoteVaultFailure(LiveStructuredRPCError(reason: reason, message: "")) }
        XCTAssertEqual(failure("approve_on_vault_host"), .approveThere)
        XCTAssertEqual(failure("already_answered"), .requestClosed)
        XCTAssertEqual(failure("peer_unreachable"), .failed)
        XCTAssertEqual(RemoteVaultFailure(CancellationError()), .unknown)
        let ko = Locale(identifier: "ko")
        XCTAssertFalse(SecretVaultL10n.remoteVault(.unknown, host: "A", machine: "B", locale: ko).contains("보내지 않았어요"))
        XCTAssertEqual(SecretVaultL10n.remoteVaultSaved(host: "Mac Studio", machine: "Linux B", locale: ko),
                       "이 항목은 Mac Studio에 저장돼 있어요. 지금 작업은 Linux B에서 하고 있어요.")
    }

    func testOnlyAHostThatSaysSoIsAsked() {
        let hosts = RemoteVaultHosts()
        hosts.record(["type": "host_status", "remoteVault": true], environmentID: "a")
        hosts.record(["type": "host_status"], environmentID: "b")
        hosts.record(["type": "cards", "remoteVault": true], environmentID: "c")
        XCTAssertEqual(["a", "b", "c"].map(hosts.supports), [true, false, false])
        hosts.record(["type": "host_status"], environmentID: "a")
        XCTAssertFalse(hosts.supports("a"))
    }
}
