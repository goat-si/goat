import CryptoKit
import Foundation
import Security
import XCTest
@testable import GoatMobileiOSCore

private final class Mig09ScriptedKeychain: KeychainStorageBackend, @unchecked Sendable {
    private let lock = NSLock()
    private var entries: [String: Data] = [:]
    var failExplicitGroupWithStatus: OSStatus?
    var failAllWithStatus: OSStatus?

    private func storageKey(service: String, accountData: Data, genericData: Data, accessGroup: String?) -> String {
        "\(accessGroup ?? "<default>")|\(service)|\(accountData.base64EncodedString())|\(genericData.base64EncodedString())"
    }

    func copyMatching(_ query: LegacyKeychainLookupQuery) -> KeychainLookupOutcome {
        lock.withLock {
            if let status = failAllWithStatus {
                return status == errSecInteractionNotAllowed ? .interactionNotAllowed : .osError(status)
            }
            if query.accessGroup != nil, let status = failExplicitGroupWithStatus {
                return status == errSecInteractionNotAllowed ? .interactionNotAllowed : .osError(status)
            }
            let key = storageKey(
                service: query.service,
                accountData: query.accountData,
                genericData: query.genericData,
                accessGroup: query.accessGroup
            )
            return entries[key].map(KeychainLookupOutcome.found) ?? .notFound
        }
    }

    func upsert(_ item: NativeKeychainWriteItem) -> OSStatus {
        lock.withLock {
            if let status = failAllWithStatus { return status }
            if item.accessGroup != nil, let status = failExplicitGroupWithStatus { return status }
            let key = storageKey(
                service: item.service,
                accountData: item.accountData,
                genericData: item.genericData,
                accessGroup: item.accessGroup
            )
            entries[key] = item.valueData
            return errSecSuccess
        }
    }

    func addIfAbsent(_ item: NativeKeychainWriteItem) -> OSStatus {
        lock.withLock {
            if let status = failAllWithStatus { return status }
            if item.accessGroup != nil, let status = failExplicitGroupWithStatus { return status }
            let key = storageKey(
                service: item.service,
                accountData: item.accountData,
                genericData: item.genericData,
                accessGroup: item.accessGroup
            )
            if entries[key] != nil { return errSecDuplicateItem }
            entries[key] = item.valueData
            return errSecSuccess
        }
    }

    func delete(_ query: LegacyKeychainLookupQuery) -> OSStatus {
        lock.withLock {
            if let status = failAllWithStatus { return status }
            if query.accessGroup != nil, let status = failExplicitGroupWithStatus { return status }
            let key = storageKey(
                service: query.service,
                accountData: query.accountData,
                genericData: query.genericData,
                accessGroup: query.accessGroup
            )
            return entries.removeValue(forKey: key) != nil ? errSecSuccess : errSecItemNotFound
        }
    }
}

final class WaveArchIOSMig09Tests: XCTestCase {
    private func encodeBase64URL(_ bytes: [UInt8]) -> String {
        Data(bytes)
            .base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }

    private func makePenQRPayload(
        version: UInt8 = 2,
        relays: [String] = ["wss://158-180-76-7.sslip.io"],
        directIPv4: [([UInt8], UInt16)] = [],
        directIPv6: [([UInt8], UInt16)] = [],
        expiresAt: UInt32 = 1_900_000_000,
        seed: UInt8 = 0x42
    ) -> String {
        var bytes: [UInt8] = [version]
        bytes.append(contentsOf: (0..<16).map { UInt8(($0 + Int(seed)) & 0xFF) })
        bytes.append(contentsOf: [UInt8](repeating: 0x22, count: 32))
        bytes.append(contentsOf: (0..<32).map { UInt8(($0 ^ Int(seed)) & 0xFF) })
        bytes.append(UInt8((expiresAt >> 24) & 0xFF))
        bytes.append(UInt8((expiresAt >> 16) & 0xFF))
        bytes.append(UInt8((expiresAt >> 8) & 0xFF))
        bytes.append(UInt8(expiresAt & 0xFF))
        bytes.append(UInt8(relays.count))
        for relay in relays {
            let utf8 = Array(relay.utf8)
            bytes.append(UInt8(utf8.count))
            bytes.append(contentsOf: utf8)
        }
        if version == 2 {
            bytes.append(UInt8(directIPv4.count + directIPv6.count))
            for (ip, port) in directIPv4 {
                bytes.append(4)
                bytes.append(contentsOf: ip)
                bytes.append(UInt8((port >> 8) & 0xFF))
                bytes.append(UInt8(port & 0xFF))
            }
            for (ip, port) in directIPv6 {
                bytes.append(6)
                bytes.append(contentsOf: ip)
                bytes.append(UInt8((port >> 8) & 0xFF))
                bytes.append(UInt8(port & 0xFF))
            }
        }
        return encodeBase64URL(bytes)
    }

    // MARK: - 1. DPoP P-256 Signer Contract (Rust DpopSignerBridge Parity)

