import Testing
@testable import GoatMobileiOSCore

// RN Goat2Memory.ts:35-56 groups conflicts before paths and discards blank content lines.
@Suite("Settings Memory formatting")
struct SettingsMemoryFormattingTests {
    @Test func conflictOverridesBotPathAndKindsMapToGroups() {
        #expect(SettingsMemoryFormatting.group(path: "bots/a/USER.md", kind: "l1", hasConflict: true) == "conflicts")
        #expect(SettingsMemoryFormatting.group(path: "bots/a/USER.md", kind: "l1", hasConflict: false) == "bots")
        #expect(SettingsMemoryFormatting.group(path: "projects/a.md", kind: "work", hasConflict: false) == "projects")
        #expect(SettingsMemoryFormatting.group(path: "entities/a.md", kind: "people", hasConflict: false) == "people")
        #expect(SettingsMemoryFormatting.group(path: "elsewhere", kind: "future", hasConflict: false) == "other")
    }

    @Test func contentPreservesLeadingWhitespaceButOmitsBlankLines() {
        #expect(SettingsMemoryFormatting.contentLines("  First  \n \nSecond\t\n") == ["  First", "Second"])
    }
}
