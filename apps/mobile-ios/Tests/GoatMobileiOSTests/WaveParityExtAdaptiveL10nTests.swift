import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

// Wave-Parity-iOS-2: Focused verification for PAR-05 (iOS Extension Targets & App Group),
// PAR-15 (iPad Split-View Drag-and-Drop), and PAR-16 (Resources/Localizable.xcstrings 9-locale expansion).

// MARK: - PAR-05: Extension Targets, App Group & Shared Handoff Contracts

final class WaveParityExtensionTargetsTests: XCTestCase {
    private static func mobileIOSRoot(filePath: StaticString = #filePath) -> URL {
        URL(fileURLWithPath: "\(filePath)")
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // mobile-ios
    }

    func testNativeExtensionIdentitiesAreScopedToNativeNamespaceNeverLegacyRN() {
        XCTAssertEqual(GoatNativeExtensionIdentity.appBundleID, "si.goat.goat2.native")
        XCTAssertEqual(GoatNativeExtensionIdentity.widgetBundleID, "si.goat.goat2.native.widgets")
        XCTAssertEqual(GoatNativeExtensionIdentity.shareBundleID, "si.goat.goat2.native.share")
        XCTAssertEqual(GoatNativeExtensionIdentity.watchBundleID, "si.goat.goat2.native.watchkitapp")
        XCTAssertEqual(GoatNativeExtensionIdentity.appGroupID, "group.si.goat.goat2.native")
        XCTAssertEqual(GoatNativeExtensionIdentity.urlScheme, "goat2-native")
        XCTAssertTrue(GoatNativeExtensionIdentity.validateIsolation())

        for identifier in [
            GoatNativeExtensionIdentity.appBundleID,
            GoatNativeExtensionIdentity.widgetBundleID,
            GoatNativeExtensionIdentity.shareBundleID,
            GoatNativeExtensionIdentity.watchBundleID,
            GoatNativeExtensionIdentity.appGroupID,
        ] {
            XCTAssertFalse(
                identifier.contains("si.goat.goat2.mobile"),
                "Native extension identity '\(identifier)' must never reference legacy RN bundle/group"
            )
        }
    }

    func testProjectYmlDeclaresWidgetShareWatchTargetsAndPreservesExistingAppTargets() throws {
        let root = Self.mobileIOSRoot()
        let projectYML = try String(contentsOf: root.appendingPathComponent("project.yml"), encoding: .utf8)

        // One build number for every target, never lower than the first native TestFlight builds.
        XCTAssertGreaterThanOrEqual(try declaredProjectBuildNumber(in: projectYML), 7)
        XCTAssertEqual(
            projectYML.components(separatedBy: "Resources/Localizable.xcstrings").count - 1,
            4,
            "All 4 existing app targets must keep Resources/Localizable.xcstrings"
        )

        // New extension targets cleanly declared under si.goat.goat2.native.*
        for expected in [
            "GOAT2NativeWidgets:",
            "si.goat.goat2.native.widgets",
            "Extensions/Widget/Info.plist",
            "Extensions/Widget/GOAT2NativeWidgets.entitlements",
            "GOAT2NativeShareExtension:",
            "si.goat.goat2.native.share",
            "Extensions/Share/Info.plist",
            "Extensions/Share/GOAT2NativeShareExtension.entitlements",
            "GOAT2NativeWatchCompanion:",
            "si.goat.goat2.native.watchkitapp",
            "Extensions/Watch/Info.plist",
            "Extensions/Watch/GOAT2NativeWatchCompanion.entitlements",
        ] {
            XCTAssertTrue(projectYML.contains(expected), "project.yml missing expected marker: \(expected)")
        }
    }

