#if canImport(GoatClientCore)
import CryptoKit
import XCTest
@testable import GoatMobileiOSCore

/// The same answers through the shared Rust code, with the vector that the host's own tests use.
final class SecretSealingCoreTests: XCTestCase {
    private static let now: Int64 = 1_797_900_000_000
    private let sealing = RustSecretSealing()

    private func vector() throws -> [String: Any] {
        let url = URL(fileURLWithPath: #filePath).resolvingSymlinksInPath().deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().appendingPathComponent("crates/goat2-pen-proto/src/secret_seal/vector_v1.json")
        return try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
    }

    private func bytes(_ hex: Any?) throws -> Data {
        let text = Array(try XCTUnwrap(hex as? String))
        return Data(stride(from: 0, to: text.count, by: 2).compactMap { UInt8(String(text[$0...$0 + 1]), radix: 16) })
    }

    private func facts(_ vector: [String: Any], request: String? = nil, now: Int64 = now) throws -> SecretOfferFacts {
        func b64(_ field: String) throws -> String { QrApprovalCrypto.encodeBase64URL(try bytes(vector[field])) }
        func text(_ field: String) throws -> String { try XCTUnwrap(vector[field] as? String) }
        let offer: [String: Any] = [
            "meta": ["version": 1, "suite": try text("suite"), "hostId": try text("hostId"), "threadId": try text("threadId"), "requestId": try text("requestId"),
                     "kind": try text("kind"), "canonicalOrigin": try text("canonicalOrigin"), "expiresAt": try XCTUnwrap(vector["expiresAt"]), "intakePub": try b64("intakePub")] as [String: Any],
            "hostSignPub": try b64("hostSignPub"), "hostSig": try b64("hostSig"),
        ]
        return SecretOfferFacts(offerJSON: LiveGoatCoreClientProjections.encodeJSON(offer), threadID: try text("threadId"), requestID: try request ?? text("requestId"),
                                kind: try text("kind"), delivery: nil, origin: try text("canonicalOrigin"), nowMs: now)
    }

    private struct Signer: SecretApprovalSigning {
        let key = Curve25519.Signing.PrivateKey()
        func publicKey() async throws -> Data { key.publicKey.rawRepresentation }
        func sign(_ message: Data) async throws -> Data { try key.signature(for: message) }
    }

    func testARealOfferIsSealedSignedAndWiped() async throws {
        let vector = try vector(), host = try XCTUnwrap(vector["hostId"] as? String)
        let offer = try sealing.verify(try facts(vector), pinnedNodeID: host)
        let signer = Signer(), plain = try SealedSecretSender.plain(for: InboxSecretSubmission(value: sealedCanary), kind: .value)
        let sender = SealedSecretSender(signer: signer, nowMs: { Self.now })
        let envelope = try await sender.envelope(plain, ticket: SealedAnswerTicket(offer: offer, deviceID: "dev_1"))
        XCTAssertTrue(plain.isWiped)
        XCTAssertFalse(envelope.contains(sealedCanary))
        let fields = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(envelope))
        XCTAssertEqual(fields["deviceId"] as? String, "dev_1")
        XCTAssertEqual((fields["meta"] as? [String: Any])?["hostId"] as? String, host)
        XCTAssertEqual(QrApprovalCrypto.decodeBase64URL(try XCTUnwrap(fields["deviceSig"] as? String))?.count, 64)
    }

    func testASubstitutedOfferIsRefused() throws {
        let vector = try vector(), host = try XCTUnwrap(vector["hostId"] as? String)
        XCTAssertThrowsError(try sealing.verify(try facts(vector), pinnedNodeID: "another")) { XCTAssertEqual($0 as? SecretSealingError, .wrongMachine) }
        XCTAssertThrowsError(try sealing.verify(try facts(vector, request: "req_2"), pinnedNodeID: host)) { XCTAssertEqual($0 as? SecretSealingError, .wrongRequest) }
        XCTAssertThrowsError(try sealing.verify(try facts(vector, now: Self.now + 600_000), pinnedNodeID: host)) { XCTAssertEqual($0 as? SecretSealingError, .expired) }
        var forged = vector
        forged["hostSig"] = String(repeating: "00", count: 64)
        XCTAssertThrowsError(try sealing.verify(try facts(forged), pinnedNodeID: host)) { XCTAssertEqual($0 as? SecretSealingError, .refused) }
    }

