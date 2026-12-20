import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class PreferencesBoundaryTests: XCTestCase {
    func testMalformedTimestampsCannotAuthorizeAnOlderSource() {
        for timestamp in ["false", "1.5", "-1", "1e20"] {
            let raw = #"{"payload":"{}","updatedAt":\#(timestamp)}"#
            XCTAssertNil(LegacyPreferencesCutover.parseFallbackEnvelope(raw))
        }
    }

    @MainActor
    func testFillUsesCurrentBytesAndDoesNotClobberCorruptNativeDocument() throws {
        let storage = MemoryPreferenceStorage()
        let preferences = SettingsPreferences(storage: storage)
        storage.data = Data(#"{"themeId":"ocean"}"#.utf8)
        let source = #"{"themeId":"grove","language":"ko"}"#
        XCTAssertEqual(preferences.fillMissingTopLevelKeys(fromJSON: source)?.copied, 1)
        XCTAssertEqual(preferences.document.themeId, "ocean")
        storage.data = Data("broken".utf8)
        XCTAssertNil(preferences.fillMissingTopLevelKeys(fromJSON: source))
        XCTAssertEqual(storage.data, Data("broken".utf8))
    }
}
