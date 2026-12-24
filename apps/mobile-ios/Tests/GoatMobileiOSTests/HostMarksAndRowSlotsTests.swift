import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// The `marks` tokens and the thread row arrangement of the computer the phone follows.
@MainActor
final class HostMarksAndRowSlotsTests: XCTestCase {
    private func look(_ marks: String, layout: String = "{}", colors: String = "{}", variants: String = "{}") -> HostLook? {
        HostLook(json: #"{"appearance":{"themeMode":"system","themeId":"t","environmentTheme":{"id":"t","label":"T","appearance":"light","colors":\#(colors),"variants":\#(variants),"marks":\#(marks)},"layout":\#(layout)}}"#)
    }

    func testMarkTokensAreReadWithTheAppearancesOwnOverThem() throws {
        let look = try XCTUnwrap(look(
            ##"{"shape":"pill","intensity":"high","ranks":{"1":"#112233","9":"#fff"},"tones":{"good":"#00aa00","odd":"#fff"}}"##,
            variants: ##"{"dark":{"marks":{"shape":"underline","tones":{"good":"#00ff00"}}}}"##
        ))
        let light = try XCTUnwrap(look.lightMarks), dark = try XCTUnwrap(look.darkMarks)
        XCTAssertEqual(light.shape, .pill)
        XCTAssertEqual(light.intensity, .high)
        XCTAssertEqual(light.ranks, [1: GoatHexColor(hex: 0x112233)])
        XCTAssertEqual(light.tones, [.good: GoatHexColor(hex: 0x00AA00)])
        XCTAssertEqual(dark.shape, .underline)
        XCTAssertEqual(dark.intensity, .high, "what the variant leaves out comes from the theme")
        XCTAssertEqual(dark.tones[.good], GoatHexColor(hex: 0x00FF00))
    }

    func testStrangeValuesFallBackOneByOne() throws {
        let marks = try XCTUnwrap(look(##"{"shape":7,"intensity":"loud","ranks":[1],"tones":{"warn":{"a":1},"good":"var(--x)","danger":"#c00"},"new":null}"##)?.lightMarks)
        XCTAssertEqual(marks.shape, .highlighter)
        XCTAssertEqual(marks.intensity, .low)
        XCTAssertEqual(marks.tones, [.danger: GoatHexColor(hex: 0xCC0000)])
        for odd in ["null", "[]", "3", #""x""#] {
            let look = try XCTUnwrap(look(odd, layout: odd))
            XCTAssertNil(look.lightMarks)
            XCTAssertNil(look.rowSlots)
        }
    }

    func testIntensityChoosesTheRanksThatAreDrawn() {
        for (intensity, ranks) in [(GoatMarkTheme.Intensity.off, []), (.low, [1]), (.medium, [1, 2]), (.high, [1, 2, 3])] {
            var marks = GoatMarkTheme()
            marks.intensity = intensity
            let palette = GoatColorPalette.light.drawingMarks(marks)
            XCTAssertEqual((1...3).filter { palette.look(of: InlineMark(rank: $0)) != nil }, ranks, "\(intensity)")
        }
        var none = GoatMarkTheme()
        none.shape = .none
        XCTAssertNil(GoatColorPalette.light.drawingMarks(none).look(of: InlineMark(rank: 1)))
    }

    func testWordsAndLinesCanBeReadInAnyThemeColor() throws {
        let colors: [UInt32] = [0x000000, 0xFFFFFF, 0xFFFF00, 0x0000FF, 0x15171B, 0xF1F2F5, 0x757575, 0x777777, 0x797979, 0x7B7B7B, 0x808080]
        for base in [GoatColorPalette.light, .dark] {
            for color in colors.map(GoatHexColor.init(hex:)) {
                for shape in [GoatMarkTheme.Shape.highlighter, .plate, .band, .pill, .underline] {
                    var marks = GoatMarkTheme(shape: shape, intensity: .high)
                    marks.tones = Dictionary(uniqueKeysWithValues: InlineMark.Tone.allCases.map { ($0, color) })
                    let palette = base.drawingMarks(marks)
                    for rank in 1...3 {
                        let look = try XCTUnwrap(palette.look(of: InlineMark(rank: rank, tone: .danger)))
                        if let ink = look.ink {
                            XCTAssertEqual(rank, 1)
                            XCTAssertGreaterThanOrEqual(ink.contrastRatio(against: look.color), 4.5, color.hexString)
                        } else {
                            for surface in [palette.screen, palette.card, palette.groupedCard, palette.rowSelected] {
                                XCTAssertGreaterThanOrEqual(look.color.contrastRatio(against: surface), 3, color.hexString)
                            }
                        }
                    }
                }
            }
        }
    }

    func testRanksAndTonesTakeTheContractsColors() throws {
        var marks = GoatMarkTheme(shape: .plate, intensity: .high)
        marks.ranks = [1: GoatHexColor(hex: 0x101010), 2: GoatHexColor(hex: 0x202020)]
        marks.tones = [.neutral: GoatHexColor(hex: 0x303030)]
        let palette = GoatColorPalette.light.drawingMarks(marks)
        XCTAssertEqual(palette.look(of: InlineMark(rank: 1)), GoatMarkLook(shape: .plate, color: GoatHexColor(hex: 0x101010), ink: GoatHexColor(hex: 0xFFFFFF), lineWidth: 0, isBold: true))
        XCTAssertEqual(palette.look(of: InlineMark(rank: 2)), GoatMarkLook(shape: .underline, color: GoatHexColor(hex: 0x202020), ink: nil, lineWidth: 2, isBold: true))
        XCTAssertEqual(palette.look(of: InlineMark(rank: 3)), GoatMarkLook(shape: .underline, color: GoatHexColor(hex: 0x303030), ink: nil, lineWidth: 1, isBold: false))
        XCTAssertEqual(palette.look(of: InlineMark(rank: 1, tone: .good))?.color, GoatHexColor(hex: 0x15803D))
        XCTAssertNil(GoatColorPalette.light.look(of: InlineMark(rank: 1)), "a theme without marks draws none")
    }

    func testMarksFollowTheComputerOnlyWhileSyncIsOn() async throws {
        let store = HostThemeStore(retryDelays: [.zero])
        await store.follow(.init(machineID: "m", isConnected: true, follows: true)) { _ in
            #"{"appearance":{"themeMode":"system","themeId":"t","environmentTheme":{"id":"t","appearance":"light","colors":{},"marks":{"shape":"pill"}},"layout":{"sidebarRowSlots":{"hidden":["agents"]}}}}"#
        }
        var document = SettingsPreferenceDocument()
        XCTAssertEqual(store.marks(for: .light, document: document).shape, .pill)
        XCTAssertNotNil(store.rowSlots(document: document))
        document.syncHostTheme = false
        XCTAssertEqual(store.marks(for: .light, document: document), .plain)
        XCTAssertNil(store.rowSlots(document: document))
        // High contrast builds a new palette. The marks go on after it.
        document.syncHostTheme = true
        document.appearanceContrast = SettingsAppearanceContrast.high
        let palette = document.rootPalette(host: nil, scheme: .light).drawingMarks(store.marks(for: .light, document: document))
        XCTAssertEqual(palette.marks.shape, .pill)
    }

    // MARK: - Row slots

    private func items(_ slots: ThreadRowSlots?) -> [[String]]? {
        slots?.lines.map { $0.parts.map { $0.item.rawValue + ($0.wraps ? ":wrap" : "") } }
    }

    func testTheContractsArrangementWithoutDesktopItems() {
        let slots = ThreadRowSlots([
            "top": ["projectIcon", "projectName", "spacer", "time"], "middle": ["title:wrap"],
            "bottom": ["environment:wide", "spacer", "terminals", "subagents", "pullRequest", "issues", "agents"],
            "hidden": ["branch:wide"], "keep": [String](),
        ] as [String: Any])
        XCTAssertEqual(items(slots), [
            ["projectIcon", "projectName", "spacer", "time"], ["title:wrap"], ["environment", "spacer", "pullRequest", "agents"],
        ])
    }

    func testAnItemNoLineNamesIsNotDrawnButTheTitleIs() throws {
        XCTAssertEqual(items(ThreadRowSlots(["bottom": ["agents"]])), [["title"], ["agents"]])
        XCTAssertEqual(items(ThreadRowSlots(["top": ["time"], "middle": ["environment"], "hidden": ["title"]])), [["time"], ["title", "environment"]])
        let hidden = try XCTUnwrap(ThreadRowSlots(["hidden": ["title", "time", "agents", "spacer"]]))
        XCTAssertEqual(items(hidden), [["title", "spacer"], ["projectIcon", "projectName", "spacer", "pullRequest", "environment"]])
        XCTAssertFalse(hidden.draws(.time))
        XCTAssertTrue(hidden.draws(.pullRequest))
    }

    func testAKeptLineStaysWhenItIsEmpty() throws {
        let slots = try XCTUnwrap(ThreadRowSlots(["top": ["title"], "bottom": ["issues"], "keep": ["bottom", "top", 3] as [Any]]))
        XCTAssertEqual(slots.lines.map(\.keepsHeight), [false, true])
        XCTAssertEqual(items(slots), [["title"], []])
    }

    func testOddShapesMeanToday() {
        XCTAssertEqual(items(ThreadRowSlots(["top": ["title", "title", 4, NSNull(), "time"] as [Any]])), [["title", "time"]])
        XCTAssertEqual(ThreadRowSlots(["top": Array(repeating: "spacer", count: 50) + ["title"]])?.lines[0].parts.filter { $0.item == .spacer }.count, 6)
        for odd in [NSNull(), 3, "x", [1], [String: Any](), ["top": "title"], ["top": ["issues"]], ["hidden": ["branch"]], ["keep": ["middle"]]] as [Any] {
            XCTAssertNil(ThreadRowSlots(odd), "\(odd)")
        }
        XCTAssertNil(ThreadRowSlots(nil))
    }
}
