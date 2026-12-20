import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory host models")
struct SettingsMemoryHostModelsTests {
    @Test func decodesHostFileWithoutOptionalPresentationFields() throws {
        let json = """
        {"path":"MEMORY.md","kind":"l1","bytes":12,"revision":"rev-1",
         "updatedAt":"2000-01-01T00:00:00Z","synced":true,"virtualMerged":false,"hasConflict":false}
        """
        let file = try JSONDecoder().decode(GoatCoreMemoryFileEntry.self, from: Data(json.utf8))
        #expect(file.path == "MEMORY.md")
        #expect(file.revision == "rev-1")
        #expect(file.title == nil)
        #expect(!file.hasConflict)
    }

    @Test func keepsEntityKindAndFileHistoryFromHost() throws {
        let entryJSON = """
        {"path":"entities/a.md","kind":"entity","bytes":12,"revision":"rev-1",
         "updatedAt":"2000-01-01T00:00:00Z","synced":true,"virtualMerged":false,
         "hasConflict":false,"entityKind":"person"}
        """
        let documentJSON = """
        {"path":"entities/a.md","kind":"entity","content":"Current","revision":"rev-1",
         "bytes":12,"updatedAt":"2000-01-01T00:00:00Z","synced":true,"virtualMerged":false,
         "conflicts":[],"history":[{"revision":"rev-0","at":"2000-01-01T00:00:00Z",
         "actor":"device","content":"Previous"}]}
        """
        let decoder = JSONDecoder()
        let entry = try decoder.decode(GoatCoreMemoryFileEntry.self, from: Data(entryJSON.utf8))
        let document = try decoder.decode(GoatCoreMemoryFileDocument.self, from: Data(documentJSON.utf8))
        #expect(entry.entityKind == "person")
        #expect(document.history?.first?.content == "Previous")
    }
}