    func testMobileCloudDpopSignerGeneratesValidP256JwkAndVerifiableCompactES256Signature() throws {
        let backend = Mig09ScriptedKeychain()
        let storage = MobileCloudKeychainStorage(group: "U9ATA49N28.si.goat.goat2.native", backend: backend)
        let signer = MobileCloudDpopSigner(storage: storage)

        let jwk1 = try signer.publicKeyJWK()
        let jwk2 = try signer.publicKeyJWK()
        XCTAssertEqual(jwk1, jwk2, "Subsequent JWK reads must reuse persisted P-256 key")
        XCTAssertEqual(jwk1.kty, "EC")
        XCTAssertEqual(jwk1.crv, "P-256")

        let xData = try XCTUnwrap(PairingLinkParser.decodeBase64URL(jwk1.x))
        let yData = try XCTUnwrap(PairingLinkParser.decodeBase64URL(jwk1.y))
        XCTAssertEqual(xData.count, 32, "P-256 x coordinate must be 32 raw bytes")
        XCTAssertEqual(yData.count, 32, "P-256 y coordinate must be 32 raw bytes")
        XCTAssertFalse(jwk1.x.contains("="), "JWK x must be unpadded base64url")
        XCTAssertFalse(jwk1.y.contains("="), "JWK y must be unpadded base64url")

        let signingInput = Data("eyJ0eXAiOiJkcG9wK2p3dCIsImFsZyI6IkVTMjU2In0.eyJodG0iOiJQT1NUIn0".utf8)
        let rawSig = try signer.signES256(signingInput: signingInput)
        XCTAssertEqual(rawSig.count, 64, "Rust DpopSignerBridge requires exact 64-byte IEEE P1363 r||s")

        var x963 = Data([0x04])
        x963.append(xData)
        x963.append(yData)
        let publicKey = try P256.Signing.PublicKey(x963Representation: x963)
        let signature = try P256.Signing.ECDSASignature(rawRepresentation: rawSig)
        XCTAssertTrue(publicKey.isValidSignature(signature, for: signingInput))
    }

    func testMobileCloudDpopSignerFailsClosedWhenKeychainLocked() {
        let backend = Mig09ScriptedKeychain()
        backend.failAllWithStatus = errSecInteractionNotAllowed
        let storage = MobileCloudKeychainStorage(group: "U9ATA49N28.si.goat.goat2.native", backend: backend)
        let signer = MobileCloudDpopSigner(storage: storage)

        XCTAssertThrowsError(try signer.publicKeyJWK()) { error in
            XCTAssertEqual(error as? MobileLoginError, .keychainLocked)
        }
        XCTAssertThrowsError(try signer.signES256(signingInput: Data("abc".utf8))) { error in
            XCTAssertEqual(error as? MobileLoginError, .keychainLocked)
        }
    }

    // MARK: - 2. Account Room Network State Wire Contract

    func testCloudRoomNetworkStateMatchesRustPenPairingServiceAllowlist() {
        let expected: Set<String> = ["wifi", "cellular", "offline", "background", "foreground"]
        XCTAssertEqual(Set(CloudRoomNetworkState.allCases.map(\.rawValue)), expected)
    }

    // MARK: - 3. Unified QR Pairing Envelope Validation & Secret-Free Error Guarantees

    func testQRValidatorRejectsEmptyV2EnvelopeAndClassifiesIPv6TailscaleVsULA() {
        let refNow = Date(timeIntervalSince1970: 1_800_000_000)

        // v2 with 0 relays and 0 direct addresses must fail closed
        let emptyV2 = makePenQRPayload(version: 2, relays: [], directIPv4: [], directIPv6: [])
        if case .valid = QRPairingPayloadValidator.validate("goat2://pair?pen=\(emptyV2)", now: refNow) {
            XCTFail("v2 Pen envelope with neither relays nor direct addresses must be rejected")
        }

        // v2 with Tailscale IPv6 (fd7a:115c:a1e0::1) classifies as .tailscaleDirect
        let tsIPv6: [UInt8] = [0xFD, 0x7A, 0x11, 0x5C, 0xA1, 0xE0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]
        let tsPen = makePenQRPayload(version: 2, relays: [], directIPv6: [(tsIPv6, 47021)])
        switch QRPairingPayloadValidator.validate("goat2://pair?pen=\(tsPen)", now: refNow) {
        case .valid(let payload):
            XCTAssertEqual(payload.routePreview.routeKind, .tailscaleDirect)
        case .invalid(let reason):
            XCTFail("Expected valid Tailscale IPv6 Pen QR, got: \(reason)")
        }

        // v2 with non-Tailscale IPv6 ULA (fd12:3456::1) classifies as .directLAN
        let lanIPv6: [UInt8] = [0xFD, 0x12, 0x34, 0x56, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]
        let lanPen = makePenQRPayload(version: 2, relays: [], directIPv6: [(lanIPv6, 47021)])
        switch QRPairingPayloadValidator.validate("goat2://pair?pen=\(lanPen)", now: refNow) {
        case .valid(let payload):
            XCTAssertEqual(payload.routePreview.routeKind, .directLAN)
        case .invalid(let reason):
            XCTFail("Expected valid IPv6 ULA Pen QR, got: \(reason)")
        }
    }

