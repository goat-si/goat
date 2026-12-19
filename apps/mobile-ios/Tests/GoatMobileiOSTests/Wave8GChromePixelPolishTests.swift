import CoreGraphics
import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Wave 8G-iOS regression, rendered-pixel contrast, and contract suite locking all 6 systemic pixel-defect fixes
/// in `GoatChromeComponents.swift`:
/// 1. Plain `TextField`, accessible placeholder contrast, and full 44pt focus forwarding in `GoatSearchField`
/// 2. Single-layer capsule fill + `strokeBorder` + custom plain `ButtonStyle` (zero clip/rect ghost lines)
/// 3. Rendered-pixel verified high-contrast disabled buttons/icons (`>= 4.5:1`, no `PlainButtonStyle` dimming)
/// 4. Single-line non-wrapping capsule pills (`GoatRouteBadge`, `GoatFilterChip`, buttons)
/// 5. Reusable `GoatHorizontalChipStrip` with LTR + RTL 16pt trailing fade mask verified by rendered alpha
/// 6. Typography floor (`>= 12pt`, including `minimumScaleFactor`) and touch-target floor (`>= 44pt`)
final class Wave8GChromePixelPolishTests: XCTestCase {
    private static var chromeComponentsURL: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/mobile-ios
            .appendingPathComponent("Sources/DesignSystem/GoatChromeComponents.swift")
    }

    private func loadChromeSource() throws -> String {
        try String(contentsOf: Self.chromeComponentsURL, encoding: .utf8)
    }

    /// Extracts a single `public struct <Name>...` declaration block from `source` for per-component assertions.
    /// Uses a strict identifier boundary so `GoatSearchField` never matches `GoatSearchFieldStyle`, while still
    /// supporting generic declarations such as `GoatHorizontalChipStrip<Content: View>`.
    private func extractStructBody(_ structName: String, from source: String) throws -> String {
        let escaped = NSRegularExpression.escapedPattern(for: structName)
        let regex = try NSRegularExpression(pattern: #"public\s+struct\s+\#(escaped)(?=\s*(?:<|:|\{))"#)
        let fullRange = NSRange(source.startIndex..., in: source)
        guard let match = regex.firstMatch(in: source, range: fullRange),
              let matchRange = Range(match.range, in: source) else {
            XCTFail("Missing declaration for public struct \(structName)")
            return ""
        }
        let start = matchRange.lowerBound
        var depth = 0
        var opened = false
        var index = start
        while index < source.endIndex {
            let ch = source[index]
            if ch == "{" {
                depth += 1
                opened = true
            } else if ch == "}" {
                depth -= 1
                if opened && depth == 0 {
                    return String(source[start...index])
                }
            }
            index = source.index(after: index)
        }
        XCTFail("Unclosed struct declaration for public struct \(structName)")
        return String(source[start...])
    }

    // MARK: - 1. Programmatic WCAG 2.2 Contrast Assertions (Enabled & Disabled, Light & Dark)

    func testPrimaryButtonContrastEnabledAndDisabledInLightAndDark() {
        for (schemeName, palette) in [("light", GoatColorPalette.light), ("dark", GoatColorPalette.dark)] {
            let enabled = GoatChromeStyleResolver.primaryButton(palette: palette, isEnabled: true)
            let disabled = GoatChromeStyleResolver.primaryButton(palette: palette, isEnabled: false)

            let enabledRatio = enabled.foreground.contrastRatio(against: enabled.background)
            let disabledRatio = disabled.foreground.contrastRatio(against: disabled.background)

            XCTAssertGreaterThanOrEqual(
                enabledRatio, 4.5,
                "\(schemeName) enabled GoatPrimaryButton contrast \(enabledRatio) is below WCAG AA 4.5:1"
            )
            XCTAssertGreaterThanOrEqual(
                disabledRatio, 4.5,
                "\(schemeName) disabled GoatPrimaryButton label contrast \(disabledRatio) must meet 4.5:1 AA readability"
            )
            XCTAssertNotEqual(enabled.background, disabled.background, "\(schemeName) disabled primary fill must differ from enabled")
            XCTAssertNotEqual(enabled.foreground, disabled.foreground, "\(schemeName) disabled primary ink must differ from enabled")
            XCTAssertNotNil(disabled.border, "\(schemeName) disabled primary pill should carry a recessed border")
        }
    }

    func testSecondaryButtonContrastEnabledDestructiveAndDisabledInLightAndDark() {
        for (schemeName, palette) in [("light", GoatColorPalette.light), ("dark", GoatColorPalette.dark)] {
            let enabled = GoatChromeStyleResolver.secondaryButton(palette: palette, isDestructive: false, isEnabled: true)
            let destructive = GoatChromeStyleResolver.secondaryButton(palette: palette, isDestructive: true, isEnabled: true)
            let disabled = GoatChromeStyleResolver.secondaryButton(palette: palette, isDestructive: false, isEnabled: false)
            let disabledDestructive = GoatChromeStyleResolver.secondaryButton(palette: palette, isDestructive: true, isEnabled: false)

            XCTAssertGreaterThanOrEqual(
                enabled.foreground.contrastRatio(against: enabled.background), 4.5,
                "\(schemeName) enabled GoatSecondaryButton below 4.5:1"
            )
            XCTAssertGreaterThanOrEqual(
                destructive.foreground.contrastRatio(against: destructive.background), 4.5,
                "\(schemeName) destructive GoatSecondaryButton below 4.5:1"
            )
            XCTAssertGreaterThanOrEqual(
                disabled.foreground.contrastRatio(against: disabled.background), 4.5,
                "\(schemeName) disabled GoatSecondaryButton label must meet 4.5:1"
            )
            XCTAssertGreaterThanOrEqual(
                disabledDestructive.foreground.contrastRatio(against: disabledDestructive.background), 4.5,
                "\(schemeName) disabled destructive GoatSecondaryButton below 4.5:1"
            )
            XCTAssertNotEqual(enabled.foreground, disabled.foreground, "\(schemeName) disabled secondary ink must dim distinctly")
            XCTAssertNotEqual(enabled.background, disabled.background, "\(schemeName) disabled secondary fill must recess distinctly")
            XCTAssertNotNil(enabled.border, "\(schemeName) enabled secondary button requires a border")
            XCTAssertNotNil(disabled.border, "\(schemeName) disabled secondary button requires a border")
        }
    }

    func testIconButtonContrastEnabledDestructiveAndDisabledInLightAndDark() {
        for (schemeName, palette) in [("light", GoatColorPalette.light), ("dark", GoatColorPalette.dark)] {
            let enabled = GoatChromeStyleResolver.iconButton(palette: palette, isDestructive: false, isEnabled: true)
            let destructive = GoatChromeStyleResolver.iconButton(palette: palette, isDestructive: true, isEnabled: true)
            let disabled = GoatChromeStyleResolver.iconButton(palette: palette, isDestructive: false, isEnabled: false)

            XCTAssertGreaterThanOrEqual(
                enabled.foreground.contrastRatio(against: enabled.background), 4.5,
                "\(schemeName) enabled GoatIconButton below 4.5:1"
            )
            XCTAssertGreaterThanOrEqual(
                destructive.foreground.contrastRatio(against: destructive.background), 4.5,
                "\(schemeName) destructive GoatIconButton below 4.5:1"
            )
            XCTAssertGreaterThanOrEqual(
                disabled.foreground.contrastRatio(against: disabled.background), 4.5,
                "\(schemeName) disabled GoatIconButton glyph must meet 4.5:1"
            )
            XCTAssertNotEqual(enabled.foreground, disabled.foreground, "\(schemeName) disabled icon ink must differ from enabled")
        }
    }

    func testSearchFieldPlaceholderAndTextContrastInLightAndDark() {
        for (schemeName, palette) in [("light", GoatColorPalette.light), ("dark", GoatColorPalette.dark)] {
            let enabled = GoatChromeStyleResolver.searchField(palette: palette, isEnabled: true)
            let disabled = GoatChromeStyleResolver.searchField(palette: palette, isEnabled: false)

            XCTAssertGreaterThanOrEqual(
                enabled.text.contrastRatio(against: enabled.background), 4.5,
                "\(schemeName) search text contrast below 4.5:1"
            )
            XCTAssertGreaterThanOrEqual(
                enabled.placeholder.contrastRatio(against: enabled.background), 4.5,
                "\(schemeName) search placeholder contrast below 4.5:1 (was 1.82:1)"
            )
            XCTAssertGreaterThanOrEqual(
                enabled.icon.contrastRatio(against: enabled.background), 4.5,
                "\(schemeName) search icon contrast below 4.5:1"
            )
            XCTAssertGreaterThanOrEqual(
                disabled.placeholder.contrastRatio(against: disabled.background), 4.5,
                "\(schemeName) disabled search placeholder below 4.5:1"
            )
            XCTAssertNotEqual(enabled.placeholder, enabled.text, "\(schemeName) placeholder ink must remain softer than typed text")
        }
    }

    func testFilterChipContrastSelectedUnselectedAndDisabledInLightAndDark() {
        for (schemeName, palette) in [("light", GoatColorPalette.light), ("dark", GoatColorPalette.dark)] {
            let selected = GoatChromeStyleResolver.filterChip(palette: palette, isSelected: true, isEnabled: true)
            let unselected = GoatChromeStyleResolver.filterChip(palette: palette, isSelected: false, isEnabled: true)
            let disabled = GoatChromeStyleResolver.filterChip(palette: palette, isSelected: false, isEnabled: false)

            XCTAssertGreaterThanOrEqual(selected.foreground.contrastRatio(against: selected.background), 4.5, schemeName)
            XCTAssertGreaterThanOrEqual(unselected.foreground.contrastRatio(against: unselected.background), 4.5, schemeName)
            XCTAssertGreaterThanOrEqual(disabled.foreground.contrastRatio(against: disabled.background), 4.5, schemeName)
        }
    }

    // MARK: - 2. Rendered Pixel Proofs (SwiftUI ImageRenderer: Disabled Contrast & LTR/RTL Fade Mask)

    @MainActor
    private func renderSRGBImage<V: View>(_ view: V, scale: CGFloat = 3.0) throws -> (width: Int, height: Int, rgba: [UInt8]) {
        let renderer = ImageRenderer(content: view)
        renderer.scale = scale
        let cgImage = try XCTUnwrap(renderer.cgImage, "ImageRenderer failed to produce CGImage")
        let width = cgImage.width
        let height = cgImage.height
        var rgba = [UInt8](repeating: 0, count: width * height * 4)
        let colorSpace = try XCTUnwrap(CGColorSpace(name: CGColorSpace.sRGB))
        let drew = rgba.withUnsafeMutableBytes { rawBuffer -> Bool in
            guard let baseAddress = rawBuffer.baseAddress,
                  let context = CGContext(
                    data: baseAddress,
                    width: width,
                    height: height,
                    bitsPerComponent: 8,
                    bytesPerRow: width * 4,
                    space: colorSpace,
                    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
                  ) else {
                return false
            }
            context.draw(cgImage, in: CGRect(x: 0, y: 0, width: width, height: height))
            return true
        }
        XCTAssertTrue(drew, "Failed to create sRGB CGContext for ImageRenderer output")
        return (width, height, rgba)
    }

    private func peakRenderedContrast(rgba: [UInt8], against background: GoatHexColor) -> Double {
        var best = 1.0
        for index in stride(from: 0, to: rgba.count, by: 4) where rgba[index + 3] == 255 {
            let pixel = GoatHexColor(red: rgba[index], green: rgba[index + 1], blue: rgba[index + 2])
            let ratio = pixel.contrastRatio(against: background)
            if ratio > best {
                best = ratio
            }
        }
        return best
    }

    @MainActor
    func testRenderedDisabledButtonsMaintainRealPixelContrastWithoutPlainButtonDimming() throws {
        for (schemeName, palette, scheme) in [
            ("light", GoatColorPalette.light, ColorScheme.light),
            ("dark", GoatColorPalette.dark, ColorScheme.dark),
        ] {
            let primaryDisabledBg = GoatChromeStyleResolver.primaryButton(palette: palette, isEnabled: false).background
            let secondaryDisabledBg = GoatChromeStyleResolver.secondaryButton(palette: palette, isEnabled: false).background
            let iconDisabledBg = GoatChromeStyleResolver.iconButton(palette: palette, isEnabled: false).background

            let cases: [(String, AnyView, GoatHexColor)] = [
                (
                    "\(schemeName) primary explicit isDisabled",
                    AnyView(GoatPrimaryButton("Take Control", isDisabled: true) {}),
                    primaryDisabledBg
                ),
                (
                    "\(schemeName) primary inherited .disabled(true)",
                    AnyView(GoatPrimaryButton("Take Control") {}.disabled(true)),
                    primaryDisabledBg
                ),
                (
                    "\(schemeName) secondary explicit isDisabled",
                    AnyView(GoatSecondaryButton("Return", isDisabled: true) {}),
                    secondaryDisabledBg
                ),
                (
                    "\(schemeName) secondary inherited .disabled(true)",
                    AnyView(GoatSecondaryButton("Return") {}.disabled(true)),
                    secondaryDisabledBg
                ),
                (
                    "\(schemeName) icon explicit isDisabled",
                    AnyView(GoatIconButton(systemImage: "arrow.left", accessibilityLabel: "Back", isDisabled: true) {}),
                    iconDisabledBg
                ),
                (
                    "\(schemeName) icon inherited .disabled(true)",
                    AnyView(GoatIconButton(systemImage: "arrow.left", accessibilityLabel: "Back") {}.disabled(true)),
                    iconDisabledBg
                ),
            ]

            for (label, control, expectedBg) in cases {
                let rendered = try renderSRGBImage(
                    control
                        .padding(8)
                        .background(palette.screen.color)
                        .environment(\.goatPalette, palette)
                        .environment(\.colorScheme, scheme)
                )
                let contrast = peakRenderedContrast(rgba: rendered.rgba, against: expectedBg)
                XCTAssertGreaterThanOrEqual(
                    contrast, 4.5,
                    "Rendered pixel contrast for \(label) dropped to \(String(format: "%.2f", contrast)):1 (SwiftUI dimmed disabled ink)"
                )
            }
        }
    }

    @MainActor
    func testHorizontalChipStripTrailingFadeMaskOrientationInLTRAndRTL() throws {
        let stripWidth = 120
        let stripHeight = 44

        func alphaAt(x: Int, in rendered: (width: Int, height: Int, rgba: [UInt8])) -> UInt8 {
            let clampedX = max(0, min(rendered.width - 1, x))
            let y = rendered.height / 2
            return rendered.rgba[(y * rendered.width + clampedX) * 4 + 3]
        }

        // LTR: trailing edge is right (x = 104...119), alpha fades from 255 at x=103 down toward 0 at x=119.
        let ltr = try renderSRGBImage(
            Rectangle()
                .fill(Color.black)
                .frame(width: CGFloat(stripWidth), height: CGFloat(stripHeight))
                .mask { GoatTrailingFadeMask(width: 16) }
                .environment(\.layoutDirection, .leftToRight),
            scale: 1.0
        )
        let ltrInner = alphaAt(x: stripWidth - 17, in: ltr)
        let ltrMid = alphaAt(x: stripWidth - 8, in: ltr)
        let ltrOuter = alphaAt(x: stripWidth - 1, in: ltr)
        XCTAssertEqual(ltrInner, 255, "LTR content before trailing fade must stay fully opaque")
        XCTAssertGreaterThan(ltrInner, ltrMid, "LTR fade must decrease monotonically toward trailing right edge")
        XCTAssertGreaterThan(ltrMid, ltrOuter, "LTR fade must reach lowest alpha at outer right edge")
        XCTAssertLessThan(ltrOuter, 40, "LTR outer right edge should fade nearly transparent")

        // RTL: trailing edge is left (x = 0...15), alpha fades from ~0 at x=0 up to 255 at x=16 (zero seam jump).
        let rtl = try renderSRGBImage(
            Rectangle()
                .fill(Color.black)
                .frame(width: CGFloat(stripWidth), height: CGFloat(stripHeight))
                .mask { GoatTrailingFadeMask(width: 16) }
                .environment(\.layoutDirection, .rightToLeft),
            scale: 1.0
        )
        let rtlOuter = alphaAt(x: 1, in: rtl)
        let rtlMid = alphaAt(x: 8, in: rtl)
        let rtlNearInner = alphaAt(x: 15, in: rtl)
        let rtlInner = alphaAt(x: 16, in: rtl)
        XCTAssertLessThan(rtlOuter, 40, "RTL outer left trailing edge must fade nearly transparent (got \(rtlOuter))")
        XCTAssertGreaterThan(rtlMid, rtlOuter, "RTL fade must increase monotonically inward from left edge")
        XCTAssertGreaterThan(rtlNearInner, rtlMid, "RTL fade must approach full opacity near inner boundary")
        XCTAssertEqual(rtlInner, 255, "RTL content inside fade boundary must be fully opaque")
        XCTAssertLessThan(Int(rtlInner) - Int(rtlNearInner), 40, "RTL seam at x=15->16 must transition smoothly without a hard jump")
    }

    // MARK: - 3. Metrics & Backward-Compatible API Contract

    func testChromeMetricsEnforceFloorsAndMinimumScaleFactor() {
        XCTAssertGreaterThanOrEqual(GoatChromeMetrics.minimumFontSize, 12)
        XCTAssertGreaterThanOrEqual(GoatChromeMetrics.minimumTouchTarget, 44)
        XCTAssertEqual(GoatChromeMetrics.chipStripTrailingFadeWidth, 16)
        // 13pt pill font scaled by pillMinimumScaleFactor must stay strictly >= 12.0pt!
        XCTAssertGreaterThanOrEqual(13.0 * GoatChromeMetrics.pillMinimumScaleFactor, 12.0)
    }

    @MainActor
    func testBackwardCompatibleInitializersAndNewPrimitivesConstructCleanly() {
        let primary = GoatPrimaryButton("Take Control", systemImage: "cursorarrow.click", isFullWidth: true, isDisabled: true) {}
        let secondary = GoatSecondaryButton("Deny", systemImage: "xmark", isDestructive: true, isFullWidth: false, isDisabled: true) {}
        let icon = GoatIconButton(systemImage: "clock", accessibilityLabel: "Snooze", isDisabled: true) {}
        let chip = GoatFilterChip("Needs you", count: 3, isSelected: true) {}
        let badge = GoatRouteBadge(routeKind: .tailscaleDirect, latencyMillis: 19)
        let strip = GoatHorizontalChipStrip {
            chip
        }

        XCTAssertEqual(primary.title, "Take Control")
        XCTAssertEqual(secondary.title, "Deny")
        XCTAssertEqual(icon.systemImage, "clock")
        XCTAssertEqual(chip.title, "Needs you")
        XCTAssertEqual(badge.latencyMillis, 19)
        XCTAssertEqual(strip.trailingFadeWidth, 16)
    }

    // MARK: - 4. Per-Component Source & Pixel-Defect Regression Contract Checks

    func testPerComponentContractsForButtonsSearchFieldPillsAndChipStrip() throws {
        let source = try loadChromeSource()

        // GoatPrimaryButton & GoatSecondaryButton
        for buttonType in ["GoatPrimaryButton", "GoatSecondaryButton"] {
            let body = try extractStructBody(buttonType, from: source)
            XCTAssertTrue(body.contains("@Environment(\\.isEnabled)"), "\(buttonType) must read @Environment(\\.isEnabled)")
            XCTAssertTrue(body.contains(".buttonStyle(GoatPlainChromeButtonStyle())"), "\(buttonType) must use GoatPlainChromeButtonStyle")
            XCTAssertTrue(body.contains("Capsule(style: .continuous)"), "\(buttonType) must draw a single Capsule(style: .continuous)")
            XCTAssertTrue(body.contains(".strokeBorder("), "\(buttonType) must use inset strokeBorder")
            XCTAssertTrue(body.contains(".contentShape(Capsule(style: .continuous))"), "\(buttonType) must match hit shape to Capsule")
            XCTAssertTrue(body.contains(".lineLimit(1)"), "\(buttonType) must enforce single-line text")
            XCTAssertTrue(body.contains("GoatChromeMetrics.pillMinimumScaleFactor"), "\(buttonType) must use >=12pt scale floor")
            XCTAssertFalse(body.contains(".clipShape(Capsule())"), "\(buttonType) must not clip a rect background")
            XCTAssertFalse(body.contains(".buttonStyle(.plain)"), "\(buttonType) must not use dimming PlainButtonStyle")
        }

        // GoatIconButton
        let iconBody = try extractStructBody("GoatIconButton", from: source)
        XCTAssertTrue(iconBody.contains("@Environment(\\.isEnabled)"))
        XCTAssertTrue(iconBody.contains(".buttonStyle(GoatPlainChromeButtonStyle())"))
        XCTAssertTrue(iconBody.contains("Circle()"))
        XCTAssertTrue(iconBody.contains(".strokeBorder("))
        XCTAssertTrue(iconBody.contains(".contentShape(Circle())"))

        // GoatSearchField: plain TextField, high-contrast prompt, 44pt inner TextField, focus forwarding
        let searchBody = try extractStructBody("GoatSearchField", from: source)
        XCTAssertTrue(searchBody.contains(".textFieldStyle(.plain)"), "GoatSearchField must apply .textFieldStyle(.plain)")
        XCTAssertTrue(searchBody.contains("prompt: Text(placeholder)"), "GoatSearchField must style placeholder contrast explicitly")
        XCTAssertTrue(searchBody.contains("@FocusState"), "GoatSearchField must forward container taps via @FocusState")
        XCTAssertTrue(searchBody.contains(".focused($isFieldFocused)"), "GoatSearchField must bind TextField focus")
        XCTAssertTrue(searchBody.contains(".onTapGesture"), "GoatSearchField must forward container taps to focus")
        XCTAssertTrue(searchBody.contains("minHeight: GoatChromeMetrics.minimumTouchTarget"))

        // GoatFilterChip & GoatRouteBadge: single-line non-wrapping pills without sub-12pt scaling
        let chipBody = try extractStructBody("GoatFilterChip", from: source)
        XCTAssertTrue(chipBody.contains(".lineLimit(1)"))
        XCTAssertTrue(chipBody.contains(".fixedSize(horizontal: true, vertical: false)"))
        XCTAssertTrue(chipBody.contains(".buttonStyle(GoatPlainChromeButtonStyle())"))
        XCTAssertFalse(chipBody.contains(".clipShape(Capsule())"))

        let badgeBody = try extractStructBody("GoatRouteBadge", from: source)
        XCTAssertTrue(badgeBody.contains(".lineLimit(1)"))
        XCTAssertTrue(badgeBody.contains(".fixedSize(horizontal: true, vertical: false)"))
        XCTAssertFalse(badgeBody.contains(".minimumScaleFactor("), "12pt GoatRouteBadge must never scale below 12pt")
        XCTAssertFalse(badgeBody.contains(".clipShape(Capsule())"))

        // GoatHorizontalChipStrip & GoatTrailingFadeMask: LTR + RTL mask
        let maskBody = try extractStructBody("GoatTrailingFadeMask", from: source)
        XCTAssertTrue(maskBody.contains("@Environment(\\.layoutDirection)"))
        XCTAssertTrue(maskBody.contains("layoutDirection == .rightToLeft"))

        let stripBody = try extractStructBody("GoatHorizontalChipStrip", from: source)
        XCTAssertTrue(stripBody.contains(".mask"))
        XCTAssertTrue(stripBody.contains("GoatTrailingFadeMask(width: trailingFadeWidth)"))

        // File-wide prohibition on low-opacity disabled hacks
        let lowOpacityRegex = try NSRegularExpression(pattern: #"\.opacity\(\s*isDisabled\s*\?"#)
        let fullRange = NSRange(source.startIndex..., in: source)
        XCTAssertNil(
            lowOpacityRegex.firstMatch(in: source, range: fullRange),
            "Disabled controls must use intentional high-contrast palette tokens, never .opacity(isDisabled ? ...)"
        )
    }

    func testChromeSourceHasZeroFontsOrScaledTextBelowTwelvePointFloor() throws {
        let source = try loadChromeSource()
        let fontRegex = try NSRegularExpression(pattern: #"\.system\(\s*size:\s*([0-9]+(?:\.[0-9]+)?)"#)
        let scaleRegex = try NSRegularExpression(pattern: #"\.minimumScaleFactor\(\s*([0-9]+(?:\.[0-9]+)?)\s*\)"#)
        let lines = source.components(separatedBy: .newlines)
        var violations: [String] = []

        for (index, line) in lines.enumerated() {
            let range = NSRange(line.startIndex..., in: line)
            for match in fontRegex.matches(in: line, range: range) {
                guard let sizeRange = Range(match.range(at: 1), in: line),
                      let size = Double(line[sizeRange]) else { continue }
                if size < 12.0 {
                    violations.append("line \(index + 1): font size \(size)pt < 12pt floor")
                }
            }
            for match in scaleRegex.matches(in: line, range: range) {
                guard let factorRange = Range(match.range(at: 1), in: line),
                      let factor = Double(line[factorRange]) else { continue }
                // Even on 13pt pill text, anything < 12/13 (0.9231) can dip below 12pt.
                if 13.0 * factor < 12.0 {
                    violations.append("line \(index + 1): literal minimumScaleFactor(\(factor)) allows < 12pt on 13pt pill text")
                }
            }
        }

        XCTAssertEqual(violations, [], "Found typography floor violations in GoatChromeComponents.swift:\n" + violations.joined(separator: "\n"))
    }
}
