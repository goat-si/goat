import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class Wave8DPalettesAndAssetsTests: XCTestCase {
    // MARK: - Helpers

    private static var packageRootURL: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/mobile-ios
    }

    private struct PNGHeader {
        let width: UInt32
        let height: UInt32
        let bitDepth: UInt8
        let colorType: UInt8
    }

    private func parsePNGHeader(at url: URL) throws -> PNGHeader {
        let data = try Data(contentsOf: url)
        guard data.count >= 33 else {
            throw NSError(
                domain: "Wave8DPalettesAndAssetsTests",
                code: 1,
                userInfo: [NSLocalizedDescriptionKey: "PNG truncated (\(data.count) bytes < 33): \(url.lastPathComponent)"]
            )
        }
        let signature: [UInt8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]
        XCTAssertEqual(Array(data.prefix(8)), signature, "Invalid PNG signature: \(url.lastPathComponent)")
        let ihdrTag = String(decoding: data[12..<16], as: UTF8.self)
        XCTAssertEqual(ihdrTag, "IHDR", "Missing IHDR chunk: \(url.lastPathComponent)")

        func readUInt32BE(_ offset: Int) -> UInt32 {
            (UInt32(data[offset]) << 24)
                | (UInt32(data[offset + 1]) << 16)
                | (UInt32(data[offset + 2]) << 8)
                | UInt32(data[offset + 3])
        }

        return PNGHeader(
            width: readUInt32BE(16),
            height: readUInt32BE(20),
            bitDepth: data[24],
            colorType: data[25]
        )
    }

    // MARK: - 1. Six Curated Palettes Canon Sync

    func testAllSixCuratedPalettesMatchDesignSpecQuadsAndNormalizeAliases() {
        XCTAssertEqual(
            GoatThemePaletteID.allCases,
            [.stock, .goatChat, .grove, .ocean, .ember, .iris]
        )
        XCTAssertEqual(GoatThemePaletteID.allCases.count, 6)
        XCTAssertEqual(GoatColorPalette.curatedPalettes, GoatThemePaletteID.allCases)

        XCTAssertEqual(GoatThemePaletteID.stock.rawValue, "goat-code")
        XCTAssertEqual(GoatThemePaletteID.goatChat.rawValue, "goat-chat")
        XCTAssertEqual(GoatThemePaletteID.grove.rawValue, "grove")
        XCTAssertEqual(GoatThemePaletteID.ocean.rawValue, "ocean")
        XCTAssertEqual(GoatThemePaletteID.ember.rawValue, "ember")
        XCTAssertEqual(GoatThemePaletteID.iris.rawValue, "iris")

        // Alias normalization
        XCTAssertEqual(GoatThemePaletteID.normalize("goat-code"), .stock)
        XCTAssertEqual(GoatThemePaletteID.normalize("stock"), .stock)
        XCTAssertEqual(GoatThemePaletteID.normalize("DEFAULT"), .stock)
        XCTAssertEqual(GoatThemePaletteID.normalize("  goat  "), .stock)
        XCTAssertEqual(GoatThemePaletteID.normalize("goat-chat"), .goatChat)
        XCTAssertEqual(GoatThemePaletteID.normalize("GROVE"), .grove)
        XCTAssertEqual(GoatThemePaletteID.normalize("ocean"), .ocean)
        XCTAssertEqual(GoatThemePaletteID.normalize("ember"), .ember)
        XCTAssertEqual(GoatThemePaletteID.normalize("iris"), .iris)
        XCTAssertEqual(GoatThemePaletteID.normalize("unknown-theme"), .stock)
        XCTAssertEqual(GoatThemePaletteID.normalize(nil), .stock)

        // Exact DESIGN.md §2.1.1 / RN themePalettes quads
        let expected: [(GoatThemePaletteID, (String, String, String, String), (String, String, String, String))] = [
            (.stock, ("#FBFCFD", "#EFF1F5", "#FDFDFE", "#115EA6"), ("#16171A", "#24262C", "#2B2E35", "#83C1FF")),
            (.goatChat, ("#FDFBFC", "#F3EEF2", "#FEFCFD", "#9E315C"), ("#19161A", "#28242C", "#302B34", "#F3A1C5")),
            (.grove, ("#F9FCFA", "#ECF2EE", "#FCFEFD", "#126847"), ("#141916", "#222924", "#29322C", "#80D6A1")),
            (.ocean, ("#F9FBFE", "#ECF1F6", "#FCFDFD", "#105E9C"), ("#14181D", "#222831", "#29303B", "#84C5FF")),
            (.ember, ("#FDFBF9", "#F4EFEB", "#FEFDFC", "#99421C"), ("#1B1614", "#2B2521", "#342D28", "#F8B08A")),
            (.iris, ("#FBFAFE", "#F0EEF7", "#FDFCFF", "#6242A6"), ("#18161E", "#272431", "#302C3A", "#C1AFFF")),
        ]

        for (theme, lightExp, darkExp) in expected {
            XCTAssertFalse(theme.displayName.isEmpty)
            let lq = theme.quad(for: .light)
            XCTAssertEqual(lq.canvas.hexString, lightExp.0, "\(theme) light canvas")
            XCTAssertEqual(lq.surface.hexString, lightExp.1, "\(theme) light surface")
            XCTAssertEqual(lq.surfaceRaised.hexString, lightExp.2, "\(theme) light surfaceRaised")
            XCTAssertEqual(lq.accent.hexString, lightExp.3, "\(theme) light accent")

            let dq = theme.quad(for: .dark)
            XCTAssertEqual(dq.canvas.hexString, darkExp.0, "\(theme) dark canvas")
            XCTAssertEqual(dq.surface.hexString, darkExp.1, "\(theme) dark surface")
            XCTAssertEqual(dq.surfaceRaised.hexString, darkExp.2, "\(theme) dark surfaceRaised")
            XCTAssertEqual(dq.accent.hexString, darkExp.3, "\(theme) dark accent")

            // Resolved palettes wire the theme's exact raised/surface/accent tokens
            let lp = GoatColorPalette.resolved(theme: theme, for: .light)
            XCTAssertEqual(lp.screen.hexString, "#F1F2F4", "\(theme) light porcelain floor")
            XCTAssertEqual(lp.sheet.hexString, "#F1F2F4", "\(theme) light sheet")
            XCTAssertEqual(lp.card.hexString, lightExp.2, "\(theme) light card")
            XCTAssertEqual(lp.groupedCard.hexString, lightExp.1, "\(theme) light groupedCard")
            XCTAssertEqual(lp.focus.hexString, lightExp.3, "\(theme) light focus")
            XCTAssertEqual(lp.terminalCanvas.hexString, "#F5F6F8", "\(theme) light terminalCanvas")

            let dp = GoatColorPalette.resolved(theme: theme, for: .dark)
            XCTAssertEqual(dp.screen.hexString, "#0B0B0D", "\(theme) dark obsidian floor")
            XCTAssertEqual(dp.sheet.hexString, "#0B0B0D", "\(theme) dark sheet")
            XCTAssertEqual(dp.card.hexString, darkExp.1, "\(theme) dark card")
            XCTAssertEqual(dp.groupedCard.hexString, darkExp.2, "\(theme) dark groupedCard")
            XCTAssertEqual(dp.rowSelected.hexString, "#2C3038", "\(theme) dark neutral rowSelected")
            XCTAssertEqual(dp.focus.hexString, darkExp.3, "\(theme) dark focus")
            XCTAssertEqual(dp.terminalCanvas.hexString, "#101114", "\(theme) dark terminalCanvas")
        }
    }

    // MARK: - 2. WCAG 2.2 AA Contrast & Zero Legacy #181818 / #000000 Canvas

    func testAllSixPalettesLightAndDarkPassWCAGAAContrastAndForbidLegacyCanvas() {
        for theme in GoatThemePaletteID.allCases {
            for scheme in [ColorScheme.light, ColorScheme.dark] {
                let label = "\(theme.rawValue).\(scheme == .dark ? "dark" : "light")"
                let palette = theme.palette(for: scheme)
                let quad = theme.quad(for: scheme)

                let allSurfaces: [(String, GoatHexColor)] = [
                    ("screen", palette.screen),
                    ("card", palette.card),
                    ("groupedCard", palette.groupedCard),
                    ("sheet", palette.sheet),
                    ("recessedTray", palette.recessedTray),
                    ("rowSelected", palette.rowSelected),
                    ("quad.canvas", quad.canvas),
                    ("quad.surface", quad.surface),
                    ("quad.surfaceRaised", quad.surfaceRaised),
                    ("terminalCanvas", palette.terminalCanvas),
                    ("border", palette.border),
                ]

                // Zero legacy #181818 canvas and zero pure #000000 canvas
                for (surfName, surf) in allSurfaces {
                    XCTAssertNotEqual(
                        surf.hexString,
                        "#181818",
                        "\(label) \(surfName) must not use legacy #181818 canvas"
                    )
                    XCTAssertNotEqual(
                        surf.hexString,
                        "#000000",
                        "\(label) \(surfName) must not use pure #000000 canvas"
                    )
                }

                // Reading surfaces tested against all inks (>= 4.5:1 WCAG AA normal text)
                let readingSurfaces: [(String, GoatHexColor)] = [
                    ("screen", palette.screen),
                    ("card", palette.card),
                    ("groupedCard", palette.groupedCard),
                    ("sheet", palette.sheet),
                    ("recessedTray", palette.recessedTray),
                    ("rowSelected", palette.rowSelected),
                    ("quad.canvas", quad.canvas),
                ]

                let textInks: [(String, GoatHexColor)] = [
                    ("foreground", palette.foreground),
                    ("foregroundMuted", palette.foregroundMuted),
                    ("icon", palette.icon),
                    ("iconMuted", palette.iconMuted),
                ]

                let signalInks: [(String, GoatHexColor)] = [
                    ("focus", palette.focus),
                    ("attention", palette.attention),
                    ("warning", palette.warning),
                    ("danger", palette.danger),
                    ("statusOnline", palette.statusOnline),
                    ("prOpen", palette.prOpen),
                    ("prMerged", palette.prMerged),
                    ("prClosed", palette.prClosed),
                    ("prDraft", palette.prDraft),
                ]

                for (surfName, surf) in readingSurfaces {
                    for (inkName, ink) in textInks {
                        let ratio = ink.contrastRatio(against: surf)
                        XCTAssertGreaterThanOrEqual(
                            ratio,
                            4.5,
                            "\(label) text \(inkName) (\(ink.hexString)) on \(surfName) (\(surf.hexString)) = \(ratio) < 4.5:1"
                        )
                    }
                    for (inkName, ink) in signalInks {
                        let ratio = ink.contrastRatio(against: surf)
                        XCTAssertGreaterThanOrEqual(
                            ratio,
                            4.5,
                            "\(label) signal \(inkName) (\(ink.hexString)) on \(surfName) (\(surf.hexString)) = \(ratio) < 4.5:1"
                        )
                        XCTAssertGreaterThanOrEqual(ratio, 3.0)
                    }
                }

                // Monochrome primary CTA contrast
                XCTAssertGreaterThanOrEqual(
                    palette.primaryForeground.contrastRatio(against: palette.primary),
                    4.5,
                    "\(label) primary CTA contrast"
                )
                // Non-text UI fill contrast on recessed tray (>= 3.0:1 WCAG 1.4.11)
                XCTAssertGreaterThanOrEqual(
                    palette.primary.contrastRatio(against: palette.recessedTray),
                    3.0,
                    "\(label) primary fill on recessedTray"
                )
                // Diff & terminal surface readability
                XCTAssertGreaterThanOrEqual(
                    palette.diffAddForeground.contrastRatio(against: palette.diffAddSurface),
                    4.5,
                    "\(label) diffAdd"
                )
                XCTAssertGreaterThanOrEqual(
                    palette.diffRemoveForeground.contrastRatio(against: palette.diffRemoveSurface),
                    4.5,
                    "\(label) diffRemove"
                )
                XCTAssertGreaterThanOrEqual(
                    palette.diffHunkForeground.contrastRatio(against: palette.diffHunkSurface),
                    4.5,
                    "\(label) diffHunk"
                )
                XCTAssertGreaterThanOrEqual(
                    palette.terminalForeground.contrastRatio(against: palette.terminalCanvas),
                    4.5,
                    "\(label) terminalForeground"
                )
                XCTAssertGreaterThanOrEqual(
                    palette.terminalMuted.contrastRatio(against: palette.terminalCanvas),
                    4.5,
                    "\(label) terminalMuted"
                )

                // Raised card tonal separation above screen floor (PHIL-01)
                XCTAssertNotEqual(palette.card, palette.screen, "\(label) card != screen")
                XCTAssertNotEqual(palette.rowSelected, palette.card, "\(label) rowSelected != card")
                XCTAssertNotEqual(palette.border, palette.card, "\(label) border != card")
                XCTAssertGreaterThan(
                    palette.card.relativeLuminance,
                    palette.screen.relativeLuminance,
                    "\(label) card must lift above floor"
                )
                XCTAssertGreaterThan(
                    palette.card.contrastRatio(against: palette.screen),
                    1.05,
                    "\(label) card-vs-screen tonal step"
                )
                XCTAssertGreaterThan(
                    palette.rowSelected.contrastRatio(against: palette.card),
                    1.05,
                    "\(label) rowSelected-vs-card tonal step"
                )
            }
        }
    }

    // MARK: - 3. Dynamic Type Typography Floor (>= 12pt) & Korean Weight Hygiene

    func testDynamicTypeFloorNeverDropsBelow12ptAndScalesMonotonically() {
        XCTAssertEqual(GoatTypography.minimumPointSize, 12)

        // Direct clamping rejects arbitrary sub-floor, negative, NaN, and low-cap inputs
        XCTAssertEqual(GoatTypography.clampedPointSize(11.9), 12)
        XCTAssertEqual(GoatTypography.clampedPointSize(8), 12)
        XCTAssertEqual(GoatTypography.clampedPointSize(0), 12)
        XCTAssertEqual(GoatTypography.clampedPointSize(-10), 12)
        XCTAssertEqual(GoatTypography.clampedPointSize(.nan), 12)
        XCTAssertEqual(GoatTypography.clampedPointSize(-.infinity), 12)
        XCTAssertEqual(GoatTypography.clampedPointSize(10, minimum: 6, maximum: 9), 12)
        XCTAssertEqual(GoatTypography.clampedPointSize(20, minimum: 14, maximum: 18), 18)

        let orderedSizes: [DynamicTypeSize] = [
            .xSmall,
            .small,
            .medium,
            .large,
            .xLarge,
            .xxLarge,
            .xxxLarge,
            .accessibility1,
            .accessibility2,
            .accessibility3,
            .accessibility4,
            .accessibility5,
        ]
        XCTAssertEqual(orderedSizes.count, DynamicTypeSize.allCases.count)

        for role in GoatTypographyRole.allCases {
            XCTAssertGreaterThanOrEqual(
                role.basePointSize,
                GoatTypography.minimumPointSize,
                "\(role) basePointSize below 12pt floor"
            )
            var previous: CGFloat = 0
            for size in orderedSizes {
                let resolved = GoatTypography.scaledPointSize(for: role, dynamicTypeSize: size)
                XCTAssertGreaterThanOrEqual(
                    resolved,
                    12,
                    "\(role) at \(size) dropped below 12pt floor: \(resolved)"
                )
                XCTAssertGreaterThanOrEqual(
                    resolved,
                    previous,
                    "\(role) failed monotonic Dynamic Type scaling at \(size)"
                )
                previous = resolved
            }
            // Accessibility sizes must actually scale above base size
            let ax3 = GoatTypography.scaledPointSize(for: role, dynamicTypeSize: .accessibility3)
            XCTAssertGreaterThan(ax3, role.basePointSize, "\(role) did not scale up for AX3")
        }

        // Korean bold >= 600 (semibold) and body letter-spacing == 0 (DESIGN.md §8.1)
        let ko = Locale(identifier: "ko_KR")
        let en = Locale(identifier: "en_US")
        XCTAssertEqual(GoatTypography.resolvedWeight(for: .rowTitle, locale: en), .medium)
        XCTAssertEqual(GoatTypography.resolvedWeight(for: .rowTitle, locale: ko), .semibold)
        XCTAssertEqual(GoatTypography.resolvedWeight(for: .pill, locale: ko), .semibold)
        XCTAssertEqual(GoatTypography.resolvedWeight(for: .body, locale: ko, isEmphasized: true), .semibold)
        XCTAssertEqual(GoatTypography.resolvedWeight(for: .body, locale: en, isEmphasized: true), .semibold)
        XCTAssertEqual(GoatTypography.tracking(for: .body, locale: ko), 0)

        // Ensure allowed weights stay strictly within {regular, medium, semibold} (zero bold/heavy/black)
        let allowedWeights: Set<Font.Weight> = [.regular, .medium, .semibold]
        for role in GoatTypographyRole.allCases {
            for locale in [en, ko] {
                for emphasized in [false, true] {
                    let w = GoatTypography.resolvedWeight(for: role, locale: locale, isEmphasized: emphasized)
                    XCTAssertTrue(allowedWeights.contains(w), "Disallowed font weight \(w) for \(role)")
                }
            }
        }
    }

    // MARK: - 4. Native iOS Assets.xcassets & AppIcon.appiconset Validation

    func testAssetsCatalogAndAppIconSetLightDarkTinted1024PNGsAreValid() throws {
        let assetsURL = Self.packageRootURL
            .appendingPathComponent("Resources", isDirectory: true)
            .appendingPathComponent("Assets.xcassets", isDirectory: true)

        // Root Assets.xcassets/Contents.json
        let rootContentsURL = assetsURL.appendingPathComponent("Contents.json")
        let rootData = try Data(contentsOf: rootContentsURL)
        let rootJSON = try XCTUnwrap(JSONSerialization.jsonObject(with: rootData) as? [String: Any])
        let rootInfo = try XCTUnwrap(rootJSON["info"] as? [String: Any])
        XCTAssertEqual(rootInfo["author"] as? String, "xcode")
        XCTAssertEqual(rootInfo["version"] as? Int, 1)

        // Nightly (GOAT2Native) has its own icon colour, so all six images differ.
        var fileDigests = Set<Data>()
        for (name, expectedDigests) in [("AppIcon", 3), ("AppIconNightly", 6)] {
            // <name>.appiconset/Contents.json
            let appIconURL = assetsURL.appendingPathComponent("\(name).appiconset", isDirectory: true)
            let appIconContentsURL = appIconURL.appendingPathComponent("Contents.json")
            let iconContentsData = try Data(contentsOf: appIconContentsURL)
            let iconJSON = try XCTUnwrap(JSONSerialization.jsonObject(with: iconContentsData) as? [String: Any])
            let iconInfo = try XCTUnwrap(iconJSON["info"] as? [String: Any])
            XCTAssertEqual(iconInfo["author"] as? String, "xcode")
            XCTAssertEqual(iconInfo["version"] as? Int, 1)

            let images = try XCTUnwrap(iconJSON["images"] as? [[String: Any]])
            XCTAssertEqual(images.count, 3, "\(name) must declare Light, Dark, and Tinted 1024x1024 entries")

            var seenModes = Set<String>()

            for entry in images {
                XCTAssertEqual(entry["idiom"] as? String, "universal")
                XCTAssertEqual(entry["platform"] as? String, "ios")
                XCTAssertEqual(entry["size"] as? String, "1024x1024")
                let filename = try XCTUnwrap(entry["filename"] as? String)

                if let appearances = entry["appearances"] as? [[String: String]], let first = appearances.first {
                    XCTAssertEqual(first["appearance"], "luminosity")
                    let value = try XCTUnwrap(first["value"])
                    seenModes.insert(value)
                    if value == "dark" {
                        XCTAssertEqual(filename, "\(name)-Dark.png")
                    } else if value == "tinted" {
                        XCTAssertEqual(filename, "\(name)-Tinted.png")
                    } else {
                        XCTFail("Unexpected luminosity appearance value: \(value)")
                    }
                } else {
                    seenModes.insert("light")
                    XCTAssertEqual(filename, "\(name)-Light.png")
                }

                let pngURL = appIconURL.appendingPathComponent(filename)
                let header = try parsePNGHeader(at: pngURL)
                XCTAssertEqual(header.width, 1024, "\(filename) width must be 1024")
                XCTAssertEqual(header.height, 1024, "\(filename) height must be 1024")
                XCTAssertEqual(header.bitDepth, 8, "\(filename) bit depth must be 8")
                // iOS App Store icons must be opaque (colorType 2 = RGB, 0 = Grayscale; no alpha channel 4/6)
                XCTAssertTrue(
                    header.colorType == 2 || header.colorType == 0,
                    "\(filename) must be opaque RGB/Grayscale PNG (got colorType \(header.colorType))"
                )
                fileDigests.insert(try Data(contentsOf: pngURL))
            }

            XCTAssertEqual(seenModes, ["light", "dark", "tinted"])
            XCTAssertEqual(fileDigests.count, expectedDigests, "Light, Dark, and Tinted icons must be distinct rendered assets")
        }
    }

    func testOnlyTheNightlyAppTargetSelectsTheNightlyIcon() throws {
        let project = try String(contentsOf: Self.packageRootURL.appendingPathComponent("project.yml"), encoding: .utf8)
        XCTAssertEqual(project.components(separatedBy: "ASSETCATALOG_COMPILER_APPICON_NAME").count - 1, 1)
        let fromNightly = try XCTUnwrap(project.components(separatedBy: "\n  GOAT2Native:\n").last)
        let nightly = try XCTUnwrap(fromNightly.components(separatedBy: "\n  GOAT2NativeDev:\n").first)
        XCTAssertTrue(nightly.contains("ASSETCATALOG_COMPILER_APPICON_NAME: AppIconNightly"))
    }
}
