import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// RN send semantics at 65516bca12. Citations live on the production types.
final class S8SendSemanticsTests: XCTestCase {

    func testDeliveryDeferredMatchesConnectionQueueAndUploads() {
        XCTAssertFalse(ComposerSendPresentation.deliveryDeferred(
            phase: .connected, queueCount: 0, attachmentUploading: false
        ))
        XCTAssertTrue(ComposerSendPresentation.deliveryDeferred(
            phase: .offline, queueCount: 0, attachmentUploading: false
        ))
        XCTAssertTrue(ComposerSendPresentation.deliveryDeferred(
            phase: .reconnecting, queueCount: 0, attachmentUploading: false
        ))
        XCTAssertTrue(ComposerSendPresentation.deliveryDeferred(
            phase: .connected, queueCount: 1, attachmentUploading: false
        ))
        XCTAssertTrue(ComposerSendPresentation.deliveryDeferred(
            phase: .connected, queueCount: 0, attachmentUploading: true
        ))
    }


    func testPreferencesDecodeFollowUpAndEnterBehaviorFromGoatPreferencesBlob() throws {
        let full = ComposerPreferences.decode(jsonData: Data(
            #"{"themeId":"porcelain","followUpBehavior":"queue","composerEnterBehavior":"newline"}"#.utf8
        ))
        XCTAssertEqual(full.followUpBehavior, .queue)
        XCTAssertEqual(full.enterBehavior, .newline)

        let unknown = ComposerPreferences.decode(jsonData: Data(
            #"{"followUpBehavior":"restart","composerEnterBehavior":"ask"}"#.utf8
        ))
        XCTAssertEqual(unknown, .default)
        XCTAssertEqual(ComposerPreferences.decode(jsonData: nil), .default)
        XCTAssertEqual(ComposerPreferences.decode(jsonData: Data("[]".utf8)), .default)

        let suite = "s8-preferences-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defaults.removePersistentDomain(forName: suite)
        defaults.set(
            try JSONSerialization.data(withJSONObject: ["followUpBehavior": "queue"]),
            forKey: ComposerPreferences.storageKey
        )
        let loaded = ComposerPreferences.load(from: defaults)
        XCTAssertEqual(loaded.followUpBehavior, .queue)
        XCTAssertEqual(loaded.enterBehavior, .send)
        XCTAssertEqual(ComposerPreferences.storageKey, "goat.preferences")
        defaults.removePersistentDomain(forName: suite)
    }




}
