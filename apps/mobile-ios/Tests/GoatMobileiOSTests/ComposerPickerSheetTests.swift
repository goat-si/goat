import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Option A (one sheet, two stages) parity with RN `#6356` (`ThreadSettingsStages.tsx`, `ThreadSettingsModelStage.tsx`).
final class ComposerPickerSheetTests: XCTestCase {
    private let models = [
        ComposerModelOption(id: "claude-opus", displayName: "Claude Opus 4.6", providerLabel: "Anthropic"),
        ComposerModelOption(
            id: "claude-haiku",
            displayName: "Claude Haiku 4.5",
            providerLabel: "Anthropic",
            supportsReasoningEffort: false
        ),
        ComposerModelOption(id: "gpt-astra", displayName: "GPT-6.3 Astra", providerLabel: "OpenAI"),
        ComposerModelOption(id: "gemini-neon", displayName: "Gemini 4 Neon", providerLabel: "Google"),
    ]

    private let traits: [String: ComposerModelTraits] = [
        "gpt-astra": ComposerModelTraits(
            effortLevels: [.low, .medium, .high],
            defaultEffort: .medium,
            speedLevels: [.standard, .fast, .ultrafast],
            supportsPersistent: true,
            isDefault: true
        ),
    ]

    private func makeState(
        modelID: String = "claude-opus",
        effort: ReasoningEffortLevel = .high,
        mode: AgentExecutionMode = .auto,
        extras: ComposerPickerExtras = ComposerPickerExtras()
    ) -> ComposerPickerState {
        let label = models.first { $0.id == modelID }?.displayName ?? modelID
        return ComposerPickerState(
            models: models,
            config: ComposerConfiguration(modelID: modelID, modelLabel: label, effort: effort, mode: mode),
            traits: traits,
            extras: extras
        )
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
        XCTAssertEqual(state.emptyStateText, "No matching models")

        // Favorites lists starred models; while searching it searches every model.
        state.selectTab(.favorites)
        XCTAssertEqual(state.searchQuery, "", "Switching tabs clears the search")
        XCTAssertEqual(state.visibleModels.map(\.id), [])
        XCTAssertEqual(state.emptyStateText, "No favorite models")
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
            extras: ComposerPickerExtras(speed: .fast, isPersistent: true)
        )
        XCTAssertEqual(state.models.filter(state.isSelected).map(\.id), ["gpt-astra"])

        state.selectModel(id: "claude-haiku")
        XCTAssertEqual(state.config.modelID, "claude-haiku")
        XCTAssertEqual(state.config.modelLabel, "Claude Haiku 4.5")
        XCTAssertEqual(state.models.filter(state.isSelected).map(\.id), ["claude-haiku"])
        XCTAssertEqual(state.extras.speed, .standard, "Speed falls back to Standard when the model has no speed choices")
        XCTAssertFalse(state.extras.isPersistent, "Persistent turns off when the model cannot persist")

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
        let config = ComposerConfiguration(modelID: "gpt-astra", modelLabel: "GPT-6.3 Astra", effort: .high, mode: .auto)
        let silent = ComposerRailPhrase(config: config, extras: ComposerPickerExtras(), supportsEffort: true)
        XCTAssertEqual(silent.boltCount, 0)
        XCTAssertEqual(silent.effortLabel, "High")
        XCTAssertNil(silent.modeLabel, "Auto is the default mode and stays silent")
        XCTAssertEqual(silent.accessibilityLabel, "Model GPT-6.3 Astra, effort High")

        XCTAssertEqual(ComposerRailPhrase(config: config, extras: ComposerPickerExtras(speed: .fast), supportsEffort: true).boltCount, 1)
        XCTAssertEqual(
            ComposerRailPhrase(config: config, extras: ComposerPickerExtras(speed: .ultrafast), supportsEffort: true).boltCount,
            2
        )

        var planConfig = config
        planConfig.mode = .plan
        let persistent = ComposerRailPhrase(
            config: planConfig,
            extras: ComposerPickerExtras(isPersistent: true),
            supportsEffort: true
        )
        XCTAssertEqual(persistent.effortLabel, "∞", "∞ replaces the effort label only while Persistent")
        XCTAssertEqual(persistent.modeLabel, "Plan")

