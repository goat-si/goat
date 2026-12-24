import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Option A (one sheet, two stages) parity with RN `#6356` (`ThreadSettingsStages.tsx`, `ThreadSettingsModelStage.tsx`).
final class ComposerPickerSheetTests: XCTestCase {
    private var models: [ComposerModelOption] {
        [
        ComposerModelOption(id: "claude-opus", displayName: "Claude Opus 4.6", providerLabel: "Anthropic"),
        ComposerModelOption(
            id: "claude-haiku",
            displayName: "Claude Haiku 4.5",
            providerLabel: "Anthropic",
            supportsReasoningEffort: false
        ),
        ComposerModelOption(
            id: "gpt-astra",
            displayName: "GPT-6.3 Astra",
            providerLabel: "OpenAI",
            optionDescriptors: [Self.serviceTier, Self.persistence]
        ),
        ComposerModelOption(id: "gemini-neon", displayName: "Gemini 4 Neon", providerLabel: "Google"),
    ]
    }

    private static let serviceTier = ProviderOptionDescriptor.select(
        id: "serviceTier",
        label: "Service Tier",
        options: [
            ProviderOptionChoice(id: "default", label: "Standard", isDefault: true),
            ProviderOptionChoice(id: "fast", label: "Fast", description: "1.5x faster"),
            ProviderOptionChoice(id: "ultrafast", label: "Ultrafast", description: "Even faster, more expensive"),
        ],
        currentValue: "default"
    )
    private static let persistence = ProviderOptionDescriptor.boolean(
        id: "persistenceMode",
        label: "Persistence",
        currentValue: false
    )

    private let traits: [String: ComposerModelTraits] = [
        "gpt-astra": ComposerModelTraits(
            effortLevels: [.low, .medium, .high],
            defaultEffort: .medium,
            isDefault: true
        ),
    ]

    private func makeState(
        modelID: String = "claude-opus",
        effort: ReasoningEffortLevel = .high,
        selections: [ProviderOptionSelection] = [],
        extras: ComposerPickerExtras = ComposerPickerExtras()
    ) -> ComposerPickerState {
        let label = models.first { $0.id == modelID }?.displayName ?? modelID
        return ComposerPickerState(
            models: models,
            config: ComposerConfiguration(
                modelID: modelID,
                modelLabel: label,
                effort: effort,
                optionSelections: selections
            ),
            traits: traits,
            extras: extras
        )
    }

    private func fastSelection(_ id: String = "fast") -> ProviderOptionSelection {
        ProviderOptionSelection(id: "serviceTier", value: .string(id))
    }

    private func persistentSelection(_ on: Bool = true) -> ProviderOptionSelection {
        ProviderOptionSelection(id: "persistenceMode", value: .bool(on))
    }

    func testOpensOnCompactEffortStageAndExpandsAndCollapsesTheSameSheet() {
        var state = makeState()
        XCTAssertEqual(state.stage, .effort)

        state.selectTab(.provider("Google"))
        state.searchQuery = "neon"
        state.expand()
        XCTAssertEqual(state.stage, .models)
        // Expanding always reopens on the current model's provider with an empty search (RN `expand()`).
        XCTAssertEqual(state.searchQuery, "")
        XCTAssertEqual(state.activeTab, .provider("Anthropic"))

        state.collapse()
        XCTAssertEqual(state.stage, .effort)
    }

    func testProviderDockDefaultsToCurrentProviderAndFiltersRows() {
        var state = makeState()
        state.expand()
        XCTAssertEqual(state.providers, ["Anthropic", "OpenAI", "Google"])
        XCTAssertEqual(
            state.dockTabs,
            [.favorites, .provider("Anthropic"), .provider("OpenAI"), .provider("Google")]
        )
        XCTAssertEqual(state.visibleModels.map(\.id), ["claude-opus", "claude-haiku"])

        state.selectTab(.provider("OpenAI"))
        XCTAssertEqual(state.visibleModels.map(\.id), ["gpt-astra"])

        // A provider tab searches only that provider.
        state.searchQuery = "neon"
        XCTAssertEqual(state.visibleModels.map(\.id), [])
        XCTAssertEqual(state.emptyStateText(locale: Locale(identifier: "en")), "No matching models")

        // Favorites lists starred models; while searching it searches every model.
        state.selectTab(.favorites)
        XCTAssertEqual(state.searchQuery, "", "Switching tabs clears the search")
        XCTAssertEqual(state.visibleModels.map(\.id), [])
        XCTAssertEqual(state.emptyStateText(locale: Locale(identifier: "en")), "No favorite models")
        state.toggleFavorite(modelID: "gpt-astra")
        XCTAssertEqual(state.visibleModels.map(\.id), ["gpt-astra"])
        state.searchQuery = "NEON"
        XCTAssertEqual(state.visibleModels.map(\.id), ["gemini-neon"])
        state.searchQuery = ""
        state.toggleFavorite(modelID: "gpt-astra")
        XCTAssertEqual(state.extras.favoriteModelIDs, [])
    }

