import CryptoKit
import Foundation
import XCTest
@testable import GoatMobileiOSCore

private struct SoftwareEnvelopeSigner: SecretEnvelopeSigning {
    let key = Curve25519.Signing.PrivateKey()
    func publicKey() async throws -> Data { key.publicKey.rawRepresentation }
    func sign(_ message: Data) async throws -> Data { try key.signature(for: message) }
}

final class SecretEnvelopeSignerTests: XCTestCase {
    func testEncodingPresentAbsentAndEmpty() {
        let encoded = SecretEnvelopeEncoding.encode(purpose: "p", fields: [Data([42]), nil, Data()])
        XCTAssertEqual(Array(encoded), [0, 0, 0, 1, 112, 1, 1, 0, 0, 0, 1, 42, 2, 0, 0, 0, 0, 0, 3, 1, 0, 0, 0, 0])
    }

    func testSignatureBindsFields() async throws {
        let signer = SoftwareEnvelopeSigner()
        let message = SecretEnvelopeEncoding.encode(purpose: SecretEnvelopeEncoding.devicePurpose, fields: [Data([1])])
        let changed = SecretEnvelopeEncoding.encode(purpose: SecretEnvelopeEncoding.devicePurpose, fields: [Data([2])])
        let key = try Curve25519.Signing.PublicKey(rawRepresentation: await signer.publicKey())
        let signature = try await signer.sign(message)
        XCTAssertTrue(key.isValidSignature(signature, for: message))
        XCTAssertFalse(key.isValidSignature(signature, for: changed))
    }
}
