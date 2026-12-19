import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Native iOS 26 Liquid Glass composer capsule: resolver path, frosted `.ultraThinMaterial` fallback,
/// RN `GlassSurface` L3 shadow values and >= 5.3:1 disabled Send/Stop contrast in Light and Dark.
final class Wave10CLiquidGlassComposerTests: XCTestCase {
    func testCapsuleMaterialResolvesLiquidGlassOnIOS26AndFrostedFallbackElsewhere() {
        // Pure resolver: native glass wins whenever the OS ships it (the system adapts it for Reduce Transparency).
        XCTAssertEqual(
            ComposerCapsuleMaterial.resolve(supportsNativeLiquidGlass: true, reduceTransparency: false),
            .liquidGlass
        )
        XCTAssertEqual(
            ComposerCapsuleMaterial.resolve(supportsNativeLiquidGlass: true, reduceTransparency: true),
            .liquidGlass
        )
        XCTAssertEqual(
            ComposerCapsuleMaterial.resolve(supportsNativeLiquidGlass: false, reduceTransparency: false),
            .frostedFallback
        )
        XCTAssertEqual(
            ComposerCapsuleMaterial.resolve(supportsNativeLiquidGlass: false, reduceTransparency: true),
            .opaqueReducedTransparency
        )

        // Platform path actually taken by this test process.
        #if os(iOS)
        if #available(iOS 26.0, *) {
            XCTAssertTrue(ComposerCapsuleMaterial.platformSupportsNativeLiquidGlass)
            XCTAssertEqual(ComposerCapsuleMaterial.current(reduceTransparency: false), .liquidGlass)
            XCTAssertEqual(ComposerCapsuleMaterial.current(reduceTransparency: true), .liquidGlass)
        } else {
            XCTAssertFalse(ComposerCapsuleMaterial.platformSupportsNativeLiquidGlass)
            XCTAssertEqual(ComposerCapsuleMaterial.current(reduceTransparency: false), .frostedFallback)
        }
        #else
        XCTAssertFalse(
            ComposerCapsuleMaterial.platformSupportsNativeLiquidGlass,
            "macOS SwiftPM builds must take the frosted fallback, never glassEffect"
        )
        XCTAssertEqual(ComposerCapsuleMaterial.current(reduceTransparency: false), .frostedFallback)
        XCTAssertEqual(ComposerCapsuleMaterial.current(reduceTransparency: true), .opaqueReducedTransparency)
        #endif
    }

    func testFrostedFallbackUsesRNGlassSurfaceL3ShadowWashAndSpecularRim() {
        let light = ComposerCapsuleStyle.resolved(for: .light)
        let dark = ComposerCapsuleStyle.resolved(for: .dark)

        for style in [light, dark] {
            XCTAssertEqual(style.cornerRadius, 27, "Glass and fallback keep the exact 27pt continuous capsule")
            // RN GlassSurface.tsx iOS fallback L3 floating shadow: radius 16, offset y 8.
            XCTAssertEqual(style.shadowRadius, 16)
            XCTAssertEqual(style.shadowYOffset, 8)
            // Translucent tinted wash over .ultraThinMaterial (RN --color-glass-surface alpha 0.74).
            XCTAssertEqual(style.glassSurfaceWashOpacity, 0.74, accuracy: 0.001)
            XCTAssertLessThan(style.glassSurfaceWashOpacity, 1.0, "Wash must stay translucent so the material reads as glass")
            XCTAssertGreaterThanOrEqual(style.specularBorderWidth, 0.5)
            XCTAssertLessThanOrEqual(style.specularBorderWidth, 1.0)
        }

        XCTAssertEqual(light.shadowOpacity, 0.08, accuracy: 0.001)
        XCTAssertEqual(dark.shadowOpacity, 0.36, accuracy: 0.001)
        XCTAssertEqual(light.backdrop.hexString, "#F1F2F4")
        XCTAssertEqual(dark.backdrop.hexString, "#0B0B0D")
        // Specular rim highlight comes from palette tokens (no literals): porcelain card / obsidian-mode ink.
        XCTAssertEqual(light.specularHighlight.hexString, "#FDFDFE")
        XCTAssertEqual(dark.specularHighlight.hexString, "#F1F2F5")
        XCTAssertGreaterThan(light.specularHighlightOpacity, dark.specularHighlightOpacity)
        XCTAssertLessThanOrEqual(dark.specularHighlightOpacity, 0.2, "Dark rim highlight stays a subtle sheen")

        // Effective frosted surface is the wash composited over the bar floor (sRGB source-over).
        XCTAssertEqual(light.frostedEffectiveSurface.hexString, "#FAFAFB")
        XCTAssertEqual(dark.frostedEffectiveSurface.hexString, "#23252B")
    }

    func testDisabledCTAContrastStaysAtLeast5_3InLightAndDarkAcrossGlassBackdrops() {
        let floor = ComposerCapsuleStyle.minimumDisabledCTAContrast
        XCTAssertEqual(floor, 5.3, accuracy: 0.001)

        let styles = [("Light", ComposerCapsuleStyle.resolved(for: .light)), ("Dark", ComposerCapsuleStyle.resolved(for: .dark))]
        for (name, style) in styles {
            // Glyph on circle (opaque CTA; never attenuated by OpaqueComposerActionButtonStyle).
            XCTAssertGreaterThanOrEqual(
                style.sendDisabledForeground.contrastRatio(against: style.sendDisabledBackground), floor,
                "\(name) disabled Send arrow on its circle"
            )
            XCTAssertGreaterThanOrEqual(
                style.stopForeground.contrastRatio(against: style.stopPendingBackground), floor,
                "\(name) pending Stop square on its circle"
            )
            XCTAssertGreaterThanOrEqual(
                style.sendEnabledForeground.contrastRatio(against: style.sendEnabledBackground), 7.0,
                "\(name) enabled Send arrow on its circle"
            )
            // Circle against every surface the glass can resolve to: opaque surface, bar floor, frosted wash.
            let backdrops = [
                ("surface", style.surface),
                ("backdrop", style.backdrop),
                ("frosted wash", style.frostedEffectiveSurface),
            ]
            for (backdropName, backdrop) in backdrops {
                XCTAssertGreaterThanOrEqual(
                    style.sendDisabledBackground.contrastRatio(against: backdrop), floor,
                    "\(name) disabled Send circle against \(backdropName) \(backdrop.hexString)"
                )
                XCTAssertGreaterThanOrEqual(
                    style.stopPendingBackground.contrastRatio(against: backdrop), floor,
                    "\(name) pending Stop circle against \(backdropName) \(backdrop.hexString)"
                )
            }
        }
    }

    func testComposerSourceGatesNativeGlassEffectBehindIOS26Availability() throws {
        let source = try ComposerSourceScan.composerSources()

        let modifierStart = try XCTUnwrap(
            source.range(of: "struct ComposerCapsuleGlassBackground: ViewModifier"),
            "Capsule glass must live in one ViewModifier"
        )
        let modifier = String(source[modifierStart.lowerBound...])
        let iosGate = try XCTUnwrap(modifier.range(of: "#if os(iOS)"))
        let availability = try XCTUnwrap(
            modifier.range(of: "if material == .liquidGlass, #available(iOS 26.0, *) {"),
            "Native glass must be read from the single resolver and gated on iOS 26"
        )
        let glass = try XCTUnwrap(
            modifier.range(of: ".glassEffect(.regular.interactive(), in: shape)"),
            "iOS 26 path must use native interactive regular Liquid Glass in the capsule shape"
        )
        let elseFallback = try XCTUnwrap(modifier.range(of: "#else"))
        XCTAssertLessThan(iosGate.lowerBound, availability.lowerBound)
        XCTAssertLessThan(availability.lowerBound, glass.lowerBound)
        XCTAssertLessThan(glass.lowerBound, elseFallback.lowerBound, "glassEffect must sit inside the iOS-only branch")

        XCTAssertTrue(modifier.contains(".background(.ultraThinMaterial, in: shape)"), "Fallback must be frosted material")
        XCTAssertTrue(source.contains("ComposerCapsuleMaterial.current(reduceTransparency: reduceTransparency)"))
        XCTAssertTrue(source.contains("ComposerCapsuleGlassBackground(\n                style: style,"), "composerCapsule must render through the glass modifier")
        XCTAssertFalse(source.contains(".background(style.surface.color)"), "Flat opaque capsule slab must not remain")
    }

    func testComposerStackSitsInsideGlassEffectContainerOnIOS26() throws {
        let source = try ComposerSourceScan.composerSources()
        let start = try XCTUnwrap(source.range(of: "struct ComposerGlassContainer<Content: View>: View"))
        let container = String(source[start.lowerBound...])
        let iosGate = try XCTUnwrap(container.range(of: "#if os(iOS)"))
        let availability = try XCTUnwrap(container.range(of: "if material == .liquidGlass, #available(iOS 26.0, *) {"))
        let glassContainer = try XCTUnwrap(container.range(of: "GlassEffectContainer(spacing: 8)"))
        XCTAssertLessThan(iosGate.lowerBound, availability.lowerBound)
        XCTAssertLessThan(availability.lowerBound, glassContainer.lowerBound)
        XCTAssertTrue(
            source.contains("ComposerGlassContainer(material: ComposerCapsuleMaterial.current(reduceTransparency: reduceTransparency))"),
            "The composer bar must wrap its floating stack in the glass container"
        )
    }
}