    func testQRValidatorNeverEchoesUnlistedRelayOrDuplicateDirectAddressInErrors() {
        let refNow = Date(timeIntervalSince1970: 1_800_000_000)

        let secretRelayHost = "secret-attacker-relay-884422.example"
        let unlistedPen = makePenQRPayload(
            version: 1,
            relays: ["wss://\(secretRelayHost)"]
        )
        switch QRPairingPayloadValidator.validate("goat2://pair?pen=\(unlistedPen)", now: refNow) {
        case .valid:
            XCTFail("Unlisted relay must be rejected")
        case .invalid(let reason):
            XCTAssertFalse(reason.contains(secretRelayHost), "Error reason must never echo untrusted relay host: \(reason)")
            XCTAssertEqual(reason, "Pairing QR payload contains an invalid or disallowed Pen invite.")
        }

        // Unlisted relay containing the word "expired" must not be misclassified as an expired QR.
        let spoofedExpiredHost = "expired.attacker.example"
        let spoofedExpiredPen = makePenQRPayload(
            version: 1,
            relays: ["wss://\(spoofedExpiredHost)"]
        )
        switch QRPairingPayloadValidator.validate("goat2://pair?pen=\(spoofedExpiredPen)", now: refNow) {
        case .valid:
            XCTFail("Unlisted relay with 'expired' in host must be rejected")
        case .invalid(let reason):
            XCTAssertFalse(reason.contains(spoofedExpiredHost))
            XCTAssertEqual(reason, "Pairing QR payload contains an invalid or disallowed Pen invite.")
        }

        let dupDirectPen = makePenQRPayload(
            version: 2,
            relays: [],
            directIPv4: [([192, 168, 77, 88], 47021), ([192, 168, 77, 88], 47021)]
        )
        switch QRPairingPayloadValidator.validate("goat2://pair?pen=\(dupDirectPen)", now: refNow) {
        case .valid:
            XCTFail("Duplicate direct address must be rejected")
        case .invalid(let reason):
            XCTAssertFalse(reason.contains("192.168.77.88"), "Error reason must never echo raw direct IP: \(reason)")
        }
    }

    func testQRValidatorRejectsFractionalSecondPastExpirySkew() {
        let expiresAt: UInt32 = 1_765_000_000
        let pen = makePenQRPayload(version: 1, expiresAt: expiresAt)
        let exactBoundary = Date(timeIntervalSince1970: Double(expiresAt) + 60.0)
        let halfSecondPast = Date(timeIntervalSince1970: Double(expiresAt) + 60.5)

        if case .invalid(let reason) = QRPairingPayloadValidator.validate("goat2://pair?pen=\(pen)", now: exactBoundary) {
            XCTFail("Exact +60s boundary should be accepted: \(reason)")
        }
        if case .valid = QRPairingPayloadValidator.validate("goat2://pair?pen=\(pen)", now: halfSecondPast) {
            XCTFail("Fractional second past +60s skew must be rejected")
        }
    }

    func testCompiledRelayOriginsNormalizeForReleaseAndDevChannels() {
        for channel in [GoatPenChannel.release, .dev] {
            let origins = QRPairingPayloadValidator.compiledRelayOrigins(for: channel)
            XCTAssertFalse(origins.isEmpty)
            for origin in origins {
                XCTAssertTrue(origin.hasPrefix("wss://"), "Expected normalized wss:// origin, got \(origin)")
            }
        }
    }

    // MARK: - 4. Shared Host/Tailnet Classification Parity

    func testTailnetHostUnifiesIPv4PrivateLANAndTailscaleChecksWithoutSpoofing() {
        XCTAssertTrue(TailnetHost.isTailnet("studio.tail1234.ts.net"))
        XCTAssertTrue(TailnetHost.isTailnet("[fd7a:115c:a1e0::1]"))
        XCTAssertTrue(TailnetHost.isSharedAddressSpace("100.64.0.1"))
        XCTAssertTrue(TailnetHost.isSharedAddressSpace("100.127.255.254"))
        XCTAssertFalse(TailnetHost.isSharedAddressSpace("100.63.0.1"))
        XCTAssertFalse(TailnetHost.isSharedAddressSpace("100.128.0.1"))
        XCTAssertFalse(TailnetHost.isSharedAddressSpace("100.attacker.example"))

        XCTAssertTrue(TailnetHost.isPrivateLANIPv4("10.0.0.5"))
        XCTAssertTrue(TailnetHost.isPrivateLANIPv4("172.16.0.1"))
        XCTAssertTrue(TailnetHost.isPrivateLANIPv4("172.31.255.254"))
        XCTAssertFalse(TailnetHost.isPrivateLANIPv4("172.32.0.1"))
        XCTAssertTrue(TailnetHost.isPrivateLANIPv4("192.168.1.42"))
        XCTAssertTrue(TailnetHost.isPrivateLANIPv4("127.0.0.1"))
        XCTAssertFalse(TailnetHost.isPrivateLANIPv4("8.8.8.8"))
    }
}
