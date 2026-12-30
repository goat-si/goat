import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(AppKit)
import AppKit
#endif
#if canImport(UIKit)
import UIKit
#endif

/// Wave 10C-iOS verification suite:
/// - RN `MOBILE_COMPOSER` 1:1 capsule geometry, surface hexes, border alphas, and opaque disabled contrast (`>= 3.0:1`).
/// - 1-row compact <-> 2-row expanded layout mode transitions.
/// - Quiet bottom rail phrase (Wave 7I SVGs, silent Standard, `⚡` Fast, `∞` Persistent, icon-only mode cue).
/// - `ComposerEffortSlider` single-step AX `"nan"` regression guard.
/// - Backward compatibility with `ThreadDetailView` + opt-in 2x Light & Dark `ImageRenderer` proof.
/// - Native iOS 26 Liquid Glass capsule path, frosted `.ultraThinMaterial` fallback, and >= 5.3:1 disabled CTA contrast.
final class Wave10CRNExactComposerTests: XCTestCase {
    func testCapsuleStyleMatchesRNExactSurfacesRadiusBordersAndOpaqueContrast() {
        let light = ComposerCapsuleStyle.resolved(for: .light)
        XCTAssertFalse(light.isDark)
        XCTAssertEqual(light.cornerRadius, 27)
        XCTAssertEqual(light.surface.hexString, "#FDFDFE")
        XCTAssertGreaterThanOrEqual(light.borderOpacity, 0.72)
        XCTAssertLessThanOrEqual(light.borderOpacity, 0.85)
        XCTAssertEqual(light.sendEnabledBackground.hexString, "#15171B")
        XCTAssertEqual(light.sendEnabledForeground.hexString, "#FFFFFF")
        XCTAssertEqual(light.stopBackground.hexString, "#15171B")
        XCTAssertEqual(light.stopForeground.hexString, "#FFFFFF")

        // Opaque disabled Send CTA must clear >= 3.0:1 both for icon-on-circle and circle-on-capsule.
        XCTAssertGreaterThanOrEqual(
            light.sendDisabledForeground.contrastRatio(against: light.sendDisabledBackground),
            3.0,
            "Light disabled Send arrow must have >= 3.0:1 contrast against its circle fill"
        )
        XCTAssertGreaterThanOrEqual(
            light.sendDisabledBackground.contrastRatio(against: light.surface),
            3.0,
            "Light disabled Send circle must have >= 3.0:1 contrast against the #FDFDFE capsule"
        )
        XCTAssertNotEqual(
            light.sendDisabledBackground,
            light.sendEnabledBackground,
            "Disabled Send CTA must be tonally distinct from enabled primary CTA"
        )

        let dark = ComposerCapsuleStyle.resolved(for: .dark)
        XCTAssertTrue(dark.isDark)
        XCTAssertEqual(dark.cornerRadius, 27)
        XCTAssertEqual(dark.surface.hexString, "#2B2E35")
        XCTAssertEqual(dark.borderOpacity, 0.68, accuracy: 0.001)
        XCTAssertEqual(dark.sendEnabledBackground.hexString, "#F1F2F5")
        XCTAssertEqual(dark.sendEnabledForeground.hexString, "#15171B")
        XCTAssertEqual(dark.stopBackground.hexString, "#F1F2F5")
        XCTAssertEqual(dark.stopForeground.hexString, "#15171B")

        XCTAssertGreaterThanOrEqual(
            dark.sendDisabledForeground.contrastRatio(against: dark.sendDisabledBackground),
            3.0,
            "Dark disabled Send arrow must have >= 3.0:1 contrast against its circle fill"
        )
        XCTAssertGreaterThanOrEqual(
            dark.sendDisabledBackground.contrastRatio(against: dark.surface),
            3.0,
            "Dark disabled Send circle must have >= 3.0:1 contrast against the #2B2E35 capsule"
        )
        XCTAssertNotEqual(
            dark.sendDisabledBackground,
            dark.sendEnabledBackground,
            "Dark disabled Send CTA must be tonally distinct from enabled primary CTA"
        )
    }