    func testSelectingAModelMarksExactlyOneRowAndClampsEffortSpeedAndPersistent() {
        var state = makeState(
            modelID: "gpt-astra",
            effort: .high,
            selections: [fastSelection(), persistentSelection()]
        )
        XCTAssertEqual(state.models.filter(state.isSelected).map(\.id), ["gpt-astra"])

        state.selectModel(id: "claude-haiku")
        XCTAssertEqual(state.config.modelID, "claude-haiku")
        XCTAssertEqual(state.config.modelLabel, "Claude Haiku 4.5")
        XCTAssertEqual(state.models.filter(state.isSelected).map(\.id), ["claude-haiku"])
        XCTAssertEqual(state.speedLevel, .standard, "Speed falls back to Standard when the model has no speed choices")
        XCTAssertFalse(state.isPersistent, "Persistent turns off when the model cannot persist")

        // Max is not offered by Astra: the effort snaps to the model's default step.
        var maxed = makeState(modelID: "claude-opus", effort: .max)
        maxed.selectModel(id: "gpt-astra")
        XCTAssertEqual(maxed.config.effort, .medium)

        // Unknown ids are ignored.
        maxed.selectModel(id: "missing")
        XCTAssertEqual(maxed.config.modelID, "gpt-astra")
    }

    func testZeroOptionModelKeepsInvariantSilhouetteDimmedInPlace() {
        let reasoning = makeState(modelID: "claude-opus")
        var plain = makeState(modelID: "claude-haiku")

        XCTAssertTrue(reasoning.isEffortAvailable)
        XCTAssertFalse(plain.isEffortAvailable)
        XCTAssertEqual(plain.effortTitle, "Standard")
        XCTAssertEqual(plain.effortUnavailableNote, "Claude Haiku 4.5 has no reasoning levels to choose from.")
        XCTAssertNil(reasoning.effortUnavailableNote)

        // The slider keeps its four stops dimmed in place instead of collapsing (PHIL-04).
        XCTAssertEqual(plain.sliderSteps, ReasoningEffortLevel.allCases)
        XCTAssertNil(plain.sliderIndex)
        XCTAssertFalse(plain.isSliderInteractive)
        plain.setEffort(.low)
        XCTAssertEqual(plain.config.effort, .high, "A dimmed slider without levels ignores input")

        // Same stop count and corner availability shape for the slider geometry on both models.
        XCTAssertEqual(reasoning.sliderSteps.count, plain.sliderSteps.count)
    }

    func testStandardSpeedStaysSilentOnTheRailAndBoltsAppearOnlyWhenFaster() {
        let descriptors = [Self.serviceTier, Self.persistence]
        let config = ComposerConfiguration(modelID: "gpt-astra", modelLabel: "GPT-6.3 Astra", effort: .high)
        let silent = ComposerRailPhrase(config: config, descriptors: descriptors, supportsEffort: true)
        XCTAssertEqual(silent.boltCount, 0)
        XCTAssertEqual(silent.effortLabel, "High")
        XCTAssertFalse(silent.accessibilityLabel.contains(" mode"))
        XCTAssertEqual(silent.accessibilityLabel, "Model GPT-6.3 Astra, effort High")

        var fast = config
        fast.optionSelections = [fastSelection()]
        XCTAssertEqual(ComposerRailPhrase(config: fast, descriptors: descriptors, supportsEffort: true).boltCount, 1)
        var ultra = config
        ultra.optionSelections = [fastSelection("ultrafast")]
        XCTAssertEqual(ComposerRailPhrase(config: ultra, descriptors: descriptors, supportsEffort: true).boltCount, 2)

        var persistentConfig = config
        persistentConfig.optionSelections = [persistentSelection()]
        let persistent = ComposerRailPhrase(config: persistentConfig, descriptors: descriptors, supportsEffort: true)
        XCTAssertEqual(persistent.effortLabel, "∞", "infinity replaces the effort label only while Persistent")

        let plain = ComposerRailPhrase(config: config, descriptors: descriptors, supportsEffort: false)
        XCTAssertNil(plain.effortLabel, "Models without reasoning show no effort label")
    }

