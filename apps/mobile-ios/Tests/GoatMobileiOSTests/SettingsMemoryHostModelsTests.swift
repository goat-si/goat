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
}