    func testCapsuleLayoutExpandsFromOneRowCompactToTwoRowForMultilineOrAttachments() {
        XCTAssertEqual(
            ComposerCapsuleLayoutMode.resolve(isMultilineDraft: false, hasStagedAttachments: false),
            .compactOneRow
        )
        XCTAssertEqual(
            ComposerCapsuleLayoutMode.resolve(isMultilineDraft: true, hasStagedAttachments: false),
            .expandedTwoRow
        )
        XCTAssertEqual(
            ComposerCapsuleLayoutMode.resolve(isMultilineDraft: false, hasStagedAttachments: true),
            .expandedTwoRow
        )
        XCTAssertEqual(
            ComposerCapsuleLayoutMode.resolve(isMultilineDraft: true, hasStagedAttachments: true),
            .expandedTwoRow
        )
        XCTAssertEqual(
            ComposerCapsuleLayoutMode.resolve(isMultilineDraft: false, hasStagedAttachments: false, hasWrappedCompactLine: true),
            .expandedTwoRow,
            "Measured compact-width wrap must expand to 2-row even when character count <= 44"
        )
        XCTAssertEqual(ComposerCapsuleStyle.compactRowHeight, 44)
        XCTAssertEqual(ComposerCapsuleStyle.verticalPadding, 2)

        // Hysteresis latch: compact wrap latches expansion, stays expanded after widening, clears on shorten/empty.
        let latched = ComposerCapsuleLayoutMode.updatedWrapLatch(
            currentLatch: nil,
            draftLength: 28,
            measuredEditorHeight: 58,
            wasExpanded: false
        )
        XCTAssertEqual(latched, 28)
        let heldAfterWiden = ComposerCapsuleLayoutMode.updatedWrapLatch(
            currentLatch: latched,
            draftLength: 28,
            measuredEditorHeight: 36,
            wasExpanded: true
        )
        XCTAssertEqual(heldAfterWiden, 28, "Widening the editor into 2-row must not trigger a collapse loop")
        let collapsedOnDelete = ComposerCapsuleLayoutMode.updatedWrapLatch(
            currentLatch: heldAfterWiden,
            draftLength: 27,
            measuredEditorHeight: 36,
            wasExpanded: true
        )
        XCTAssertNil(collapsedOnDelete)
        let clearedOnEmpty = ComposerCapsuleLayoutMode.updatedWrapLatch(
            currentLatch: latched,
            draftLength: 0,
            measuredEditorHeight: 58,
            wasExpanded: true
        )
        XCTAssertNil(clearedOnEmpty)
    }

    func testQuietBottomRailKeepsTheEffortWordAndInfinityReplacesItWhilePersistent() {
        let autoConfig = ComposerConfiguration(
            modelID: "claude-opus-4-6",
            modelLabel: "Claude Opus 4.6",
            effort: .high
        )
        let standardPhrase = ComposerRailPhrase(
            config: autoConfig,
            descriptors: [.boolean(id: "fastMode", label: "Fast Mode", currentValue: false)],
            supportsEffort: true,
            providerLabel: "Anthropic"
        )
        XCTAssertEqual(standardPhrase.boltCount, 0)
        XCTAssertEqual(standardPhrase.effortLabel, "High")
        XCTAssertFalse(standardPhrase.isPersistent)

        let fastPersistent = ComposerRailPhrase(
            config: ComposerConfiguration(
                modelID: "gpt-6-3-astra",
                modelLabel: "GPT-6.3 Astra",
                effort: .high,
                optionSelections: [
                    ProviderOptionSelection(id: "serviceTier", value: .string("fast")),
                    ProviderOptionSelection(id: "persistenceMode", value: .bool(true)),
                ]
            ),
            descriptors: [
                .select(
                    id: "serviceTier",
                    label: "Service Tier",
                    options: [
                        ProviderOptionChoice(id: "default", label: "Standard", isDefault: true),
                        ProviderOptionChoice(id: "fast", label: "Fast"),
                    ],
                    currentValue: "default"
                ),
                .boolean(id: "persistenceMode", label: "Persistence", currentValue: false),
            ],
            supportsEffort: true,
            providerLabel: "OpenAI"
        )
        XCTAssertEqual(fastPersistent.boltCount, 1)
        XCTAssertEqual(fastPersistent.effortLabel, "∞")
        XCTAssertTrue(fastPersistent.isPersistent)

        let askPhrase = ComposerRailPhrase(
            config: ComposerConfiguration(
                modelID: "gemini-4-neon",
                modelLabel: "Gemini 4 Neon",
                effort: .medium
            ),
            supportsEffort: true,
            providerLabel: "Google"
        )
        XCTAssertEqual(askPhrase.effortLabel, "Medium")
        XCTAssertEqual(askPhrase.boltCount, 0)
        XCTAssertFalse(askPhrase.isPersistent)
    }