    func testAWrongSignatureNeverMakesAnEnvelope() async throws {
        struct Wrong: SecretApprovalSigning {
            func publicKey() async throws -> Data { Signer().key.publicKey.rawRepresentation }
            func sign(_ message: Data) async throws -> Data { Data(repeating: 1, count: 64) }
        }
        let vector = try vector()
        let offer = try sealing.verify(try facts(vector), pinnedNodeID: try XCTUnwrap(vector["hostId"] as? String))
        let plain = try SealedSecretSender.plain(for: InboxSecretSubmission(value: sealedCanary), kind: .value)
        do {
            _ = try await SealedSecretSender(signer: Wrong(), nowMs: { Self.now }).envelope(plain, ticket: SealedAnswerTicket(offer: offer, deviceID: "d"))
            XCTFail("sealed")
        } catch { XCTAssertEqual(error as? SealedAnswerError, .notSealed) }
    }

    func testNoFieldMayHoldAReference() {
        let path = " OP://canary/item/field"
        let login = { InboxSecretSubmission(username: $0, password: $1, authenticatorKey: $2) }
        for submission in [login(path, "x", nil), login("x", path, nil), login("x", "x", path)] {
            XCTAssertThrowsError(try SealedSecretSender.plain(for: submission, kind: .login)) { XCTAssertEqual($0 as? SealedAnswerError, .referenceRefused) }
        }
        XCTAssertThrowsError(try SealedSecretSender.plain(for: InboxSecretSubmission(value: path), kind: .value)) { XCTAssertEqual($0 as? SealedAnswerError, .referenceRefused) }
        XCTAssertNoThrow(try SealedSecretSender.plain(for: login("x", "x", nil), kind: .login))
    }

    func testTheSharedRuleAgreesWithTheTestDouble() {
        let target = MachineKeys(environmentID: "e", nodeID: "n", noisePubB64: testKey(1))!, fake = FakeSealing()
        let hubs = [nil, MachineKeys(environmentID: "h", nodeID: "hn", noisePubB64: testKey(2))!, MachineKeys(environmentID: "e", nodeID: "hn", noisePubB64: testKey(2))!,
                    MachineKeys(environmentID: "h", nodeID: "n", noisePubB64: testKey(2))!]
        for keys in [target, MachineKeys(environmentID: "x", nodeID: "n", noisePubB64: testKey(1))!, MachineKeys(environmentID: "e", nodeID: "x", noisePubB64: testKey(1))!,
                     MachineKeys(environmentID: "e", nodeID: "n", noisePubB64: testKey(3))!] {
            for source in MachinePinSource.allCases {
                let pin = MachinePinEntry(keys: keys, source: source, confirmedName: "x")
                for hub in hubs { XCTAssertEqual(sealing.isValid(pin, target: target, hub: hub), fake.isValid(pin, target: target, hub: hub)) }
            }
        }
    }

    func testACheckRefusesOtherKeys() throws {
        let sign = Curve25519.Signing.PrivateKey().publicKey.rawRepresentation
        let opened = MachineCheckOpened(runID: "r", hostSignPubB64: QrApprovalCrypto.encodeBase64URL(sign), hostNoisePubB64: testKey(1), commitB64: testKey(4), expiresAtMs: 0)
        let saved = MachineKeys(environmentID: "e", nodeID: "another", noisePubB64: testKey(1))!
        XCTAssertThrowsError(try sealing.startCheck(opened, saved: saved, sessionNoisePubB64: testKey(1), phoneNoisePubB64: testKey(5), nowMs: 0)) {
            XCTAssertEqual($0 as? MachineCheckFailure, .otherMachine)
        }
    }
}
#endif