    func testPersistentToggleExistsOnlyForSupportingModelsAndDimsTheSlider() {
        var opus = makeState(modelID: "claude-opus")
        XCTAssertFalse(opus.showsPersistentButton)
        opus.togglePersistent()
        XCTAssertFalse(opus.isPersistent)

        var astra = makeState(modelID: "gpt-astra", effort: .high)
        XCTAssertTrue(astra.showsPersistentButton)
        astra.togglePersistent()
        XCTAssertTrue(astra.isPersistent)
        XCTAssertEqual(astra.effortTitle, "Persistent")
        XCTAssertTrue(astra.isSliderDimmed)
        XCTAssertFalse(astra.showsDefaultTag)

        // A commit on the dimmed slider leaves Persistent and applies the step (RN ReasoningStepSlider).
        astra.setEffort(.low)
        XCTAssertFalse(astra.isPersistent)
        XCTAssertEqual(astra.config.effort, .low)
        XCTAssertEqual(astra.effortTitle, "Low")
    }

    func testSpeedControlAndOptionsDotFollowTheModelAndDefaults() {
        var opus = makeState(modelID: "claude-opus")
        XCTAssertFalse(opus.showsSpeedControl)
        opus.setSpeed(choiceID: "fast")
        XCTAssertEqual(opus.speedLevel, .standard)

        var astra = makeState(modelID: "gpt-astra", effort: .medium)
        XCTAssertTrue(astra.showsSpeedControl)
        XCTAssertEqual(astra.speedMenu?.choices.map { $0.label }, ["Standard", "Fast", "Ultrafast"])
        XCTAssertTrue(astra.showsDefaultTag)
        XCTAssertTrue(astra.isDefaultModel(astra.models[2]))
        astra.setSpeed(choiceID: "ultrafast")
        XCTAssertEqual(astra.speedLevel, .ultrafast)

        XCTAssertFalse(astra.optionsDeviateFromDefault)
        astra.setRuntime(.approvalRequired)
        XCTAssertEqual(astra.config.runtimeMode, .approvalRequired)
        XCTAssertTrue(astra.optionsDeviateFromDefault, "A non-default runtime earns one quiet dot on the options corner")
    }

    func testSliderGeometryFillsFlushToTheRimAtMaxAndSnapsToTheNearestStop() {
        let geometry = ComposerEffortSliderGeometry(width: 300, stepCount: 4)
        XCTAssertEqual(geometry.fillWidth(at: 3), 300, accuracy: 0.001, "Full-bodied fill reaches the rim at the top stop")
        XCTAssertEqual(
            geometry.fillWidth(at: 0),
            ComposerEffortSliderGeometry.thumbSize + ComposerEffortSliderGeometry.thumbInset * 2,
            accuracy: 0.001
        )
        XCTAssertLessThan(geometry.fillWidth(at: 1), geometry.fillWidth(at: 2))
        XCTAssertEqual(geometry.index(atX: 0), 0)
        XCTAssertEqual(geometry.index(atX: 300), 3)
        XCTAssertEqual(geometry.index(atX: geometry.stopCenter(at: 2) + 4), 2)
        XCTAssertEqual(geometry.stopCenter(at: 0), ComposerEffortSliderGeometry.thumbInset + ComposerEffortSliderGeometry.thumbSize / 2)

        // A mostly vertical swipe belongs to the sheet, not the slider.
        XCTAssertTrue(ComposerEffortSliderGeometry.isVerticalSwipe(CGSize(width: 4, height: 40)))
        XCTAssertFalse(ComposerEffortSliderGeometry.isVerticalSwipe(CGSize(width: 60, height: 20)))
        XCTAssertFalse(ComposerEffortSliderGeometry.isVerticalSwipe(CGSize(width: 0, height: 10)))

        let empty = ComposerEffortSliderGeometry(width: 300, stepCount: 0)
        XCTAssertNil(empty.index(atX: 120))
    }