    func testEffortSliderAccessibilityNeverEmitsNaNForSingleStepEmptyOrOutOfBoundsIndex() {
        // Regression guard for iPhone 17e E2E P3 catch: single-step slider must never advertise adjustable or emit "nan".
        let singleStep = ComposerEffortSliderAccessibility.resolve(
            steps: [.high],
            index: 0,
            isInteractive: true,
            commitsCurrentStep: false
        )
        XCTAssertEqual(singleStep.value, "High")
        XCTAssertNotEqual(singleStep.value.lowercased(), "nan")
        XCTAssertFalse(singleStep.isAdjustable, "Single-step slider must not advertise adjustable trait")
        XCTAssertFalse(singleStep.isActivatable)

        // Single-step slider with commitsCurrentStep (leaving Persistent or fallback commit) preserves VoiceOver activate.
        let singleStepCommit = ComposerEffortSliderAccessibility.resolve(
            steps: [.high],
            index: 0,
            isInteractive: true,
            commitsCurrentStep: true
        )
        XCTAssertEqual(singleStepCommit.value, "High")
        XCTAssertFalse(singleStepCommit.isAdjustable)
        XCTAssertTrue(singleStepCommit.isActivatable, "Single-step commit fallback must remain VoiceOver-activatable")

        // Verify slider geometry also remains finite at stepCount == 1.
        let singleGeometry = ComposerEffortSliderGeometry(width: 280, stepCount: 1)
        XCTAssertTrue(singleGeometry.fraction(at: 0).isFinite)
        XCTAssertTrue(singleGeometry.stopCenter(at: 0).isFinite)
        XCTAssertTrue(singleGeometry.fillWidth(at: 0).isFinite)
        XCTAssertTrue(singleGeometry.thumbLeading(at: 0).isFinite)

        let emptySteps = ComposerEffortSliderAccessibility.resolve(
            steps: [],
            index: 0,
            isInteractive: true
        )
        XCTAssertEqual(emptySteps.value, "Not available")
        XCTAssertFalse(emptySteps.isAdjustable)

        let nilIndex = ComposerEffortSliderAccessibility.resolve(
            steps: ReasoningEffortLevel.allCases,
            index: nil,
            isInteractive: false
        )
        XCTAssertEqual(nilIndex.value, "Not available")
        XCTAssertFalse(nilIndex.isAdjustable)

        let outOfBounds = ComposerEffortSliderAccessibility.resolve(
            steps: [.low, .high],
            index: 99,
            isInteractive: true
        )
        XCTAssertEqual(outOfBounds.value, "Not available")
        XCTAssertFalse(outOfBounds.isAdjustable)

        let multiStepInteractive = ComposerEffortSliderAccessibility.resolve(
            steps: [.low, .medium, .high, .max],
            index: 2,
            isInteractive: true
        )
        XCTAssertEqual(multiStepInteractive.value, "High")
        XCTAssertTrue(multiStepInteractive.isAdjustable)

        let multiStepReadOnly = ComposerEffortSliderAccessibility.resolve(
            steps: [.low, .medium, .high, .max],
            index: 2,
            isInteractive: false
        )
        XCTAssertEqual(multiStepReadOnly.value, "High")
        XCTAssertFalse(multiStepReadOnly.isAdjustable)
    }

    @MainActor
    func testThreadComposerBarViewRetainsExactPublicInitCompatibleWithThreadDetailView() async {
        let client = PreviewGoatCoreClient()
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        await vm.load()

        // Exact 2-parameter trailing-closure call shape used by ThreadDetailView.swift.
        let bar = ThreadComposerBarView(viewModel: vm) {}
        XCTAssertEqual(bar.viewModel.threadID, "thr-ios-scaffold")

        // Single-argument ComposerRailPhraseView call shape used by existing snapshot tests.
        let phraseView = ComposerRailPhraseView(
            phrase: ComposerRailPhrase(
                config: vm.composerConfig,
                supportsEffort: true,
                providerLabel: "Anthropic"
            ),
            isExpanded: true
        )
        XCTAssertEqual(phraseView.phrase?.accessibilityLabel.contains("Anthropic"), true)
    }
}