        let plain = ComposerRailPhrase(config: config, extras: ComposerPickerExtras(), supportsEffort: false)
        XCTAssertNil(plain.effortLabel, "Models without reasoning show no effort label")
    }

    func testPersistentToggleExistsOnlyForSupportingModelsAndDimsTheSlider() {
        var opus = makeState(modelID: "claude-opus")
        XCTAssertFalse(opus.showsPersistentButton)
        opus.togglePersistent()
        XCTAssertFalse(opus.extras.isPersistent)

        var astra = makeState(modelID: "gpt-astra", effort: .high)
        XCTAssertTrue(astra.showsPersistentButton)
        astra.togglePersistent()
        XCTAssertTrue(astra.extras.isPersistent)
        XCTAssertEqual(astra.effortTitle, "Persistent")
        XCTAssertTrue(astra.isSliderDimmed)
        XCTAssertFalse(astra.showsDefaultTag)

        // A commit on the dimmed slider leaves Persistent and applies the step (RN ReasoningStepSlider).
        astra.setEffort(.low)
        XCTAssertFalse(astra.extras.isPersistent)
        XCTAssertEqual(astra.config.effort, .low)
        XCTAssertEqual(astra.effortTitle, "Low")
    }

    func testSpeedControlAndOptionsDotFollowTheModelAndDefaults() {
        var opus = makeState(modelID: "claude-opus")
        XCTAssertFalse(opus.showsSpeedControl)
        opus.setSpeed(.fast)
        XCTAssertEqual(opus.extras.speed, .standard)

        var astra = makeState(modelID: "gpt-astra", effort: .medium)
        XCTAssertTrue(astra.showsSpeedControl)
        XCTAssertEqual(astra.availableSpeeds, [.standard, .fast, .ultrafast])
        XCTAssertTrue(astra.showsDefaultTag)
        XCTAssertTrue(astra.isDefaultModel(astra.models[2]))
        astra.setSpeed(.ultrafast)
        XCTAssertEqual(astra.extras.speed, .ultrafast)

        XCTAssertFalse(astra.optionsDeviateFromDefault)
        astra.setMode(.ask)
        XCTAssertEqual(astra.config.mode, .ask)
        XCTAssertTrue(astra.optionsDeviateFromDefault, "A non-default mode earns one quiet dot on the options corner")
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
        sheet.onSave(ComposerConfiguration(modelID: "gpt-astra"))
        XCTAssertEqual(saved.map(\.modelID), ["gpt-astra"])
    }
    func testSheetOpenedBeforeLoadFollowsTheLoadedThreadAndAnUntouchedCloseSavesNothing() {
        // Opened while the thread is loading: empty catalog, default configuration.
        var session = ComposerPickerSession(models: [], config: ComposerConfiguration())
        XCTAssertEqual(session.state.config.modelID, "default")

        // The thread loads while the sheet is open.
        let loaded = ComposerConfiguration(modelID: "gpt-astra", modelLabel: "GPT-6.3 Astra", effort: .low, mode: .plan)
        session.reconcile(models: models, config: loaded, traits: traits, extras: ComposerPickerExtras(speed: .fast))
        XCTAssertEqual(session.state.config, loaded)
        XCTAssertEqual(session.state.extras.speed, .fast)
        XCTAssertEqual(session.state.models.count, 4)

        // A refresh keeps the dock tab the person picked while that provider still exists.
        var browsing = session.state
        browsing.expand()
        browsing.selectTab(.provider("Google"))
        session.update(browsing)
        session.reconcile(models: models, config: loaded, traits: traits, extras: ComposerPickerExtras(speed: .fast))
        XCTAssertEqual(session.state.activeTab, .provider("Google"))
        XCTAssertEqual(session.state.stage, .models)
        session.reconcile(models: Array(models.prefix(3)), config: loaded, traits: traits, extras: ComposerPickerExtras(speed: .fast))
        XCTAssertEqual(session.state.activeTab, .provider("OpenAI"), "A vanished provider falls back to the model's provider")

        // Closing without an edit must not write the stale defaults (or anything) over the loaded thread.
        let first = session.commit()
        XCTAssertNil(first.config)
        XCTAssertNil(first.extras)
    }

    func testOnlyRealEditsSaveAndASecondCloseNeverSavesAgain() {
        var session = ComposerPickerSession(
            models: models,
            config: ComposerConfiguration(modelID: "claude-opus", modelLabel: "Claude Opus 4.6"),
            traits: traits
        )
        // Navigation, search and favorites are not edits.
        var state = session.state
        state.expand()
        state.selectTab(.provider("OpenAI"))
        state.searchQuery = "astra"
        state.toggleFavorite(modelID: "gpt-astra")
        session.update(state)
        XCTAssertFalse(session.hasUserEdits)

        state = session.state
        state.selectModel(id: "gpt-astra")
        state.setSpeed(.fast)
        session.update(state)
        XCTAssertTrue(session.hasUserEdits)

        // A parent refresh after an edit keeps the person's choice.
        session.reconcile(models: models, config: ComposerConfiguration(modelID: "claude-opus"), traits: traits, extras: ComposerPickerExtras())
        XCTAssertEqual(session.state.config.modelID, "gpt-astra")

        let first = session.commit()
        XCTAssertEqual(first.config?.modelID, "gpt-astra")
        XCTAssertEqual(first.extras?.speed, .fast)
        let second = session.commit()
        XCTAssertNil(second.config, "Dismissal is idempotent")
        XCTAssertNil(second.extras)

        // Reverting an edit before closing saves nothing.
        var reverted = ComposerPickerSession(models: models, config: ComposerConfiguration(modelID: "claude-opus", modelLabel: "Claude Opus 4.6", effort: .high))
        var next = reverted.state
        next.setEffort(.low)
        reverted.update(next)
        next.setEffort(.high)
        reverted.update(next)
        XCTAssertNil(reverted.commit().config)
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
