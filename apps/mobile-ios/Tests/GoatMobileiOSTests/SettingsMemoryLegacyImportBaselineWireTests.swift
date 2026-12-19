import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory import baseline wire values")
struct SettingsMemoryLegacyImportBaselineWireTests {
    @Test func baselineRejectsInvalidFingerprintAndUnexpectedFields() {
        let badDigest = #"{"sourceItemKey":"key-0","sourceFingerprint":"invalid","scope":{"kind":"user"},"locallyEdited":false}"#
        let extra = #"{"sourceItemKey":"key-0","sourceFingerprint":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","scope":{"kind":"user"},"locallyEdited":false,"unexpected":true}"#
        for json in [badDigest, extra] {
            #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryImportBaseline.self, from: Data(json.utf8)) }
        }
    }
    @Test func validBaselineRoundTripsWithoutExposingItsSourceInDebugOutput() throws {
        let marker = "synthetic-private-source"
        let json = #"{"sourceItemKey":"synthetic-private-source","sourceFingerprint":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","scope":{"kind":"user"},"locallyEdited":true}"#
        let baseline = try JSONDecoder().decode(GoatCoreLegacyMemoryImportBaseline.self, from: Data(json.utf8))
        #expect(try JSONDecoder().decode(GoatCoreLegacyMemoryImportBaseline.self, from: JSONEncoder().encode(baseline)) == baseline)
        #expect(!String(reflecting: baseline).contains(marker))
    }

}
