import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory import contract validation")
struct SettingsMemoryLegacyImportContractTests {
    @Test func importProfileRequiresCanonicalSourceAndKnownFormat() {
        let invalidID = #"{"sourceId":"invalid","format":"codex","parserVersion":"1","profile":"synthetic","label":"Synthetic"}"#
        let invalidFormat = #"{"sourceId":"00000000-0000-4000-8000-000000000025","format":"unknown","parserVersion":"1","profile":"synthetic","label":"Synthetic"}"#
        for json in [invalidID, invalidFormat] {
            #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryImportProfile.self, from: Data(json.utf8)) }
        }
    }
    @Test func importPreviewRejectsUnknownIssuesAndInvalidIDs() {
        let unknown = #"{"sourceItemKey":"key-0","byteCount":1,"mappingRequired":false,"issue":"unknown_issue"}"#
        let invalidID = #"{"sourceItemKey":"key-0","byteCount":1,"mappingRequired":false,"memoryId":"invalid"}"#
        for json in [unknown, invalidID] {
            #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryImportPreviewItem.self, from: Data(json.utf8)) }
        }
    }
    @Test func importRequestRejectsFieldsFromAnotherAction() {
        let json = #"{"memorySpaceId":"00000000-0000-4000-8000-000000000001","action":"discover","format":"codex","operationId":"00000000-0000-4000-8000-000000000010"}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryImportInput.self, from: Data(json.utf8)) }
    }
    @Test func importComparisonDoesNotExposeBodiesInDebugDescription() {
        let marker = "Synthetic private comparison"
        let result = GoatCoreLegacyMemoryImportResult.compare(sourceText: marker, savedText: marker)
        #expect(!String(reflecting: result).contains(marker))
        #expect(!String(describing: result).contains(marker))
    }

    @Test func userScopeCannotCarryAProjectAndOptionalProjectCannotBeNull() {
        let mixed = #"{"sourceItemKey":"key-0","sourceFingerprint":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","scope":{"kind":"user"},"project":{"environmentId":"synthetic-selected-tunnel","projectId":"synthetic-project"}}"#
        let nullProject = #"{"sourceItemKey":"key-0","sourceFingerprint":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","scope":{"kind":"user"},"project":null}"#
        for json in [mixed, nullProject] {
            #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryImportSelector.self, from: Data(json.utf8)) }
        }
    }

}