    func testExtensionEntitlementsAndInfoPlistsMatchNativeAppGroupAndNeverTouchLegacyRN() throws {
        let root = Self.mobileIOSRoot()
        let entitlementsPaths = [
            "Extensions/Widget/GOAT2NativeWidgets.entitlements",
            "Extensions/Share/GOAT2NativeShareExtension.entitlements",
            "Extensions/Watch/GOAT2NativeWatchCompanion.entitlements",
        ]

        for relativePath in entitlementsPaths {
            let url = root.appendingPathComponent(relativePath)
            XCTAssertTrue(FileManager.default.fileExists(atPath: url.path), "Missing \(relativePath)")
            let data = try Data(contentsOf: url)
            let plist = try XCTUnwrap(
                PropertyListSerialization.propertyList(from: data, options: [], format: nil) as? [String: Any]
            )
            let groups = try XCTUnwrap(plist["com.apple.security.application-groups"] as? [String])
            XCTAssertEqual(groups, ["group.si.goat.goat2.native"], "\(relativePath) must declare exact native App Group")
            let raw = try String(contentsOf: url, encoding: .utf8)
            XCTAssertFalse(raw.contains("si.goat.goat2.mobile"), "\(relativePath) must not reference legacy RN group")
        }

        let widgetInfo = try loadPlist(at: root.appendingPathComponent("Extensions/Widget/Info.plist"))
        let widgetExt = try XCTUnwrap(widgetInfo["NSExtension"] as? [String: Any])
        XCTAssertEqual(widgetExt["NSExtensionPointIdentifier"] as? String, "com.apple.widgetkit-extension")
        XCTAssertEqual(widgetInfo["GOATAppGroupIdentifier"] as? String, "group.si.goat.goat2.native")

        let shareInfo = try loadPlist(at: root.appendingPathComponent("Extensions/Share/Info.plist"))
        let shareExt = try XCTUnwrap(shareInfo["NSExtension"] as? [String: Any])
        XCTAssertEqual(shareExt["NSExtensionPointIdentifier"] as? String, "com.apple.share-services")
        XCTAssertEqual(shareExt["NSExtensionPrincipalClass"] as? String, "GoatShareViewController")
        XCTAssertEqual(shareInfo["GOATAppGroupIdentifier"] as? String, "group.si.goat.goat2.native")
        XCTAssertEqual(shareInfo["GOATURLScheme"] as? String, "goat2-native")

        let shareControllerSource = try String(
            contentsOf: root.appendingPathComponent("Extensions/Share/GoatShareViewController.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(shareControllerSource.contains("@objc(GoatShareViewController)"))

        let watchInfo = try loadPlist(at: root.appendingPathComponent("Extensions/Watch/Info.plist"))
        XCTAssertEqual(watchInfo["WKCompanionAppBundleIdentifier"] as? String, "si.goat.goat2.native")
        XCTAssertEqual(watchInfo["GOATAppGroupIdentifier"] as? String, "group.si.goat.goat2.native")
    }

    func testShareExtensionHandoffPayloadNormalizationAndSafetyChecks() throws {
        let payload = ShareExtensionHandoffPayload.normalized(
            id: "handoff-42",
            createdAtMs: 1_766_200_000_000,
            text: "  Review this trace  ",
            urlString: "https://github.com/goat-si/goat/pull/6844",
            attachments: [
                SharedHandoffAttachment(relativeFileName: "../../secret.png", mimeType: "IMAGE/PNG; charset=binary", byteCount: 1024),
                SharedHandoffAttachment(relativeFileName: "diagram.png", mimeType: "image/png", byteCount: 4096),
            ],
            targetThreadID: "thr-1"
        )

        XCTAssertEqual(payload.text, "Review this trace")
        XCTAssertEqual(payload.urlString, "https://github.com/goat-si/goat/pull/6844")
        // Traversal filename is rejected; valid relative file is kept.
        XCTAssertEqual(payload.attachments.count, 1)
        XCTAssertEqual(payload.attachments[0].relativeFileName, "diagram.png")

        let encoded = try payload.encodeJSONData()
        XCTAssertLessThanOrEqual(encoded.count, ShareExtensionHandoffPayload.maxBytes)
        let decoded = try ShareExtensionHandoffPayload.decodeJSONData(encoded)
        XCTAssertEqual(decoded, payload)

        // Unsafe URL schemes must be stripped.
        let unsafe = ShareExtensionHandoffPayload.normalized(
            id: "handoff-unsafe",
            createdAtMs: 1_766_200_000_000,
            text: nil,
            urlString: "javascript:alert(1)",
            attachments: []
        )
        XCTAssertNil(unsafe.urlString)

        let deepLink = try XCTUnwrap(GoatNativeExtensionIdentity.shareHandoffURL(handoffID: "handoff-42"))
        XCTAssertEqual(deepLink.scheme, "goat2-native")
        XCTAssertEqual(deepLink.host, "share-handoff")
        XCTAssertTrue(deepLink.absoluteString.contains("id=handoff-42"))

        // Untrusted JSON decoded from disk must re-normalize and strip traversal filenames and javascript: URLs.
        let tamperedJSON = Data("""
        {
          "version": 1,
          "id": "handoff-tampered",
          "createdAtMs": 1766200000000,
          "urlString": "javascript:alert(1)",
          "attachments": [
            {"relativeFileName": "../../etc/passwd", "mimeType": "text/plain", "byteCount": 64},
            {"relativeFileName": "safe.txt", "mimeType": "TEXT/PLAIN; charset=utf-8", "byteCount": 128}
          ]
        }
        """.utf8)
        let decodedTampered = try ShareExtensionHandoffPayload.decodeJSONData(tamperedJSON)
        XCTAssertNil(decodedTampered.urlString)
        XCTAssertEqual(decodedTampered.attachments.count, 1)
        XCTAssertEqual(decodedTampered.attachments[0].relativeFileName, "safe.txt")
        XCTAssertEqual(decodedTampered.attachments[0].mimeType, "text/plain")

        // Multi-byte Korean filename must stay strictly within the 128-UTF8-byte relative filename cap.
        let uuid = "12345678-1234-1234-1234-1234567890ab"
        let koreanName = String(repeating: "한글파일이름", count: 12) + ".png"
        let safeKorean = ShareExtensionHandoffPayload.makeSafeRelativeFileName(
            handoffID: uuid,
            index: 0,
            rawName: koreanName
        )
        XCTAssertLessThanOrEqual(safeKorean.utf8.count, 128)
        XCTAssertTrue(safeKorean.hasSuffix(".png"))
        let koreanPayload = ShareExtensionHandoffPayload.normalized(
            id: uuid,
            createdAtMs: 1_766_200_000_000,
            text: nil,
            urlString: nil,
            attachments: [SharedHandoffAttachment(relativeFileName: safeKorean, mimeType: "image/png", byteCount: 512)]
        )
        XCTAssertEqual(koreanPayload.attachments.count, 1)
    }

    func testWidgetSharedSnapshotStaleProjectionAndSafeDeepLink() throws {
        let now = Date(timeIntervalSince1970: 1_766_200_000)
        let row = AgentActivityRow(
            environmentID: "env-1",
            threadID: "thr-9",
            projectTitle: "goat",
            threadTitle: "Ship extensions",
            modelTitle: "Neon",
            phase: .running,
            status: "Working",
            updatedAt: now,
            deepLink: "/threads/env-1/thr-9"
        )
        let content = AgentActivityContent(
            title: "GOAT",
            subtitle: "Agent work in progress",
            activeCount: 1,
            updatedAt: now,
            activities: [row]
        )
        let snapshot = WidgetSharedActivitySnapshot(
            updatedAt: now,
            expiresAt: now.addingTimeInterval(600),
            activity: content
        )
        let encoded = try snapshot.encodeJSONData()
        let decoded = try WidgetSharedActivitySnapshot.decodeJSONData(encoded)
        XCTAssertEqual(decoded, snapshot)
        XCTAssertFalse(decoded.isExpired(at: now.addingTimeInterval(300)))
        XCTAssertTrue(decoded.isExpired(at: now.addingTimeInterval(601)))
        XCTAssertEqual(decoded.resolvedActivity(at: now.addingTimeInterval(601))?.activities.first?.phase, .stale)

        XCTAssertEqual(
            GoatNativeExtensionIdentity.widgetDeepLinkURL(fromPath: "/threads/env-1/thr-9")?.absoluteString,
            "goat2-native://threads/env-1/thr-9"
        )
        XCTAssertNil(GoatNativeExtensionIdentity.widgetDeepLinkURL(fromPath: "//evil.example/phish"))
        XCTAssertNil(GoatNativeExtensionIdentity.widgetDeepLinkURL(fromPath: "javascript:alert(1)"))
    }

    private func loadPlist(at url: URL) throws -> [String: Any] {
        XCTAssertTrue(FileManager.default.fileExists(atPath: url.path), "Missing plist at \(url.path)")
        let data = try Data(contentsOf: url)
        return try XCTUnwrap(
            PropertyListSerialization.propertyList(from: data, options: [], format: nil) as? [String: Any]
        )
    }
}

// MARK: - PAR-15: iPad Split-View Drag-and-Drop Payload Normalization & Safety

final class WaveParityAdaptiveDragDropTests: XCTestCase {
    private static let minimalPNGBytes = Data([
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A,
        0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    ])

    private static let minimalJPEGBytes = Data([0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46])

    func testNormalizesValidImageFileAndTextPayloads() {
        let payloads: [AdaptiveRawDropPayload] = [
            .image(data: Self.minimalPNGBytes, suggestedFileName: "  Screenshot 1.PNG  ", mimeType: "IMAGE/PNG; charset=binary"),
            .fileData(data: Data("{\"ok\":true}".utf8), fileName: "../nested/report.json", mimeType: nil),
            .text("  Check this diff on iPad  "),
        ]

        let result = AdaptiveDropNormalizer.normalize(payloads: payloads, existingAttachmentCount: 2)
        XCTAssertEqual(result.accepted.count, 2)
        XCTAssertEqual(result.rejected.count, 0)
        XCTAssertFalse(result.wasTruncatedBySlotLimit)

        XCTAssertEqual(result.accepted[0].kind, .image)
        XCTAssertEqual(result.accepted[0].fileName, "Screenshot 1.PNG")
        XCTAssertEqual(result.accepted[0].mimeType, "image/png")
        XCTAssertEqual(result.accepted[0].byteCount, Int64(Self.minimalPNGBytes.count))

        XCTAssertEqual(result.accepted[1].kind, .file)
        XCTAssertEqual(result.accepted[1].fileName, "report.json")
        XCTAssertEqual(result.accepted[1].mimeType, "application/json")

        XCTAssertEqual(result.insertedTextFragments, ["Check this diff on iPad"])
        XCTAssertTrue(result.hasAcceptedContent)
    }

    func testRejectsSpoofedImageSignatureBlockedExtensionsOversizedAndSymlinks() throws {
        let policy = AdaptiveDropPolicy(
            maxItemsPerDrop: 10,
            maxFileBytes: 1024,
            maxImageBytes: 512,
            maxTextUTF8Bytes: 32
        )
        let tempFileURL = URL(fileURLWithPath: "/tmp/sample.txt")

        let payloads: [AdaptiveRawDropPayload] = [
            // Spoofed PNG (contains plain text, not PNG/JPEG/GIF/WebP/HEIC magic bytes)
            .image(data: Data("not-really-a-png".utf8), suggestedFileName: "fake.png", mimeType: "image/png"),
            // Blocked executable extension
            .fileData(data: Data([0x4D, 0x5A, 0x90, 0x00]), fileName: "installer.exe", mimeType: "application/x-msdownload"),
            // Oversized file
            .fileData(data: Data(repeating: 0x41, count: 2048), fileName: "huge.txt", mimeType: "text/plain"),
            // Oversized text
            .text(String(repeating: "한", count: 20)),
            // Symlink file
            .file(url: tempFileURL, fileName: "link.txt", mimeType: "text/plain", byteSize: 16, isRegularFile: true, isSymbolicLink: true),
            // Non-file URL
            .file(url: try XCTUnwrap(URL(string: "https://example.com/a.txt")), fileName: "a.txt", mimeType: "text/plain", byteSize: 16, isRegularFile: true, isSymbolicLink: false),
            // Empty text
            .text("   \n\t  "),
        ]

        let result = AdaptiveDropNormalizer.normalize(payloads: payloads, existingAttachmentCount: 0, policy: policy)
        XCTAssertEqual(result.accepted.count, 0)
        XCTAssertEqual(result.insertedTextFragments.count, 0)
        XCTAssertEqual(result.rejected.count, 7)

        XCTAssertEqual(result.rejected[0].reason, .invalidImageSignature)
        XCTAssertEqual(result.rejected[1].reason, .blockedFileExtension("exe"))
        XCTAssertEqual(result.rejected[2].reason, .exceedsByteLimit(actual: 2048, max: 1024))
        XCTAssertEqual(result.rejected[3].reason, .exceedsByteLimit(actual: 60, max: 32))
        XCTAssertEqual(result.rejected[4].reason, .symlinkNotAllowed)
        XCTAssertEqual(result.rejected[5].reason, .nonFileURL)
        XCTAssertEqual(result.rejected[6].reason, .emptyPayload)
    }

    func testBlocksMaskedExecutableExtensionsSpoofedImageMimesSvgAndOverlongExtensions() {
        let exeURL = URL(fileURLWithPath: "/tmp/installer.exe")
        let payloads: [AdaptiveRawDropPayload] = [
            // .file with benign suggestedName masking a blocked .exe URL
            .file(url: exeURL, fileName: "readme.txt", mimeType: "text/plain", byteSize: 256, isRegularFile: true, isSymbolicLink: false),
            // .image with valid PNG bytes but blocked .exe extension
            .image(data: Self.minimalPNGBytes, suggestedFileName: "payload.exe", mimeType: "image/png"),
            // .image with valid PNG bytes claiming spoofed image/jpeg -> sniffed image/png wins
            .image(data: Self.minimalPNGBytes, suggestedFileName: "photo.jpg", mimeType: "image/jpeg"),
            // .fileData claiming image/png with non-image bytes -> rejected as invalidImageSignature
            .fileData(data: Data("not-a-png".utf8), fileName: "fake.png", mimeType: "image/png"),
            // .fileData with image/svg+xml -> consistently rejected
            .fileData(data: Data("<svg></svg>".utf8), fileName: "vector.svg", mimeType: "image/svg+xml"),
        ]

        let result = AdaptiveDropNormalizer.normalize(payloads: payloads, existingAttachmentCount: 0)
        XCTAssertEqual(result.accepted.count, 1)
        XCTAssertEqual(result.accepted[0].mimeType, "image/png")
        XCTAssertEqual(result.rejected.count, 4)
        XCTAssertEqual(result.rejected[0].reason, .blockedFileExtension("exe"))
        XCTAssertEqual(result.rejected[1].reason, .blockedFileExtension("exe"))
        XCTAssertEqual(result.rejected[2].reason, .invalidImageSignature)
        XCTAssertEqual(result.rejected[3].reason, .unsupportedMIMEType("image/svg+xml"))

        // Filename with an absurdly long (>= 120 byte) extension must still stay <= 120 UTF-8 bytes.
        let overlongExt = "a." + String(repeating: "x", count: 140)
        let sanitized = AdaptiveDropNormalizer.sanitizeFileName(overlongExt, defaultBaseName: "file", mimeType: "text/plain")
        XCTAssertLessThanOrEqual(sanitized.utf8.count, 120)
    }

    func testEnforcesRemainingComposerAttachmentSlotsAndPerDropCap() {
        let payloads = (0..<6).map { idx in
            AdaptiveRawDropPayload.image(
                data: Self.minimalJPEGBytes,
                suggestedFileName: "photo-\(idx).jpg",
                mimeType: "image/jpeg"
            )
        }
        // Only 2 slots left out of 100 max attachments.
        let result = AdaptiveDropNormalizer.normalize(payloads: payloads, existingAttachmentCount: 98)
        XCTAssertEqual(result.accepted.count, 2)
        XCTAssertEqual(result.rejected.count, 4)
        XCTAssertTrue(result.wasTruncatedBySlotLimit)
        XCTAssertEqual(result.rejected.first?.reason, .exceedsAttachmentSlotLimit(remaining: 2))
    }

    @MainActor
    func testAdaptiveWorkspaceStateAppliesDropBatchAndPreservesExistingKoreanDraft() {
        let state = AdaptiveWorkspaceState()
        state.selectThread("thr-ipad-1")
        state.setDraft("기존 초안", for: "thr-ipad-1")

        let batch = AdaptiveDropNormalizer.normalize(
            payloads: [
                .text("추가된 텍스트"),
                .image(data: Self.minimalPNGBytes, suggestedFileName: "capture.png", mimeType: "image/png"),
            ],
            existingAttachmentCount: 0
        )

        state.applyDropBatch(batch, to: "thr-ipad-1")
        XCTAssertEqual(state.draft(for: "thr-ipad-1"), "기존 초안\n추가된 텍스트")
        XCTAssertEqual(state.lastDropResultByThread["thr-ipad-1"]?.accepted.count, 1)

        state.clearDropFeedback(for: "thr-ipad-1")
        XCTAssertNil(state.lastDropResultByThread["thr-ipad-1"])
    }

    @MainActor
    func testIPadAdaptiveWorkspaceViewRendersWithDropHandlerAttached() {
        let state = AdaptiveWorkspaceState()
        state.selectThread("thr-drop")
        let view = IPadAdaptiveWorkspaceView(
            state: state,
            viewport: .iPadPro13Landscape,
            accountInitials: "J",
            detailTitle: "Drag & Drop Parity",
            needsYouCount: 0,
            onAccountTap: {},
            onNewThread: {},
            sidebarList: { _ in Text("Sidebar") },
            detail: { _ in Text("Detail") },
            inspector: { Text("Inspector") },
            onDropAttachments: { _, _ in }
        )
        let renderer = ImageRenderer(content: view.frame(width: 1376, height: 1032))
        renderer.proposedSize = ProposedViewSize(width: 1376, height: 1032)
        XCTAssertNotNil(renderer.cgImage)
    }
}

// MARK: - PAR-16: Canonical Resources/Localizable.xcstrings 9-Locale Expansion Audit

final class WaveParityXcstringsLocalizationTests: XCTestCase {
    private static let requiredNineLocales: [String] = [
        "en", "ko", "ja", "zh", "es", "fr", "de", "pt-BR", "ru",
    ]

    private static let requiredAuditedDomainPrefixes: [String] = [
        "settings_",
        "pr_",
        "files_",
        "terminal_",
        "review_",
        "bots_",
        "threads_",
        "adaptive_",
        "extension_",
    ]

    private struct XCStringsCatalog: Decodable {
        let sourceLanguage: String
        let version: String
        let strings: [String: StringEntry]

        struct StringEntry: Decodable {
            let extractionState: String?
            let localizations: [String: Localization]?
        }

        struct Localization: Decodable {
            let stringUnit: StringUnit?
        }

        struct StringUnit: Decodable {
            let state: String
            let value: String
        }
    }

    private static func mobileIOSRoot(filePath: StaticString = #filePath) -> URL {
        URL(fileURLWithPath: "\(filePath)")
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // mobile-ios
    }

    private func parseFormatSpecifiers(in value: String) -> (specifiers: [String], invalidTokens: [String]) {
        var specifiers: [String] = []
        var invalidTokens: [String] = []
        let chars = Array(value)
        var i = 0
        while i < chars.count {
            if chars[i] == "%" {
                if i + 1 < chars.count && chars[i + 1] == "%" {
                    i += 2
                    continue
                }
                let start = i
                i += 1
                var digits = ""
                while i < chars.count && chars[i].isNumber {
                    digits.append(chars[i])
                    i += 1
                }
                var positional = ""
                if !digits.isEmpty && i < chars.count && chars[i] == "$" {
                    positional = "\(digits)$"
                    i += 1
                } else if !digits.isEmpty {
                    invalidTokens.append(String(chars[start..<min(i + 1, chars.count)]))
                    continue
                }
                if i < chars.count && chars[i] == "@" {
                    specifiers.append("%\(positional)@")
                    i += 1
                } else if i + 2 < chars.count && chars[i] == "l" && chars[i + 1] == "l" && chars[i + 2] == "d" {
                    specifiers.append("%\(positional)lld")
                    i += 3
                } else {
                    let end = min(i + 2, chars.count)
                    invalidTokens.append(String(chars[start..<end]))
                    if i < chars.count { i += 1 }
                }
            } else {
                i += 1
            }
        }
        return (specifiers, invalidTokens)
    }

    func testExpandedSourcesXcstringsCoversAllNineLocalesZeroMissingAndSupersetOfBaseline() throws {
        let root = Self.mobileIOSRoot()
        let canonicalURL = root.appendingPathComponent("Resources/Localizable.xcstrings")
        let orphanURL = root.appendingPathComponent("Sources/Resources/Localizable.xcstrings")

        XCTAssertTrue(FileManager.default.fileExists(atPath: canonicalURL.path), "Missing canonical Resources/Localizable.xcstrings")
        XCTAssertFalse(FileManager.default.fileExists(atPath: orphanURL.path), "Orphan Sources/Resources/Localizable.xcstrings must stay deleted")
        let expanded = try JSONDecoder().decode(XCStringsCatalog.self, from: Data(contentsOf: canonicalURL))

        XCTAssertEqual(expanded.sourceLanguage, "en")
        XCTAssertEqual(expanded.version, "1.0")

        // Must preserve every typed GoatL10nKey AND carry >= 350 newly audited parity keys across Settings/PR/DevTools/Bots/Threads/Adaptive/Extensions.
        let typedBaselineKeys = Set(GoatL10nKey.allCases.map(\.rawValue))
        let missingBaseline = typedBaselineKeys.subtracting(Set(expanded.strings.keys))
        XCTAssertTrue(missingBaseline.isEmpty, "Canonical catalog dropped baseline keys: \(missingBaseline.sorted().prefix(10))")
        XCTAssertGreaterThanOrEqual(
            expanded.strings.count,
            typedBaselineKeys.count + 350,
            "Expected >= 350 newly audited parity keys beyond the \(typedBaselineKeys.count) typed baseline keys"
        )

        for prefix in Self.requiredAuditedDomainPrefixes {
            let count = expanded.strings.keys.filter { $0.hasPrefix(prefix) }.count
            XCTAssertGreaterThan(count, 0, "Expected audited keys with prefix '\(prefix)'")
        }

        let templateLeakPattern = try NSRegularExpression(pattern: #"\{[A-Za-z0-9_#]+\}"#)
        let expectedLocaleSet = Set(Self.requiredNineLocales)

        for (key, entry) in expanded.strings.sorted(by: { $0.key < $1.key }) {
            let locs = try XCTUnwrap(entry.localizations, "Key '\(key)' missing localizations")
            XCTAssertEqual(
                Set(locs.keys),
                expectedLocaleSet,
                "Key '\(key)' must define exact 9 locales: \(Self.requiredNineLocales)"
            )
            let enValue = try XCTUnwrap(locs["en"]?.stringUnit?.value, "Key '\(key)' missing [en]")
            let enParsed = parseFormatSpecifiers(in: enValue)
            XCTAssertTrue(enParsed.invalidTokens.isEmpty, "Key '\(key)' [en] invalid format tokens: \(enParsed.invalidTokens)")
            let expectedSpecs = enParsed.specifiers.sorted()

            for locale in Self.requiredNineLocales {
                let unit = try XCTUnwrap(locs[locale]?.stringUnit, "Key '\(key)' missing stringUnit for '\(locale)'")
                XCTAssertEqual(unit.state, "translated", "Key '\(key)' [\(locale)] state must be 'translated'")
                let trimmed = unit.value.trimmingCharacters(in: .whitespacesAndNewlines)
                XCTAssertFalse(trimmed.isEmpty, "Key '\(key)' [\(locale)] must not be empty")
                let nsRange = NSRange(unit.value.startIndex..<unit.value.endIndex, in: unit.value)
                XCTAssertNil(
                    templateLeakPattern.firstMatch(in: unit.value, range: nsRange),
                    "Key '\(key)' [\(locale)] leaked template token: \(unit.value)"
                )
                let parsed = parseFormatSpecifiers(in: unit.value)
                XCTAssertTrue(parsed.invalidTokens.isEmpty, "Key '\(key)' [\(locale)] invalid format tokens: \(parsed.invalidTokens)")
                XCTAssertEqual(
                    parsed.specifiers.sorted(),
                    expectedSpecs,
                    "Key '\(key)' [\(locale)] format specifier mismatch vs [en]"
                )
            }
        }
    }
}
