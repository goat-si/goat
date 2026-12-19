import CoreGraphics
import Foundation
import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class ThreadMessageAttachmentsTests: XCTestCase {
    func testThreadMessageItemAttachmentsDefaultAndRoundTrip() throws {
        let plain = ThreadMessageItem(
            id: "msg-plain",
            role: .user,
            authorLabel: "You",
            body: "No attachments here.",
            timestampLabel: "",
            isStreaming: false
        )
        XCTAssertTrue(plain.attachments.isEmpty)

        let image = ThreadMessageAttachment(
            id: "att-img-1",
            kind: .image,
            name: "sim-failure.png",
            mimeType: "image/png",
            sizeBytes: 248_320,
            source: .snapShot(
                capturedAt: "2026-12-19T12:00:00Z",
                appName: "Simulator",
                windowTitle: "GOAT Dev iPhone",
                accessibleText: "Build error banner",
                appIdentifier: "com.apple.iphonesimulator"
            )
        )
        let file = ThreadMessageAttachment(
            id: "att-file-1",
            kind: .file,
            name: "build-report.pdf",
            mimeType: "application/pdf",
            sizeBytes: 1_572_864,
            source: .pastedText
        )
        let unknown = ThreadMessageAttachment(
            id: "att-unk-1",
            kind: .unknown("audio"),
            name: "voice-note.m4a",
            mimeType: "audio/mp4",
            sizeBytes: 42_000
        )

        let withAttachments = ThreadMessageItem(
            id: "msg-attached",
            role: .user,
            authorLabel: "You",
            body: "See attached.",
            timestampLabel: "",
            isStreaming: false,
            attachments: [image, file, unknown]
        )
        XCTAssertEqual(withAttachments.attachments, [image, file, unknown])

        let replaced = withAttachments.replacing(body: "Updated text")
        XCTAssertEqual(replaced.body, "Updated text")
        XCTAssertEqual(replaced.attachments, [image, file, unknown])

        let encoded = try JSONEncoder().encode([image, file, unknown])
        let decoded = try JSONDecoder().decode([ThreadMessageAttachment].self, from: encoded)
        XCTAssertEqual(decoded, [image, file, unknown])
        XCTAssertEqual(Set(decoded).count, 3)
        XCTAssertEqual(decoded[2].kind, .unknown("audio"))
        XCTAssertEqual(decoded[2].kind.rawType, "audio")
    }

    @MainActor
    func testFeedSourceResolverMergePreservesAttachmentsWhenDatesMissing() throws {
        let attachments = [
            ThreadMessageAttachment(
                id: "att-merge-img",
                kind: .image,
                name: "sim-failure.png",
                mimeType: "image/png",
                sizeBytes: 248_320
            ),
            ThreadMessageAttachment(
                id: "att-merge-file",
                kind: .file,
                name: "build-report.pdf",
                mimeType: "application/pdf",
                sizeBytes: 1_572_864
            ),
        ]
        let feedCreated = Date(timeIntervalSince1970: 1_700_000_000)
        let feedUpdated = Date(timeIntervalSince1970: 1_700_000_060)

        let missingCreated = ThreadMessageItem(
            id: "msg-missing-created",
            role: .user,
            authorLabel: "You",
            body: "No createdAt yet.",
            timestampLabel: "",
            isStreaming: false,
            createdAt: nil,
            updatedAt: feedUpdated,
            attachments: attachments
        )
        let missingUpdated = ThreadMessageItem(
            id: "msg-missing-updated",
            role: .user,
            authorLabel: "You",
            body: "No updatedAt yet.",
            timestampLabel: "",
            isStreaming: false,
            createdAt: feedCreated,
            updatedAt: nil,
            attachments: attachments
        )
        let feed = ThreadFeedSource(
            entries: [
                .message(ThreadFeedMessage(
                    item: missingCreated,
                    runID: "run-1",
                    createdAt: feedCreated,
                    updatedAt: feedUpdated
                )),
                .message(ThreadFeedMessage(
                    item: missingUpdated,
                    runID: "run-2",
                    createdAt: feedCreated,
                    updatedAt: feedUpdated
                )),
            ],
            latestRun: nil
        )

        let resolved = ThreadFeedSourceResolver.resolve(
            feed: feed,
            messages: [missingCreated, missingUpdated],
            isStreamingActive: false
        )
        let rows = ThreadFeedState().rows(for: resolved)
        let messageRows: [ThreadFeedMessage] = rows.compactMap { row in
            guard case .message(let msgRow) = row else { return nil }
            return msgRow.message
        }

        let resolvedMissingCreated = try XCTUnwrap(messageRows.first(where: { $0.id == missingCreated.id }))
        XCTAssertEqual(resolvedMissingCreated.item.createdAt, feedCreated)
        XCTAssertEqual(resolvedMissingCreated.item.updatedAt, feedUpdated)
        XCTAssertEqual(resolvedMissingCreated.item.attachments, attachments)

        let resolvedMissingUpdated = try XCTUnwrap(messageRows.first(where: { $0.id == missingUpdated.id }))
        XCTAssertEqual(resolvedMissingUpdated.item.createdAt, feedCreated)
        XCTAssertEqual(resolvedMissingUpdated.item.updatedAt, feedUpdated)
        XCTAssertEqual(resolvedMissingUpdated.item.attachments, attachments)
    }

    func testAttachmentCodableMatchesRNChatAttachmentWireShape() throws {
        let cases: [(label: String, expectedKind: ThreadMessageAttachmentKind, expectPastedSource: Bool, json: String)] = [
            (
                label: "image",
                expectedKind: .image,
                expectPastedSource: false,
                json: """
                {
                  "type": "image",
                  "id": "att-img-wire-1",
                  "name": "sim-failure.png",
                  "mimeType": "image/png",
                  "sizeBytes": 248320
                }
                """
            ),
            (
                label: "file-pasted-text",
                expectedKind: .file,
                expectPastedSource: true,
                json: """
                {
                  "type": "file",
                  "id": "att-file-paste-1",
                  "name": "pasted-text.txt",
                  "mimeType": "text/plain",
                  "sizeBytes": 5120,
                  "source": {
                    "_tag": "pasted-text"
                  }
                }
                """
            ),
            (
                label: "file-snapshot-flat-text",
                expectedKind: .file,
                expectPastedSource: false,
                json: """
                {
                  "type": "file",
                  "id": "att-file-snap-flat-1",
                  "name": "window-capture.png",
                  "mimeType": "image/png",
                  "sizeBytes": 124000,
                  "source": {
                    "kind": "snap-shot",
                    "capturedAt": "2026-12-19T12:00:00.000Z",
                    "appName": "Simulator",
                    "windowTitle": "GOAT Dev iPhone",
                    "accessibleText": "Build error banner",
                    "accessibility": {
                      "format": "flat-text",
                      "text": "Build error banner",
                      "truncated": false
                    },
                    "appIdentifier": "com.apple.iphonesimulator",
                    "appIconDataUrl": "data:image/png;base64,iVBORw0KGgo="
                  }
                }
                """
            ),
            (
                label: "image-snapshot-element-tree",
                expectedKind: .image,
                expectPastedSource: false,
                json: """
                {
                  "type": "image",
                  "id": "att-img-snap-tree-1",
                  "name": "tree-capture.png",
                  "mimeType": "image/png",
                  "sizeBytes": 98304,
                  "source": {
                    "kind": "snap-shot",
                    "capturedAt": "2026-12-19T12:05:00.000Z",
                    "appName": "Xcode",
                    "windowTitle": "GoatMobileiOS",
                    "accessibility": {
                      "format": "element-tree",
                      "coordinateSpace": "captured-image",
                      "imageSize": { "width": 1200, "height": 800 },
                      "truncated": true,
                      "root": {
                        "role": "window",
                        "name": "GoatMobileiOS",
                        "bounds": { "x": 0, "y": 0, "width": 1200, "height": 800 },
                        "state": {
                          "active": true,
                          "checked": "mixed",
                          "focused": false,
                          "visible": true
                        },
                        "actions": ["press"],
                        "children": [
                          {
                            "role": "text",
                            "value": "Build Succeeded",
                            "description": "Status line",
                            "bounds": null,
                            "children": []
                          }
                        ]
                      }
                    }
                  }
                }
                """
            ),
            (
                label: "unknown",
                expectedKind: .unknown("audio"),
                expectPastedSource: false,
                json: """
                {
                  "type": "audio",
                  "id": "att-unk-wire-1",
                  "name": "voice-note.m4a",
                  "mimeType": "audio/mp4",
                  "sizeBytes": 42000
                }
                """
            ),
        ]

        let decoder = JSONDecoder()
        let encoder = JSONEncoder()
        for testCase in cases {
            let inputData = Data(testCase.json.utf8)
            do {
                let decoded = try decoder.decode(ThreadMessageAttachment.self, from: inputData)
                XCTAssertEqual(decoded.kind, testCase.expectedKind, "[\(testCase.label)] kind mismatch")
                if testCase.expectPastedSource {
                    XCTAssertEqual(decoded.source, .pastedText, "[\(testCase.label)] expected .pastedText source")
                }
                let reencoded = try encoder.encode(decoded)
                XCTAssertEqual(
                    try canonicalJSON(reencoded),
                    try canonicalJSON(inputData),
                    "[\(testCase.label)] round-trip JSON must match RN ChatAttachment wire shape"
                )
            } catch {
                XCTFail("[\(testCase.label)] failed RN ChatAttachment decode/encode: \(error)")
            }
        }

        let withLocalPreview = ThreadMessageAttachment(
            id: "att-local-1",
            kind: .image,
            name: "preview.png",
            mimeType: "image/png",
            sizeBytes: 128,
            localPreviewData: Data([0x89, 0x50, 0x4E, 0x47])
        )
        let encodedLocal = try encoder.encode(withLocalPreview)
        let encodedLocalObject = try XCTUnwrap(JSONSerialization.jsonObject(with: encodedLocal) as? [String: Any])
        XCTAssertEqual(encodedLocalObject["type"] as? String, "image")
        XCTAssertNil(encodedLocalObject["kind"])
        XCTAssertNil(encodedLocalObject["localPreviewData"])
    }

    private func canonicalJSON(_ data: Data) throws -> String {
        let object = try JSONSerialization.jsonObject(with: data)
        let normalized = try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys, .withoutEscapingSlashes])
        return String(decoding: normalized, as: UTF8.self)
    }

    func testPreviewFixturesDemoMessageHasImageAndFileAttachments() async throws {
        // Question threads stay untouched so existing message-count tests never move.
        XCTAssertEqual(PreviewGoatCoreFixtures.sampleMessagesByThreadID["thr-ios-scaffold"]?.count, 3)
        XCTAssertEqual(PreviewGoatCoreFixtures.sampleMessagesByThreadID["thr-keychain"]?.count, 1)

        let nightlyMessages = try XCTUnwrap(
            PreviewGoatCoreFixtures.sampleMessagesByThreadID["thr-ci-nightly"],
            "Expected PreviewGoatCoreFixtures to seed thr-ci-nightly with a demo attachment message"
        )
        let demoMessage = try XCTUnwrap(
            nightlyMessages.first(where: { $0.role == .user && !$0.attachments.isEmpty }),
            "Expected a user message with attachments on thr-ci-nightly"
        )
        XCTAssertTrue(
            demoMessage.attachments.contains(where: { $0.kind == .image }),
            "Demo user message must include an image attachment"
        )
        XCTAssertTrue(
            demoMessage.attachments.contains(where: { $0.kind == .file }),
            "Demo user message must include a file attachment"
        )

        let detail = try await PreviewGoatCoreClient().loadThreadDetail(threadID: "thr-ci-nightly")
        let loaded = try XCTUnwrap(detail.messages.first(where: { $0.id == demoMessage.id }))
        XCTAssertEqual(loaded.attachments, demoMessage.attachments)
    }

    @MainActor
    func testAttachmentsViewEntriesAndRNLabels() {
        let file = ThreadMessageAttachment(
            id: "att-file-1",
            kind: .file,
            name: "nightly-build-report.pdf",
            mimeType: "application/pdf",
            sizeBytes: 1_572_864
        )
        let image = ThreadMessageAttachment(
            id: "att-img-1",
            kind: .image,
            name: "nightly-sim-failure.png",
            mimeType: "image/png",
            sizeBytes: 248_320
        )
        let unknown = ThreadMessageAttachment(
            id: "att-unk-1",
            kind: .unknown("calendar"),
            name: "release-window.ics",
            mimeType: "text/calendar",
            sizeBytes: 2_048
        )

        let entries = ThreadMessageAttachmentsView.entries(for: [file, image, unknown], navigator: nil)
        XCTAssertEqual(entries.count, 3)
        // RN renders images first (collage), then non-image attachments in order.
        XCTAssertEqual(entries.map(\.id), ["att-img-1", "att-file-1", "att-unk-1"])

        if entries.count == 3 {
            XCTAssertEqual(entries[0].title, "nightly-sim-failure.png")
            XCTAssertNil(entries[0].subtitle)
            XCTAssertEqual(entries[0].placeholderLabel, "Image unavailable")
            XCTAssertEqual(entries[0].accessibilityLabel, "nightly-sim-failure.png")

            XCTAssertEqual(entries[1].title, "nightly-build-report.pdf")
            XCTAssertEqual(entries[1].subtitle, "PDF · 1.5 MB")
            XCTAssertNil(entries[1].placeholderLabel)
            XCTAssertEqual(entries[1].accessibilityLabel, "nightly-build-report.pdf")
            XCTAssertEqual(entries[1].accessibilityValue, "PDF, 1.5 MB")

            XCTAssertEqual(entries[2].title, "release-window.ics")
            XCTAssertNil(entries[2].subtitle)
            XCTAssertNil(entries[2].placeholderLabel)
            XCTAssertEqual(entries[2].accessibilityLabel, "release-window.ics")
        }

        // RN MessageImageCollage layout modes.
        XCTAssertEqual(ThreadMessageAttachmentsView.collageMode(imageCount: 1), .single)
        XCTAssertEqual(ThreadMessageAttachmentsView.collageMode(imageCount: 2), .pair)
        XCTAssertEqual(ThreadMessageAttachmentsView.collageMode(imageCount: 3), .triple)
        XCTAssertEqual(ThreadMessageAttachmentsView.collageMode(imageCount: 4), .grid)
        XCTAssertEqual(ThreadMessageAttachmentsView.collageMode(imageCount: 5), .grid)

        // RN formatAttachmentSize edge cases.
        XCTAssertEqual(ThreadMessageAttachmentsView.formatSize(0), "0 bytes")
        XCTAssertEqual(ThreadMessageAttachmentsView.formatSize(1), "1 KB")
        XCTAssertEqual(ThreadMessageAttachmentsView.formatSize(1_024), "1 KB")
        XCTAssertEqual(ThreadMessageAttachmentsView.formatSize(1_025), "2 KB")
        XCTAssertEqual(ThreadMessageAttachmentsView.formatSize(1_023 * 1_024 + 512), "1.0 MB")
        XCTAssertEqual(ThreadMessageAttachmentsView.formatSize(1_572_864), "1.5 MB")

        // RN fileTypeLabel rules.
        XCTAssertEqual(
            ThreadMessageAttachmentsView.fileTypeLabel(
                for: ThreadMessageAttachment(id: "f1", kind: .file, name: "trace.log", mimeType: "text/plain", sizeBytes: 100)
            ),
            "LOG"
        )
        XCTAssertEqual(
            ThreadMessageAttachmentsView.fileTypeLabel(
                for: ThreadMessageAttachment(id: "f2", kind: .file, name: "Makefile", mimeType: "text/plain", sizeBytes: 100)
            ),
            "File"
        )
        XCTAssertEqual(
            ThreadMessageAttachmentsView.fileTypeLabel(
                for: ThreadMessageAttachment(id: "f3", kind: .file, name: "report.bin", mimeType: "application/pdf; charset=binary", sizeBytes: 100)
            ),
            "PDF"
        )
    }

    @MainActor
    func testAttachmentsTapRequiresRegisteredThreadAttachmentRoute() throws {
        let ref = GoatThreadRef(environmentId: "cc-linux-01", threadId: "thr-ci-nightly")
        let image = ThreadMessageAttachment(id: "att-img-1", kind: .image, name: "sim.png", mimeType: "image/png", sizeBytes: 12_000)
        let file = ThreadMessageAttachment(id: "att-file-1", kind: .file, name: "log.txt", mimeType: "text/plain", sizeBytes: 4_096)
        let unknown = ThreadMessageAttachment(id: "att-unk-1", kind: .unknown("custom"), name: "blob.dat", mimeType: "application/octet-stream", sizeBytes: 128)

        // No navigator -> not tappable.
        XCTAssertNil(ThreadMessageAttachmentsView.tapRoute(for: image, navigator: nil, threadRef: ref))
        XCTAssertNil(ThreadMessageAttachmentsView.tapRoute(for: file, navigator: nil, threadRef: ref))

        // Navigator without .threadAttachment registered -> canOpen is false -> not tappable.
        let closedRegistry = GoatDestinationRegistry()
        closedRegistry.register(.thread) { _ in EmptyView() }
        let closedNavigator = GoatNavigator(registry: closedRegistry, effects: .none) { _ in }
        XCTAssertTrue(closedNavigator.navigate(.thread(.existing(ref))))
        XCTAssertFalse(closedNavigator.canOpen(.threadAttachment))
        XCTAssertNil(ThreadMessageAttachmentsView.tapRoute(for: image, navigator: closedNavigator))
        XCTAssertNil(ThreadMessageAttachmentsView.tapRoute(for: file, navigator: closedNavigator))

        // Navigator with .threadAttachment registered -> image and file open the route; unknown stays non-tappable.
        let openRegistry = GoatDestinationRegistry()
        openRegistry.register(.thread) { _ in EmptyView() }
        openRegistry.register(.threadAttachment) { _ in EmptyView() }
        let openNavigator = GoatNavigator(registry: openRegistry, effects: .none) { _ in }
        XCTAssertTrue(openNavigator.navigate(.thread(.existing(ref))))
        XCTAssertTrue(openNavigator.canOpen(.threadAttachment))

        let imageRoute = ThreadMessageAttachmentsView.tapRoute(for: image, navigator: openNavigator)
        let fileRoute = ThreadMessageAttachmentsView.tapRoute(for: file, navigator: openNavigator)
        XCTAssertEqual(imageRoute, .threadAttachment(ref, attachmentId: image.id))
        XCTAssertEqual(fileRoute, .threadAttachment(ref, attachmentId: file.id))
        XCTAssertNil(ThreadMessageAttachmentsView.tapRoute(for: unknown, navigator: openNavigator))

        let openEntries = ThreadMessageAttachmentsView.entries(for: [image, file, unknown], navigator: openNavigator)
        XCTAssertEqual(openEntries.count, 3)
        if openEntries.count == 3 {
            XCTAssertEqual(openEntries[0].accessibilityLabel, "Open sim.png")
            XCTAssertEqual(openEntries[1].accessibilityLabel, "Open log.txt")
            XCTAssertEqual(openEntries[2].accessibilityLabel, "blob.dat")
            XCTAssertEqual(openEntries[0].tapRoute, imageRoute)
            XCTAssertEqual(openEntries[1].tapRoute, fileRoute)
            XCTAssertNil(openEntries[2].tapRoute)
        }

        let unwrappedFileRoute = try XCTUnwrap(fileRoute)
        XCTAssertTrue(openNavigator.navigate(unwrappedFileRoute))
        XCTAssertEqual(openNavigator.path.last, unwrappedFileRoute)
    }

    @MainActor
    func testUserBubbleWithAttachmentsRendersTallerThanTextOnlyBubble() throws {
        let baseMessage = ThreadMessageItem(
            id: "msg-text-only",
            role: .user,
            authorLabel: "You",
            body: "Compare the simulator screenshot against the build log.",
            timestampLabel: "",
            isStreaming: false
        )
        let attachedMessage = ThreadMessageItem(
            id: "msg-with-attachments",
            role: .user,
            authorLabel: "You",
            body: baseMessage.body,
            timestampLabel: "",
            isStreaming: false,
            attachments: [
                ThreadMessageAttachment(
                    id: "att-img-1",
                    kind: .image,
                    name: "nightly-sim-failure.png",
                    mimeType: "image/png",
                    sizeBytes: 248_320
                ),
                ThreadMessageAttachment(
                    id: "att-file-1",
                    kind: .file,
                    name: "nightly-build-report.pdf",
                    mimeType: "application/pdf",
                    sizeBytes: 1_572_864
                ),
            ]
        )

        for (palette, scheme) in [(GoatColorPalette.light, ColorScheme.light), (GoatColorPalette.dark, ColorScheme.dark)] {
            let plainImage = try renderBubble(baseMessage, palette: palette, scheme: scheme)
            let attachedImage = try renderBubble(attachedMessage, palette: palette, scheme: scheme)
            XCTAssertGreaterThan(
                attachedImage.height,
                plainImage.height + 100,
                "User bubble with attachments must render taller than text-only bubble in \(scheme)"
            )
        }
    }

    @MainActor
    func testSystemMessageRendersImageAndFileAttachments() throws {
        let attachments = [
            ThreadMessageAttachment(id: "image", kind: .image, name: "image.png", mimeType: "image/png", sizeBytes: 100),
            ThreadMessageAttachment(id: "file", kind: .file, name: "report.pdf", mimeType: "application/pdf", sizeBytes: 100),
        ]
        func message(_ attachments: [ThreadMessageAttachment]) -> ThreadMessageItem {
            ThreadMessageItem(id: "system", role: .system, authorLabel: "System", body: "Message", timestampLabel: "", isStreaming: false, attachments: attachments)
        }
        for (palette, scheme) in [(GoatColorPalette.light, ColorScheme.light), (GoatColorPalette.dark, ColorScheme.dark)] {
            let empty = try renderBubble(message([]), palette: palette, scheme: scheme)
            let image = try renderBubble(message(Array(attachments.prefix(1))), palette: palette, scheme: scheme)
            let both = try renderBubble(message(attachments), palette: palette, scheme: scheme)
            XCTAssertGreaterThan(image.height, empty.height, "image attachment row must render")
            XCTAssertGreaterThan(both.height, image.height, "file attachment row must render")
            if let directory = ProcessInfo.processInfo.environment["THREAD_FEED_EVIDENCE_DIR"] {
                let suffix = scheme == .dark ? "dark" : "light"
                let url = URL(fileURLWithPath: directory).appendingPathComponent("system-attachments-\(suffix).png")
                let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                CGImageDestinationAddImage(destination, both, nil)
                XCTAssertTrue(CGImageDestinationFinalize(destination))
            }
        }
    }

    @MainActor
    private func renderBubble(
        _ message: ThreadMessageItem,
        palette: GoatColorPalette,
        scheme: ColorScheme
    ) throws -> CGImage {
        let view = ThreadMessageCardView(
            message: message,
            streamingTail: nil,
            askDraftText: .constant(""),
            onResolveApproval: { _, _ in },
            onAnswerAsk: { _, _ in }
        )
        .padding(16)
        .frame(width: 390, alignment: .trailing)
        .background(ThreadRNFeedStyle.threadCanvas(for: palette).color)
        .environment(\.goatPalette, palette)
        .environment(\.colorScheme, scheme)

        let renderer = ImageRenderer(content: view)
        renderer.scale = 2
        return try XCTUnwrap(renderer.cgImage, "Expected ImageRenderer to produce CGImage for \(message.id)")
    }
}
