import SwiftUI

/// Model, reasoning effort, runtime and provider options. One sheet in two stages (owner Option A, RN `#6356`).
///
/// Stage 1 is the compact effort sheet. Its model line expands the same sheet into Stage 2. Every effort, speed,
/// option, runtime and model change is applied immediately. There is no Apply button and no save on dismiss.
public struct ComposerModelPickerSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.goatPalette) private var palette
    public let models: [ComposerModelOption]
    public let onChange: (ComposerConfiguration) -> Void
    private let currentConfig: ComposerConfiguration
    private let traits: [String: ComposerModelTraits]
    private let extras: ComposerPickerExtras
    private let canUpdateRuntime: Bool
    @State private var session: ComposerPickerSession
    @AppStorage("goat.composer.favoriteModelIDs") private var storedFavorites: String = ""

    /// - Parameters:
    ///   - traits: effort steps for each model. Models without an entry fall back to `ComposerModelTraits.inferred(from:)`.
    ///   - extras: favorite model ids. Speed and Persistent are `ComposerConfiguration.optionSelections`.
    ///   - onChange: called for each setting change, not when the sheet closes.
    public init(
        models: [ComposerModelOption],
        currentConfig: ComposerConfiguration,
        traits: [String: ComposerModelTraits] = [:],
        extras: ComposerPickerExtras = ComposerPickerExtras(),
        initialStage: ComposerPickerStage = .effort,
        canUpdateRuntime: Bool = true,
        onChange: @escaping (ComposerConfiguration) -> Void
    ) {
        self.models = models
        self.onChange = onChange
        self.currentConfig = currentConfig
        self.traits = traits
        self.extras = extras
        self.canUpdateRuntime = canUpdateRuntime
        self._session = State(
            initialValue: ComposerPickerSession(
                models: models,
                config: currentConfig,
                traits: traits,
                extras: extras,
                stage: initialStage,
                canUpdateRuntime: canUpdateRuntime
            )
        )
    }

    private var stateBinding: Binding<ComposerPickerState> {
        Binding(
            get: { session.state },
            set: { next in
                if let config = session.update(next) {
                    onChange(config)
                }
            }
        )
    }

    private var detentSelection: Binding<PresentationDetent> {
        Binding(
            get: { session.state.stage == .models ? .large : .height(ComposerPickerLayout.effortStageHeight) },
            set: { next in
                var state = session.state
                if next == .large {
                    if state.stage != .models { state.expand() }
                } else {
                    state.collapse()
                }
                _ = session.update(state)
            }
        )
    }

    public var body: some View {
        ComposerPickerStagesView(state: stateBinding) { dismiss() }
            .presentationDetents([.height(ComposerPickerLayout.effortStageHeight), .large], selection: detentSelection)
            .presentationDragIndicator(.visible)
            .presentationCornerRadius(ComposerPickerLayout.sheetCornerRadius)
            .presentationBackground(palette.sheet.color)
            .onAppear(perform: restoreFavorites)
            .onChange(of: currentConfig) { _, _ in reconcile() }
            .onChange(of: models) { _, _ in reconcile() }
            .onChange(of: traits) { _, _ in reconcile() }
            .onChange(of: extras) { _, _ in reconcile() }
            .onChange(of: session.state.extras.favoriteModelIDs) { _, next in
                storedFavorites = next.sorted().joined(separator: "\n")
            }
    }

    private func reconcile() {
        session.reconcile(
            models: models,
            config: currentConfig,
            traits: traits,
            extras: extras,
            canUpdateRuntime: canUpdateRuntime
        )
    }

    private func restoreFavorites() {
        var state = session.state
        let stored = Set(storedFavorites.split(separator: "\n").map(String.init))
        for id in stored where !state.extras.favoriteModelIDs.contains(id) {
            state.toggleFavorite(modelID: id)
        }
        _ = session.update(state)
    }
}
