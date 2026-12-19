import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Design-token invariants (formerly in M4BParityRegistryAndTokensTests; the M4B route registry was removed with
/// its last screen moving to the MediaStudio route).
final class DesignTokenInvariantsTests: XCTestCase {
    func testVisualTokenInvariantsMatchDesignSystemSSOT() {
        // Light palette invariants
        XCTAssertEqual(GoatColorPalette.light.screen.hexString, "#F1F2F4")
        XCTAssertEqual(GoatColorPalette.light.card.hexString, "#FDFDFE")
        XCTAssertEqual(GoatColorPalette.light.foreground.hexString, "#15171B")
        XCTAssertEqual(GoatColorPalette.light.primary.hexString, "#15171B")

        // Dark palette invariants (no pure #000000 canvas)
        XCTAssertNotEqual(GoatColorPalette.dark.screen.hexString, "#000000")
        XCTAssertEqual(GoatColorPalette.dark.screen.hexString, "#0B0B0D")
        XCTAssertEqual(GoatColorPalette.dark.foreground.hexString, "#F1F2F5")

        // WCAG AA contrast >= 4.5:1 on both palettes for primary foreground ink
        XCTAssertGreaterThanOrEqual(
            GoatColorPalette.light.foreground.contrastRatio(against: GoatColorPalette.light.screen),
            4.5
        )
        XCTAssertGreaterThanOrEqual(
            GoatColorPalette.dark.foreground.contrastRatio(against: GoatColorPalette.dark.screen),
            4.5
        )

        // Touch target floor >= 44pt
        XCTAssertGreaterThanOrEqual(GoatTokens.Layout.minTouchTarget, 44)
    }
}
