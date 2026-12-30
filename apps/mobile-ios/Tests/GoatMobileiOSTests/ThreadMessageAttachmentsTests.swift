import CoreGraphics
import Foundation
import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class ThreadMessageAttachmentsTests: XCTestCase {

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
}