    @MainActor
    func testSheetInitializerStaysSourceCompatibleWithThreadDetailView() {
        // The exact call shape used by ThreadDetailView.swift (trailing `onSave` closure).
        var saved: [ComposerConfiguration] = []
        let sheet = ComposerModelPickerSheet(
            models: models,
            currentConfig: ComposerConfiguration(modelID: "claude-opus", modelLabel: "Claude Opus 4.6")
        ) { updated in
            saved.append(updated)
        }
        XCTAssertEqual(sheet.models.count, 4)
        sheet.onChange(ComposerConfiguration(modelID: "gpt-astra"))
        XCTAssertEqual(saved.map(\.modelID), ["gpt-astra"])
    }
    func testSheetOpenedBeforeLoadFollowsTheLoadedThreadAndAnUntouchedCloseSavesNothing() {
        var session = ComposerPickerSession(models: [], config: ComposerConfiguration())
        XCTAssertEqual(session.state.config.modelID, "default")

        var loaded = ComposerConfiguration(modelID: "gpt-astra", modelLabel: "GPT-6.3 Astra", effort: .low, runtimeMode: .approvalRequired)
        loaded.optionSelections = [fastSelection()]
        session.reconcile(models: models, config: loaded, traits: traits, extras: ComposerPickerExtras())
        XCTAssertEqual(session.state.config, loaded)
        XCTAssertEqual(session.state.speedLevel, .fast)
        XCTAssertEqual(session.state.models.count, 4)

        var browsing = session.state
        browsing.expand()
        browsing.selectTab(.provider("Google"))
        XCTAssertNil(session.update(browsing), "Opening the model list is not a setting change")
        session.reconcile(models: models, config: loaded, traits: traits, extras: ComposerPickerExtras())
        XCTAssertEqual(session.state.activeTab, .provider("Google"))
        XCTAssertEqual(session.state.stage, .models)
        session.reconcile(models: Array(models.prefix(3)), config: loaded, traits: traits, extras: ComposerPickerExtras())
        XCTAssertEqual(session.state.activeTab, .provider("OpenAI"), "A vanished provider falls back to the model's provider")

        XCTAssertFalse(session.hasUserEdits)
        XCTAssertEqual(session.state.config, loaded, "Closing without an edit does not rewrite the loaded thread")
    }

    func testOnlyRealEditsSaveAndASecondCloseNeverSavesAgain() {
        var session = ComposerPickerSession(
            models: models,
            config: ComposerConfiguration(modelID: "claude-opus", modelLabel: "Claude Opus 4.6"),
            traits: traits
        )
        var state = session.state
        state.expand()
        state.selectTab(.provider("OpenAI"))
        state.searchQuery = "astra"
        state.toggleFavorite(modelID: "gpt-astra")
        XCTAssertNil(session.update(state))
        XCTAssertFalse(session.hasUserEdits)

        state = session.state
        state.selectModel(id: "gpt-astra")
        state.setSpeed(choiceID: "fast")
        let saved = session.update(state)
        XCTAssertTrue(session.hasUserEdits)
        XCTAssertEqual(saved?.modelID, "gpt-astra")
        XCTAssertEqual(saved?.optionSelections, [fastSelection()])

        session.reconcile(models: models, config: ComposerConfiguration(modelID: "claude-opus"), traits: traits, extras: ComposerPickerExtras())
        XCTAssertEqual(session.state.config.modelID, "claude-opus", "The open picker follows the parent, including a failed write rollback")
        XCTAssertNil(session.update(session.state), "The same state is not saved twice")

        var reverted = ComposerPickerSession(models: models, config: ComposerConfiguration(modelID: "claude-opus", modelLabel: "Claude Opus 4.6", effort: .high))
        var next = reverted.state
        next.setEffort(.low)
        XCTAssertEqual(reverted.update(next)?.effort, .low, "Effort applies on tap")
        next.setEffort(.high)
        XCTAssertEqual(reverted.update(next)?.effort, .high, "Changing it back applies on tap too")
    }

    func testEffortTheModelDoesNotOfferStillPlacesTheThumbWithoutChangingTheSavedValue() {
        let state = makeState(modelID: "gpt-astra", effort: .max)
        XCTAssertEqual(state.config.effort, .max, "Opening never rewrites the saved effort")
        XCTAssertEqual(state.sliderIndex, 1, "The thumb sits on the model's default step")
        XCTAssertEqual(state.effortTitle, "Medium", "The title names the stop the thumb shows")
        XCTAssertTrue(state.isSliderOnFallback)
        XCTAssertTrue(state.isSliderInteractive)
        var committed = state
        committed.setEffort(index: 1)
        XCTAssertEqual(committed.config.effort, .medium, "Committing the fallback stop saves it")
        XCTAssertFalse(committed.isSliderOnFallback)
    }
}
