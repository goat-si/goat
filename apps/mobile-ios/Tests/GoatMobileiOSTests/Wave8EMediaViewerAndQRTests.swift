import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers
import XCTest
@testable import GoatMobileiOSCore

final class Wave8EMediaViewerAndQRTests: XCTestCase {
    // MARK: - Helpers

    private func encodeBase64URL(_ bytes: [UInt8]) -> String {
        Data(bytes)
            .base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }

    /// Builds a protocol-valid Pen pairing binary envelope matching `packages/pen-protocol/src/client/pairing.ts`.
    private func makeValidPenQRPayload(
        version: UInt8 = 1,
        relays: [String] = ["wss://158-180-76-7.sslip.io"],
        directIPv4: [([UInt8], UInt16)] = [],
        secretSeed: UInt8 = 0x5A,
        expiresAt: UInt32 = 1_900_000_000,
        zeroServerKey: Bool = false,
        trailingGarbage: [UInt8] = []
    ) -> String {
        var bytes: [UInt8] = []
        bytes.append(version) // version
        bytes.append(contentsOf: (0..<16).map { UInt8(($0 + Int(secretSeed)) & 0xFF) }) // 16-byte nodeId
        bytes.append(contentsOf: [UInt8](repeating: zeroServerKey ? 0x00 : 0x33, count: 32)) // 32-byte serverNoisePub
        bytes.append(contentsOf: (0..<32).map { UInt8(($0 ^ Int(secretSeed)) & 0xFF) }) // 32-byte secret
        // 4-byte expiresAt (big-endian Unix seconds)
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
            bytes.append(UInt8(directIPv4.count))
            for (ip, port) in directIPv4 {
                bytes.append(4) // IPv4 family
                bytes.append(contentsOf: ip)
                bytes.append(UInt8((port >> 8) & 0xFF))
                bytes.append(UInt8(port & 0xFF))
            }
        }
        bytes.append(contentsOf: trailingGarbage)
        return encodeBase64URL(bytes)
    }

    private func makeDraft(
        id: String,
        fileName: String = "photo.jpg",
        mimeType: String = "image/jpeg",
        byteCount: Int = 1024,
        contentDigest: String? = nil
    ) -> PhotoAttachmentDraft {
        PhotoAttachmentDraft(
            id: id,
            fileName: fileName,
            mimeType: mimeType,
            byteCount: byteCount,
            pixelWidth: 800,
            pixelHeight: 600,
            contentDigest: contentDigest ?? "digest-\(id)",
            thumbnailData: Data([0xFF, 0xD8, 0xFF]),
            compressedData: Data(repeating: 0xAB, count: max(0, min(byteCount, 64))),
            localURI: "file:///tmp/\(id).jpg"
        )
    }

    private func makeSyntheticPNGData(width: Int, height: Int) throws -> Data {
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        let bitmapInfo = CGImageAlphaInfo.premultipliedLast.rawValue
        guard let context = CGContext(
            data: nil,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: width * 4,
            space: colorSpace,
            bitmapInfo: bitmapInfo
        ) else {
            throw XCTSkip("Could not create CGContext")
        }
        context.setFillColor(red: 0.12, green: 0.14, blue: 0.18, alpha: 1.0)
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        context.setFillColor(red: 0.90, green: 0.92, blue: 0.95, alpha: 1.0)
        context.fill(CGRect(x: width / 4, y: height / 4, width: width / 2, height: height / 2))

        guard let cgImage = context.makeImage() else {
            throw XCTSkip("Could not create CGImage")
        }
        let mutableData = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(
            mutableData,
            UTType.png.identifier as CFString,
            1,
            nil
        ) else {
            throw XCTSkip("Could not create PNG destination")
        }
        CGImageDestinationAddImage(destination, cgImage, nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        return mutableData as Data
    }

    // MARK: - 2. QR Pairing Payload Validator, Redaction & Deduplication Tests

    func testQRPairingValidatorAcceptsValidGoatAndTrustedHTTPSLinks() {
        let validPenV1 = makeValidPenQRPayload(version: 1, secretSeed: 0x11)
        let validPenV2LAN = makeValidPenQRPayload(
            version: 2,
            relays: [],
            directIPv4: [([192, 168, 1, 42], 47021)],
            secretSeed: 0x22
        )
        let validPenV2TS = makeValidPenQRPayload(
            version: 2,
            relays: ["wss://158-180-76-7.sslip.io"],
            directIPv4: [([100, 84, 12, 9], 47021)],
            secretSeed: 0x33
        )

        let validCases: [(String, String, ConnectionRouteKind)] = [
            ("goat://pair?pen=\(validPenV1)", "goat", .penRelay),
            ("goat2://pair?pen=\(validPenV1)", "goat2", .penRelay),
            ("  goat2-dev://pair?pen=\(validPenV2LAN) \n", "goat2-dev", .directLAN),
            ("goat2://pair?pen=\(validPenV2TS)", "goat2", .tailscaleDirect),
            ("goat2-native://pair?host=192.168.1.42:47021&token=tok_lan_secret_123456", "goat2-native", .directLAN),
            ("goat2-native-dev://pair?host=100.84.12.9:47021&token=tok_ts_secret_987654", "goat2-native-dev", .tailscaleDirect),
            ("goat2-native://pair/mac-studio.local", "goat2-native", .directLAN),
            ("https://pair.goat.si/pair?pen=\(validPenV1)", "https", .penRelay),
            ("https://mac-studio.tailnet.ts.net/pair?token=tok_ts_https_secret", "https", .tailscaleDirect),
            ("https://192.168.1.50:47021/pair?token=tok_lan_https_secret", "https", .directLAN),
        ]

        for (raw, expectedScheme, expectedRoute) in validCases {
            let result = QRPairingPayloadValidator.validate(raw)
            switch result {
            case .valid(let payload):
                XCTAssertEqual(payload.scheme, expectedScheme, "Unexpected scheme for \(raw)")
                XCTAssertEqual(payload.routePreview.routeKind, expectedRoute, "Unexpected route for \(raw)")
            case .invalid(let reason):
                XCTFail("Expected valid pairing link for \(raw), got invalid: \(reason)")
            }
        }
    }

    func testQRPairingValidatorRejectsArbitraryAndMaliciousURLs() {
        let validPen = makeValidPenQRPayload(version: 1, secretSeed: 0x44)
        let sixBytePen = encodeBase64URL([1, 2, 3, 4, 5, 6])
        let oversized384BytePen = encodeBase64URL([UInt8](repeating: 0x2A, count: 384))
        let zeroKeyPen = makeValidPenQRPayload(version: 1, secretSeed: 0x45, zeroServerKey: true)
        let publicIPPen = makeValidPenQRPayload(
            version: 2,
            relays: [],
            directIPv4: [([8, 8, 8, 8], 47021)],
            secretSeed: 0x46
        )
        let trailingBytePen = makeValidPenQRPayload(version: 1, secretSeed: 0x47, trailingGarbage: [0xFF])
        let unlistedRelayPen = makeValidPenQRPayload(
            version: 1,
            relays: ["wss://unlisted-relay.attacker.example"],
            secretSeed: 0x48
        )
        let expiredAt: UInt32 = 1_765_000_000
        let expiringPen = makeValidPenQRPayload(
            version: 1,
            secretSeed: 0x49,
            expiresAt: expiredAt
        )

        let invalidPayloads = [
            "",
            "   \n\t  ",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "data:text/html,<script>alert(1)</script>",
            "tel:+15551234567",
            "http://192.168.1.42:47021/pair?token=cleartext_not_allowed",
            "http://pair.goat.si/pair?pen=\(validPen)",
            "https://evil.example/pair?token=stolen_token_123",
            "https://google.com/search?q=goat",
            "https://pair.goat.si/login?token=wrong_path",
            "https://pair.goat.si/pair",
            "https://pair.goat.si/pair?pen=",
            "https://user:pass@pair.goat.si/pair?pen=\(validPen)",
            "goat://user:pass@pair?pen=\(validPen)",
            "goat://settings?open=1",
            "goat2:/pairing-other?code=123456",
            "goat2:/pairfoo?code=123456",
            "goat2://pair",
            "goat2://pair?pen=",
            "goat2://pair?pen=short",
            "goat2://pair?pen=\(sixBytePen)",
            "goat2://pair?pen=\(oversized384BytePen)",
            "goat2://pair?pen=\(zeroKeyPen)",
            "goat2://pair?pen=\(publicIPPen)",
            "goat2://pair?pen=\(trailingBytePen)",
            "goat2://pair?pen=\(unlistedRelayPen)",
            "goat2://pair?pen=abc+def=",
            "goat2://pair?pen=\(validPen)&extra=1",
            "goat2://pair?pen=\(validPen)#frag",
            "goat2://pair?pen=\(validPen)&pen=\(validPen)",
            "goat2://pair?token=",
            "goat2://pair?host=192.168.1.42&token=%20%20",
            "https://pair.goat.si/pair?token=aaa&token=bbb",
            "https://pair.goat.si/pair?token=%20",
            "goat2://pair?host=192.168.1.42%0a&token=abc",
            "https://pair.goat.si/pair?token=abc%0d%0a",
            "t3code://pair?pen=\(validPen)",
            "goat2-beta://pair?pen=\(validPen)",
            "goat2://pair?pen=abc\ninjected",
            "goat2://pair?pen=" + String(repeating: "a", count: 5000),
            String(repeating: " ", count: 5000) + "goat2://pair?pen=\(validPen)",
        ]

        let refNow = Date(timeIntervalSince1970: 1_800_000_000)
        for raw in invalidPayloads {
            let result = QRPairingPayloadValidator.validate(raw, now: refNow)
            if case .valid = result {
                XCTFail("Validator MUST reject malicious/invalid QR payload: \(raw.prefix(64))")
            }
        }

        // Expiry boundary matches pairing.ts:361-362 (60s skew accepted, 61s past expiry rejected)
        let expiryURL = "goat2://pair?pen=\(expiringPen)"
        let withinSkew = Date(timeIntervalSince1970: Double(expiredAt) + 60)
        let pastSkew = Date(timeIntervalSince1970: Double(expiredAt) + 61)
        if case .invalid(let reason) = QRPairingPayloadValidator.validate(expiryURL, now: withinSkew) {
            XCTFail("Expected QR within 60s skew to be accepted, got: \(reason)")
        }
        if case .valid = QRPairingPayloadValidator.validate(expiryURL, now: pastSkew) {
            XCTFail("Validator MUST reject QR at expiresAt + 61s")
        }

        // Unlisted relay must not latch scanner state
        var scanner = LiveQRScannerState()
        if case .rejected = scanner.processScannedString("goat2://pair?pen=\(unlistedRelayPen)", now: refNow) {
            XCTAssertFalse(scanner.isLatched)
        } else {
            XCTFail("Scanner MUST reject unlisted relay without latching")
        }
        if case .rejected = scanner.processScannedString(expiryURL, now: pastSkew) {
            XCTAssertFalse(scanner.isLatched)
        } else {
            XCTFail("Scanner MUST reject expired QR without latching")
        }

        // Strict host-based route inference must not be fooled by substring spoofing
        if case .valid(let spoofedTS) = QRPairingPayloadValidator.validate(
            "goat2-native://pair?host=100.attacker.example&token=tok_test_123"
        ) {
            XCTAssertEqual(spoofedTS.routePreview.routeKind, .penRelay)
        } else {
            XCTFail("Expected valid custom scheme payload with hostname")
        }
        if case .valid(let spoofedLAN) = QRPairingPayloadValidator.validate(
            "goat2-native://pair?host=my-10.attacker.example&token=tok_test_123"
        ) {
            XCTAssertEqual(spoofedLAN.routePreview.routeKind, .penRelay)
        } else {
            XCTFail("Expected valid custom scheme payload with hostname")
        }
    }

    func testQRPairingDiagnosticsAndDescriptionsNeverLeakTokens() {
        let secretToken = "tok_live_SUPERSECRET_99887766"
        let secretPen = makeValidPenQRPayload(version: 1, secretSeed: 0x77)
        let secretJWT = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ1c2VyMTIzIn0.signature_secret_777"
        let secretFragment = "frag_secret_445566"
        let secretInParamName = "syntheticSecretKeyName_884422"

        let samples = [
            "goat2-native://pair?host=192.168.1.42:47021&token=\(secretToken)&\(secretInParamName)=1#\(secretFragment)",
            "goat2://pair?pen=\(secretPen)",
            "https://pair.goat.si/pair?token=\(secretJWT)&code=998877#\(secretFragment)",
        ]

        for raw in samples {
            guard case .valid(let validated) = QRPairingPayloadValidator.validate(raw) else {
                return XCTFail("Expected valid payload for redaction test")
            }

            let diagnosticSurfaces = [
                validated.redactedSummary,
                String(describing: validated),
                String(reflecting: validated),
                validated.deduplicationKey,
            ]

            for surface in diagnosticSurfaces {
                XCTAssertFalse(surface.contains(secretToken), "Token leaked in: \(surface)")
                XCTAssertFalse(surface.contains(secretPen), "Pen payload leaked in: \(surface)")
                XCTAssertFalse(surface.contains(secretJWT), "JWT leaked in: \(surface)")
                XCTAssertFalse(surface.contains(secretFragment), "Fragment leaked in: \(surface)")
                XCTAssertFalse(surface.contains(secretInParamName), "Arbitrary query key leaked in: \(surface)")
                XCTAssertFalse(surface.contains("998877"), "Code leaked in: \(surface)")
                // The key is a digest that is never shown, and the detector takes every long hex text for a secret.
                XCTAssertFalse(
                    surface != validated.deduplicationKey && DiagnosticsRedactor.containsResidualSecret(surface),
                    "Residual secret pattern detected in: \(surface)"
                )
            }
        }

        // Rejected payload containing a secret must ALSO never echo the secret in its error message
        let rejectedWithSecret = "https://evil.example/pair?token=\(secretToken)&jwt=\(secretJWT)"
        if case .invalid(let reason) = QRPairingPayloadValidator.validate(rejectedWithSecret) {
            XCTAssertFalse(reason.contains(secretToken))
            XCTAssertFalse(reason.contains(secretJWT))
            XCTAssertFalse(DiagnosticsRedactor.containsResidualSecret(reason))
        } else {
            XCTFail("Expected invalid result for untrusted host")
        }
    }

    func testLiveQRScannerSingleFireLatchAndDuplicateDeduplication() {
        var scanner = LiveQRScannerState(cooldownInterval: 3.0)
        let t0 = Date(timeIntervalSince1970: 1_765_000_000)

        let penA = makeValidPenQRPayload(version: 1, secretSeed: 0xA1)
        let penB = makeValidPenQRPayload(version: 1, secretSeed: 0xB2)
        let qr1 = "goat2://pair?pen=\(penA)"
        let qr1LegacyScheme = "goat://pair?pen=\(penA)"
        let qr2 = "goat2://pair?pen=\(penB)"

        // First valid scan fires once and latches
        if case .accepted(let payload) = scanner.processScannedString(qr1, now: t0) {
            XCTAssertEqual(payload.scheme, "goat2")
        } else {
            return XCTFail("Expected first scan to be accepted")
        }
        XCTAssertTrue(scanner.isLatched)
        XCTAssertEqual(scanner.acceptedCount, 1)

        // Repeated frame while latched is ignored (single-fire guarantee)
        XCTAssertEqual(
            scanner.processScannedString(qr1, now: t0.addingTimeInterval(0.1)),
            .ignoredAlreadyLatched
        )
        // Even a different QR while latched does not double-fire
        XCTAssertEqual(
            scanner.processScannedString(qr2, now: t0.addingTimeInterval(0.2)),
            .ignoredAlreadyLatched
        )
        XCTAssertEqual(scanner.acceptedCount, 1)
        XCTAssertEqual(scanner.ignoredDuplicateCount, 2)

        // Unlocking for rescan still deduplicates the same invite within cooldown (even across goat:// vs goat2://)
        scanner.armForRescan()
        XCTAssertFalse(scanner.isLatched)
        XCTAssertEqual(
            scanner.processScannedString(qr1LegacyScheme, now: t0.addingTimeInterval(1.0)),
            .ignoredDuplicate
        )

        // Different invite is accepted immediately once armed
        if case .accepted = scanner.processScannedString(qr2, now: t0.addingTimeInterval(1.1)) {
            XCTAssertEqual(scanner.acceptedCount, 2)
        } else {
            XCTFail("Expected distinct QR invite to be accepted once re-armed")
        }

        // Same invite accepted again only after cooldown expires
        scanner.armForRescan()
        if case .accepted = scanner.processScannedString(qr2, now: t0.addingTimeInterval(5.0)) {
            XCTAssertEqual(scanner.acceptedCount, 3)
        } else {
            XCTFail("Expected scan after cooldown expiry to be accepted")
        }
    }

    @MainActor
    func testCameraPermissionStateFallbackAndSettingsGuidance() {
        XCTAssertTrue(QRCameraPermissionState.denied.requiresSettingsDeepLink)
        XCTAssertTrue(QRCameraPermissionState.restricted.requiresSettingsDeepLink)
        XCTAssertFalse(QRCameraPermissionState.authorized.requiresSettingsDeepLink)
        XCTAssertFalse(QRCameraPermissionState.notDetermined.requiresSettingsDeepLink)
        XCTAssertFalse(QRCameraPermissionState.unavailable.requiresSettingsDeepLink)

        XCTAssertTrue(QRCameraPermissionState.unavailable.prefersManualFallback)
        XCTAssertTrue(QRCameraPermissionState.denied.prefersManualFallback)
        XCTAssertFalse(QRCameraPermissionState.authorized.prefersManualFallback)

        // Info.plist NSCameraUsageDescription guard fails closed when absent or blank
        XCTAssertFalse(LiveQRScannerView.hasCameraUsageDescription(in: nil))
        XCTAssertFalse(LiveQRScannerView.hasCameraUsageDescription(in: [:]))
        XCTAssertFalse(LiveQRScannerView.hasCameraUsageDescription(in: ["NSCameraUsageDescription": "   \n"]))
        XCTAssertTrue(
            LiveQRScannerView.hasCameraUsageDescription(
                in: ["NSCameraUsageDescription": "Allow GOAT 2 to scan pairing QR codes."]
            )
        )
        XCTAssertEqual(LiveQRScannerView.resolveHardwarePermissionState(infoDictionary: [:]), .unavailable)
        XCTAssertFalse(PhotoAttachmentPickerView.isCameraCaptureSupported(infoDictionary: [:]))
    }

    // MARK: - 3. Photo Attachment Strip & Off-Main-Actor Processor Tests

    func testPhotoAttachmentStripEnforcesCapSizeBudgetAndMimeValidation() {
        let limits = PhotoAttachmentLimits(
            maxAttachments: 2,
            maxBytesPerAttachment: 2_000,
            maxTotalBytes: 3_000
        )
        var strip = PhotoAttachmentStripState(limits: limits)

        // Empty payload rejected
        let emptyDraft = makeDraft(id: "empty", byteCount: 0)
        XCTAssertEqual(
            strip.append(emptyDraft),
            .failure(.emptyPayload(fileName: "photo.jpg"))
        )
        XCTAssertEqual(strip.items.count, 0)

        // Unsupported MIME type rejected
        let pdfDraft = makeDraft(id: "pdf", fileName: "spec.pdf", mimeType: "application/pdf", byteCount: 500)
        XCTAssertEqual(
            strip.append(pdfDraft),
            .failure(.unsupportedMimeType(fileName: "spec.pdf", mimeType: "application/pdf"))
        )

        // Oversized single attachment rejected
        let hugeDraft = makeDraft(id: "huge", fileName: "raw.jpg", byteCount: 2_500)
        XCTAssertEqual(
            strip.append(hugeDraft),
            .failure(.fileTooLarge(fileName: "raw.jpg", byteCount: 2_500, maxBytes: 2_000))
        )

        // First valid attachment succeeds
        let first = makeDraft(id: "p1", byteCount: 1_800, contentDigest: "hash-1")
        XCTAssertEqual(strip.append(first), .success(first))
        XCTAssertEqual(strip.totalBytes, 1_800)
        XCTAssertEqual(strip.remainingCapacity, 1)

        // Second attachment exceeding total budget (1800 + 1500 > 3000) rejected
        let overBudget = makeDraft(id: "p2-big", byteCount: 1_500, contentDigest: "hash-2-big")
        XCTAssertEqual(
            strip.append(overBudget),
            .failure(.totalSizeLimitExceeded(totalBytes: 3_300, maxTotalBytes: 3_000))
        )

        // Second attachment fitting total budget succeeds and hits cap
        let second = makeDraft(id: "p2", byteCount: 1_200, contentDigest: "hash-2")
        XCTAssertEqual(strip.append(second), .success(second))
        XCTAssertTrue(strip.isAtCapacity)
        XCTAssertEqual(strip.remainingCapacity, 0)

        // Third attachment hits bounded cap
        let third = makeDraft(id: "p3", byteCount: 100, contentDigest: "hash-3")
        XCTAssertEqual(
            strip.append(third),
            .failure(.attachmentCapReached(maxCount: 2))
        )
    }

    func testOffMainActorPhotoAttachmentProcessorResizesCompressesAndRejectsCorruptData() async throws {
        let sourcePNG = try makeSyntheticPNGData(width: 960, height: 640)
        let limits = PhotoAttachmentLimits(
            maxAttachments: 4,
            maxBytesPerAttachment: 512 * 1024,
            maxTotalBytes: 2 * 1024 * 1024,
            maxPixelDimension: 320,
            thumbnailMaxPixelDimension: 96,
            jpegCompressionQuality: 0.8
        )
        let processor = PhotoAttachmentProcessor()

        let draft = try await processor.processImageData(
            sourcePNG,
            fileName: "IMG_0042.png",
            limits: limits
        )

        XCTAssertEqual(draft.mimeType, "image/jpeg")
        XCTAssertTrue(draft.fileName.hasSuffix(".jpg"))
        XCTAssertLessThanOrEqual(draft.pixelWidth, 320)
        XCTAssertLessThanOrEqual(draft.pixelHeight, 320)
        XCTAssertGreaterThan(draft.pixelWidth, draft.pixelHeight, "Landscape aspect ratio preserved")
        XCTAssertGreaterThan(draft.byteCount, 0)
        XCTAssertEqual(draft.byteCount, draft.compressedData.count)
        XCTAssertNotNil(draft.thumbnailData)
        XCTAssertFalse(draft.contentDigest.isEmpty)

        // Corrupt bytes fail honestly with unsupportedImageData
        do {
            _ = try await processor.processImageData(
                Data("not-an-image".utf8),
                fileName: "broken.png",
                limits: limits
            )
            XCTFail("Expected unsupportedImageData error")
        } catch let error as PhotoAttachmentValidationError {
            XCTAssertEqual(error, .unsupportedImageData(fileName: "broken.png"))
        }

        // Camera CGImage path resizes and honors orientation off main actor
        guard let source = CGImageSourceCreateWithData(sourcePNG as CFData, nil),
              let cgImage = CGImageSourceCreateImageAtIndex(source, 0, nil) else {
            return XCTFail("Failed to decode synthetic CGImage")
        }
        let rotatedDraft = try await processor.processCGImage(
            cgImage,
            orientation: .right,
            fileName: "camera-raw.heic",
            limits: limits
        )
        XCTAssertEqual(rotatedDraft.mimeType, "image/jpeg")
        XCTAssertTrue(rotatedDraft.fileName.hasSuffix(".jpg"))
        XCTAssertLessThanOrEqual(rotatedDraft.pixelWidth, 320)
        XCTAssertLessThanOrEqual(rotatedDraft.pixelHeight, 320)
        XCTAssertGreaterThan(rotatedDraft.pixelHeight, rotatedDraft.pixelWidth, "90-degree EXIF orientation applied")

        // Staging writes unique per-write file:// URLs so deleting one draft never deletes another draft's file
        let stagingDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("wave8e-staging-test-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: stagingDir) }

        let persistedFirst = try await processor.persistToStaging(rotatedDraft, directory: stagingDir)
        let persistedSecond = try await processor.persistToStaging(rotatedDraft, directory: stagingDir)
        XCTAssertNotEqual(persistedFirst.localURI, persistedSecond.localURI, "Each staging write must get a unique path")

        let firstURL = try XCTUnwrap(URL(string: persistedFirst.localURI))
        let secondURL = try XCTUnwrap(URL(string: persistedSecond.localURI))
        XCTAssertTrue(firstURL.isFileURL)
        XCTAssertTrue(secondURL.isFileURL)
        XCTAssertTrue(FileManager.default.fileExists(atPath: firstURL.path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: secondURL.path))

        await processor.removeStagedFile(atURI: persistedSecond.localURI)
        XCTAssertFalse(FileManager.default.fileExists(atPath: secondURL.path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: firstURL.path), "Removing second write must preserve first file")

        await processor.removeStagedFile(atURI: persistedFirst.localURI)
        XCTAssertFalse(FileManager.default.fileExists(atPath: firstURL.path))
    }
}
