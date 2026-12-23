import XCTest
@testable import GoatMobileiOSCore

/// Build 28: a colour the web app saved by name is the same choice in the phone's pickers.
final class Build28BotColorPresetTests: XCTestCase {
    func testEveryNamedPresetIsItsOwnOption() {
        XCTAssertEqual(SettingsBotColorOption.all.count, 11)
        XCTAssertEqual(SettingsBotColorOption.all.map { $0.name.lowercased() }, BotFacePresets.colors.map(\.id))
        for color in BotFacePresets.colors {
            for saved in [color.id, color.id.capitalized, color.id.uppercased(), " \(color.id)\n",
                          color.hex, color.hex.lowercased(), String(color.hex.dropFirst())] {
                XCTAssertEqual(SettingsBotColorOption.preset(for: saved)?.name.lowercased(), color.id, saved)
                XCTAssertEqual(SettingsBotColorOption.selection(saved), color.hex, saved)
                XCTAssertTrue(SettingsBotColorOption.isSame(saved, color.hex), saved)
            }
        }
    }

    /// The picker needs a row for exactly what it shows, or it draws an empty value.
    func testAnythingElseStaysCustomAndUnchanged() {
        for saved in ["#123456", "#64748B", "#fff", "teal", ""] {
            XCTAssertNil(SettingsBotColorOption.preset(for: saved), saved)
            XCTAssertEqual(SettingsBotColorOption.selection(saved), saved)
        }
        XCTAssertNil(SettingsBotColorOption.preset(for: nil))
    }

    func testANameAndItsHexCodeAreNoChange() {
        XCTAssertTrue(SettingsBotColorOption.isSame("zinc", "#18181b"))
        XCTAssertTrue(SettingsBotColorOption.isSame(nil, nil))
        XCTAssertTrue(SettingsBotColorOption.isSame("#ABCDEF", "#abcdef"))
        XCTAssertFalse(SettingsBotColorOption.isSame(nil, "zinc"))
        XCTAssertFalse(SettingsBotColorOption.isSame("clay", "zinc"))
    }

    func testPickingTheSavedColourAgainSendsNothing() {
        let saved = GoatBotMemberProfile(name: "Helper", color: "zinc")
        var edited = saved
        edited.color = SettingsBotColorOption.picked("#B4644A", saved: saved.color)
        XCTAssertEqual((edited.changes(from: saved)["face"] as? [String: Any])?["color"] as? String, "#B4644A")
        edited.color = SettingsBotColorOption.picked("#18181B", saved: saved.color)
        XCTAssertEqual(edited.color, "zinc")
        XCTAssertTrue(edited.changes(from: saved).isEmpty)
    }

    func testTheThreePickersAskForThePresetAndCompareNoText() throws {
        let features = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/Features")
        for path in ["Bots/Chat/GoatBotMemberEditorSheet.swift", "Bots/Tab/NewBotLookRows.swift", "Settings/Bot/SettingsBotProfileSection.swift"] {
            let text = try String(contentsOf: features.appendingPathComponent(path), encoding: .utf8)
            XCTAssertTrue(text.contains("SettingsBotColorOption.preset(for:"), path)
            XCTAssertTrue(text.contains("SettingsBotColorOption.selection"), path)
            XCTAssertFalse(text.contains("SettingsBotColorOption.all.contains"), path)
        }
    }
}
