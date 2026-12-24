import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class S8P8PickerTests: XCTestCase {
    private static let serviceTier = ProviderOptionDescriptor.select(
        id: "serviceTier",
        label: "Service Tier",
        options: [
            ProviderOptionChoice(id: "default", label: "Standard", isDefault: true),
            ProviderOptionChoice(id: "fast", label: "Fast"),
            ProviderOptionChoice(id: "ultrafast", label: "Ultrafast"),
        ],
        currentValue: "default"
    )

    private static let persistence = ProviderOptionDescriptor.boolean(
        id: "persistenceMode",
        label: "Persistence",
        currentValue: false
    )

    // MARK: - P8B1-09

    @MainActor
    func testP8B1_09_RailPlacesSpeedBoltsAndInfinitySymbolAfterModelLabel() {
        let descriptors = [Self.serviceTier, Self.persistence]
        let fastHigh = ComposerRailPhrase(
            config: ComposerConfiguration(
                modelID: "gpt-astra",
                modelLabel: "GPT-6.3 Astra",
                effort: .high,
                optionSelections: [ProviderOptionSelection(id: "serviceTier", value: .string("fast"))]
            ),
            descriptors: descriptors,
            supportsEffort: true,
            providerLabel: "OpenAI"
        )
        XCTAssertEqual(
            ComposerRailPhraseView.slots(for: fastHigh, iconOnly: false),
            [.provider, .modelLabel("GPT-6.3 Astra"), .speedBolts(1), .effortLabel("High"), .chevron],
            "Speed bolts go after the model label in the rail (RN ComposerModelControl.tsx:66-89,146-180)"
        )

        let ultrafastPersistent = ComposerRailPhrase(
            config: ComposerConfiguration(
                modelID: "gpt-astra",
                modelLabel: "GPT-6.3 Astra",
                effort: .high,
                optionSelections: [
                    ProviderOptionSelection(id: "serviceTier", value: .string("ultrafast")),
                    ProviderOptionSelection(id: "persistenceMode", value: .bool(true)),
                ]
            ),
            descriptors: descriptors,
            supportsEffort: true,
            providerLabel: "OpenAI"
        )
        XCTAssertEqual(
            ComposerRailPhraseView.slots(for: ultrafastPersistent, iconOnly: false),
            [.provider, .modelLabel("GPT-6.3 Astra"), .speedBolts(2), .infinitySymbol, .chevron],
            "Ultrafast bolts and infinity SF Symbol go after the model label without rendering Unicode infinity text"
        )

        XCTAssertEqual(
            ComposerRailPhraseView.slots(for: ultrafastPersistent, iconOnly: true),
            [.provider, .chevron],
            "Compact icon-only rail keeps only the provider glyph and chevron (RN ComposerInlineControl)"
        )
    }

    func testP8B1_09_ThreadDetailViewHasNoHardDividerAboveComposer() throws {
        let source = try String(
            contentsOf: sourcesRoot().appendingPathComponent("Features/Threads/Detail/ThreadDetailView.swift"),
            encoding: .utf8
        )
        XCTAssertFalse(
            source.contains("Divider()"),
            "ThreadDetailView must not draw a hard Divider above the floating composer (RN ThreadComposer.tsx:755-760)"
        )
    }

    // MARK: - P8B1-06

    func testP8B1_06_Stage2CopyUsesModelAndReasoning() {
        XCTAssertEqual(
            ComposerPickerL10n.title(Locale(identifier: "en")),
            "Model & reasoning",
            "Stage 2 header must read 'Model & reasoning' (RN ThreadSettingsModelStage.tsx:375)"
        )
        XCTAssertEqual(
            ComposerPickerL10n.backToReasoning(Locale(identifier: "en")),
            "Back to reasoning",
            "Stage 2 collapse button must read 'Back to reasoning' (RN ThreadSettingsModelStage.tsx:368)"
        )
    }

    func testP8B1_06_DefaultTagTracksPreviewedStepAndHidesDuringPersistent() {
        let model = ComposerModelOption(
            id: "gpt-astra",
            displayName: "GPT-6.3 Astra",
            providerLabel: "OpenAI",
            optionDescriptors: [Self.persistence]
        )
        let traits = [
            "gpt-astra": ComposerModelTraits(
                effortLevels: [.low, .medium, .high],
                defaultEffort: .medium
            ),
        ]
        let onHigh = ComposerPickerState(
            models: [model],
            config: ComposerConfiguration(modelID: "gpt-astra", modelLabel: "GPT-6.3 Astra", effort: .high),
            traits: traits
        )
        XCTAssertFalse(onHigh.showsDefaultTag(previewIndex: nil))
        XCTAssertTrue(
            onHigh.showsDefaultTag(previewIndex: 1),
            "Dragging onto the default step must show the Default tag (RN ThreadSettingsTraits.tsx:26-31)"
        )
        XCTAssertFalse(onHigh.showsDefaultTag(previewIndex: 0))

        let onDefault = ComposerPickerState(
            models: [model],
            config: ComposerConfiguration(modelID: "gpt-astra", modelLabel: "GPT-6.3 Astra", effort: .medium),
            traits: traits
        )
        XCTAssertTrue(onDefault.showsDefaultTag(previewIndex: nil))
        XCTAssertFalse(
            onDefault.showsDefaultTag(previewIndex: 2),
            "Dragging off the default step must hide the Default tag"
        )

        let persistent = ComposerPickerState(
            models: [model],
            config: ComposerConfiguration(
                modelID: "gpt-astra",
                modelLabel: "GPT-6.3 Astra",
                effort: .medium,
                optionSelections: [ProviderOptionSelection(id: "persistenceMode", value: .bool(true))]
            ),
            traits: traits
        )
        XCTAssertFalse(persistent.showsDefaultTag(previewIndex: 1))
    }

    func testP8B1_06_ReadOnlyRuntimeStaysDisabledAndFooterOptionsIncludesInteractionMode() {
        let model = ComposerModelOption(
            id: "claude",
            displayName: "Claude Opus 4.6",
            providerLabel: "Anthropic",
            optionDescriptors: [],
            supportedRuntimeModes: [.fullAccess],
            showsInteractionModeToggle: true
        )
        var state = ComposerPickerState(
            models: [model],
            config: ComposerConfiguration(
                modelID: "claude",
                modelLabel: "Claude Opus 4.6",
                runtimeMode: .approvalRequired
            ),
            canUpdateRuntime: false,
            planModeEnabled: true
        )
        XCTAssertFalse(state.isRuntimeEditable, "Immutable runtime must not expose an editable menu")
        XCTAssertTrue(state.showsReadOnlyRuntime, "Immutable runtime must render a disabled read-only Runtime item (RN ThreadSettingsControls.tsx:324-326,469-475)")
        XCTAssertEqual(state.displayedRuntime, .approvalRequired, "Immutable runtime must not snap to a model default")
        state.setRuntime(.fullAccess)
        XCTAssertEqual(state.config.runtimeMode, .approvalRequired, "Immutable runtime must ignore writes")
        state.selectModel(id: "claude")
        XCTAssertEqual(state.config.runtimeMode, .approvalRequired, "Switching models with immutable runtime must keep the existing runtime")

        XCTAssertTrue(state.showsInteractionMode)
        XCTAssertTrue(
            state.showsFooterOptionsMenu,
            "Footer Options menu must appear when showsInteractionMode is enabled even without extra descriptors (RN ThreadSettingsControls.tsx:449)"
        )
    }

    // MARK: - P8B1-02

    func testP8B1_02_ReasoningDescriptorDrivesEffortStepsDefaultUltracodeAndModelIsDefault() {
        let reasoning = ProviderOptionDescriptor.select(
            id: "reasoningEffort",
            label: "Reasoning",
            options: [
                ProviderOptionChoice(id: "minimal", label: "Minimal"),
                ProviderOptionChoice(id: "medium", label: "Medium", isDefault: true),
                ProviderOptionChoice(id: "xhigh", label: "Extra High"),
                ProviderOptionChoice(id: "persistent", label: "Persistent"),
                ProviderOptionChoice(id: "ultrathink", label: "Ultrathink"),
            ],
            currentValue: nil,
            promptInjectedValues: ["ultrathink"],
            role: .reasoning
        )
        let ultracode = ProviderOptionDescriptor.boolean(
            id: "ultracode",
            label: "Ultracode",
            currentValue: false
        )
        let context = ProviderOptionDescriptor.select(
            id: "contextWindow",
            label: "Context window",
            options: [
                ProviderOptionChoice(id: "200k", label: "200K", isDefault: true),
                ProviderOptionChoice(id: "1m", label: "1M"),
            ],
            currentValue: "200k"
        )
        let model = ComposerModelOption(
            id: "claude-opus-4-6",
            displayName: "Claude Opus 4.6",
            providerLabel: "Anthropic",
            optionDescriptors: [reasoning, ultracode, context],
            isDefault: true
        )
        var state = ComposerPickerState(
            models: [model],
            config: ComposerConfiguration(
                modelID: "claude-opus-4-6",
                modelLabel: "Claude Opus 4.6",
                effort: .high
            )
        )

        XCTAssertTrue(
            state.isDefaultModel(model),
            "Model isDefault must flow from ComposerModelOption without requiring an external traits map (RN ThreadSettingsModelStage.tsx:190)"
        )
        XCTAssertEqual(
            state.effortSteps.map(\.label),
            ["Minimal", "Medium", "Extra High", "Ultracode"],
            "Effort steps must derive from role == .reasoning plus Ultracode, filtering persistent and prompt-injected choices"
        )
        XCTAssertEqual(state.effortSteps.map(\.isDefault), [false, true, false, false])
        XCTAssertEqual(state.sliderIndex, 1, "Default step index must follow the reasoning descriptor's isDefault option")
        XCTAssertEqual(state.effortTitle, "Medium")
        XCTAssertTrue(state.showsDefaultTag(previewIndex: nil))
        XCTAssertEqual(
            state.extraDescriptors.map(\.id),
            ["contextWindow"],
            "Ultracode folded into the slider must not also appear in extraDescriptors"
        )

        // Picking Ultracode sets ultracode = true and reasoning = xhigh.
        state.setEffort(index: 3)
        XCTAssertEqual(state.sliderIndex, 3)
        XCTAssertEqual(state.effortTitle, "Ultracode")
        XCTAssertFalse(state.showsDefaultTag(previewIndex: nil))
        XCTAssertTrue(
            state.config.optionSelections.contains(ProviderOptionSelection(id: "ultracode", value: .bool(true)))
        )
        XCTAssertTrue(
            state.config.optionSelections.contains(ProviderOptionSelection(id: "reasoningEffort", value: .string("xhigh")))
        )

        let ultracodePhrase = ComposerRailPhrase(
            config: state.config,
            descriptors: model.optionDescriptors,
            supportsEffort: model.supportsReasoningEffort,
            providerLabel: model.providerLabel
        )
        XCTAssertEqual(ultracodePhrase.effortLabel, "Ultracode")

        // Picking Minimal clears ultracode and writes minimal.
        state.setEffort(index: 0)
        XCTAssertEqual(state.sliderIndex, 0)
        XCTAssertEqual(state.effortTitle, "Minimal")
        XCTAssertTrue(
            state.config.optionSelections.contains(ProviderOptionSelection(id: "ultracode", value: .bool(false)))
        )
        XCTAssertTrue(
            state.config.optionSelections.contains(ProviderOptionSelection(id: "reasoningEffort", value: .string("minimal")))
        )

        let minimalPhrase = ComposerRailPhrase(
            config: state.config,
            descriptors: model.optionDescriptors,
            supportsEffort: model.supportsReasoningEffort,
            providerLabel: model.providerLabel
        )
        XCTAssertEqual(minimalPhrase.effortLabel, "Minimal")
    }

    // MARK: - P8B1-01

    @MainActor
    func testP8B1_01_AppRegistersThreadSettingsSheetAndThreadModelPickerRoutes() {
        var unregistered: [GoatRouteName] = []
        let navigator = GoatNavigator(
            registry: GoatDestinationRegistry(),
            effects: .none,
            onUnregisteredRoute: { unregistered.append($0.name) }
        )
        let workspace = WorkspaceViewModel(
            client: PreviewGoatCoreClient(),
            identity: .preview,
            navigator: navigator
        )
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)

        let ref = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-ios-scaffold")
        XCTAssertTrue(
            navigator.canOpen(.threadSettingsSheet),
            "GoatAppDestinations must register .threadSettingsSheet (RN Stack.tsx:977-980)"
        )
        XCTAssertTrue(
            navigator.canOpen(.threadModelPicker),
            "GoatAppDestinations must register .threadModelPicker (RN Stack.tsx:981-984)"
        )
        XCTAssertNotNil(navigator.registry.view(for: .threadSettingsSheet(ref)))
        XCTAssertNotNil(navigator.registry.view(for: .threadModelPicker(ref)))

        XCTAssertTrue(navigator.navigate(.threadSettingsSheet(ref)))
        XCTAssertEqual(navigator.presentations.last?.root, .threadSettingsSheet(ref))
        navigator.dismissPresentation()

        XCTAssertTrue(navigator.navigate(.threadModelPicker(ref)))
        XCTAssertEqual(navigator.presentations.last?.root, .threadModelPicker(ref))
        XCTAssertTrue(unregistered.isEmpty)
    }

    func testP8B1_01_ThreadDetailAndComposerBarReadGoatNavigatorForPickerRoutes() throws {
        let detailSource = try String(
            contentsOf: sourcesRoot().appendingPathComponent("Features/Threads/Detail/ThreadDetailView.swift"),
            encoding: .utf8
        )
        let barSource = try String(
            contentsOf: sourcesRoot().appendingPathComponent("Features/Threads/Detail/ThreadComposerBarView.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(
            detailSource.contains("@Environment(GoatNavigator.self) private var navigator: GoatNavigator?"),
            "ThreadDetailView must read optional GoatNavigator from environment for picker routing with fallback"
        )
        XCTAssertTrue(
            barSource.contains("@Environment(GoatNavigator.self) private var navigator: GoatNavigator?"),
            "ThreadComposerBarView must read optional GoatNavigator from environment to open picker routes"
        )
        XCTAssertFalse(
            detailSource.contains(".sheet(isPresented: $viewModel.isModelPickerPresented)"),
            "ThreadDetailView must only use the local .sheet as a fallback when GoatNavigator or route registration is absent"
        )
    }

    @MainActor
    func testP8B1_01_ComposerPickerNavigationRoutesWhenRegisteredFallsBackWhenAbsentAndAppliesThroughViewModel() async {
        let client = TestGoatCoreClient()
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none)
        let workspace = WorkspaceViewModel(client: client, identity: .preview, navigator: navigator)
        let viewModel = workspace.detailViewModel(for: "thr-ios-scaffold", machineID: "mac-studio")
        await viewModel.load()

        // Without registration, opening falls back to the local sheet flag.
        XCTAssertTrue(ComposerPickerNavigation.usesLocalSheetFallback(navigator: nil))
        XCTAssertTrue(ComposerPickerNavigation.usesLocalSheetFallback(navigator: navigator))
        XCTAssertFalse(ComposerPickerNavigation.open(for: viewModel, navigator: nil))
        XCTAssertTrue(viewModel.isModelPickerPresented)
        viewModel.isModelPickerPresented = false

        // Once registered, opening navigates to .threadSettingsSheet / .threadModelPicker without local sheet fallback.
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)
        XCTAssertFalse(ComposerPickerNavigation.usesLocalSheetFallback(navigator: navigator))
        XCTAssertTrue(ComposerPickerNavigation.open(for: viewModel, navigator: navigator))
        XCTAssertFalse(viewModel.isModelPickerPresented)
        let expectedRef = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-ios-scaffold")
        XCTAssertEqual(navigator.presentations.last?.root, .threadSettingsSheet(expectedRef))
        navigator.dismissPresentation()

        XCTAssertTrue(ComposerPickerNavigation.open(stage: .models, for: viewModel, navigator: navigator))
        XCTAssertEqual(navigator.presentations.last?.root, .threadModelPicker(expectedRef))

        // Applying a configuration change on the shared detailViewModel writes through the client immediately.
        let shared = workspace.detailViewModel(for: expectedRef.threadId, machineID: expectedRef.environmentId)
        XCTAssertTrue(shared === viewModel)
        var updated = shared.composerConfig
        updated.effort = .low
        await shared.updateComposerConfiguration(updated)
        XCTAssertEqual(client.recordedComposerConfigurations.last?.effort, .low)
        XCTAssertEqual(viewModel.composerConfig.effort, .low)
    }

    private func sourcesRoot(filePath: String = #filePath) -> URL {
        URL(fileURLWithPath: filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources")
    }
}
