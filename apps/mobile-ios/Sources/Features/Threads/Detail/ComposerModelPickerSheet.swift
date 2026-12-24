import SwiftUI

/// Model, reasoning effort, runtime and provider options. One sheet in two stages (owner Option A, RN `#6356`).
///
/// Stage 1 is the compact effort sheet. Its model line expands the same sheet into Stage 2. Every effort, speed,
/// option, runtime and model change is applied immediately. There is no Apply button and no save on dismiss.
public struct ComposerModelPickerSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    public let models: [ComposerModelOption]
    public let onChange: (ComposerConfiguration) -> Void
    private let onModelPick: (ComposerConfiguration) -> Void
    private let currentConfig: ComposerConfiguration
    private let traits: [String: ComposerModelTraits]
    private let extras: ComposerPickerExtras
    private let canUpdateRuntime: Bool
    private let mode: ComposerPickerSheetMode
    @State private var session: ComposerPickerSession
    @State private var stars: ComposerFavoritesSync?
    @AppStorage("goat.composer.favoriteModelIDs") private var storedFavorites: String = ""
    @AppStorage("goat.composer.hiddenModelIDs") private var storedHidden: String = ""
    @AppStorage("goat.composer.unhiddenModelIDs") private var storedUnhidden: String = ""

    /// - Parameters:
    ///   - traits: effort steps for each model. Models without an entry fall back to `ComposerModelTraits.inferred(from:)`.
    ///   - extras: favorite model ids. Speed and Persistent are `ComposerConfiguration.optionSelections`.
    ///   - favorites: the computer that keeps the stars. Without it they stay on the phone.
    ///   - onChange: called for each setting change, not when the sheet closes.
    ///   - onModelPick: called before `onChange` when the change picks a model or an account.
    public init(
        models: [ComposerModelOption],
        currentConfig: ComposerConfiguration,
        traits: [String: ComposerModelTraits] = [:],
        extras: ComposerPickerExtras = ComposerPickerExtras(),
        initialStage: ComposerPickerStage = .effort,
        canUpdateRuntime: Bool = true,
        mode: ComposerPickerSheetMode = .twoStage,
        favorites: ComposerFavoritesSource? = nil,
        onModelPick: @escaping (ComposerConfiguration) -> Void = { _ in },
        onChange: @escaping (ComposerConfiguration) -> Void
    ) {
        self.mode = mode
        self.models = models
        self.onModelPick = onModelPick
        self.onChange = onChange
        self.currentConfig = currentConfig
        self.traits = traits
        self.extras = extras
        self.canUpdateRuntime = canUpdateRuntime
        self._stars = State(initialValue: favorites.map { ComposerFavoritesSync(source: $0) })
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
                let pickedModel = next.config.modelID != session.state.config.modelID
                    || next.config.providerInstanceID != session.state.config.providerInstanceID
                if let config = session.update(next) {
                    if pickedModel { onModelPick(config) }
                    onChange(config)
                }
                // RN ThreadModelPicker closes once a model is picked (ThreadSettingsSheet.tsx:53-62).
                if pickedModel, mode.closesOnModelPick { dismiss() }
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
        ComposerPickerStagesView(state: stateBinding, showsCollapse: mode.showsCollapse) { dismiss() }
            .presentationDetents(mode.detents, selection: detentSelection)
            .presentationDragIndicator(.visible)
            .presentationCornerRadius(ComposerPickerLayout.sheetCornerRadius)
            .presentationBackground(palette.sheet.color)
            .environment(\.composerFavoritesSync, stars)
            .onAppear(perform: restoreFavorites)
            // Models can arrive after the sheet, and stars kept on the phone are saved only with their provider.
            .task(id: models.isEmpty) { await stars?.load(models: models) }
            .onChange(of: stars?.modelIDs) { _, ids in if let ids { showFavorites(ids) } }
            .alert(
                starsNotSavedTitle,
                isPresented: Binding(get: { stars?.errorMessage != nil }, set: { if !$0 { stars?.errorMessage = nil } })
            ) {
                Button(GoatL10n.sourceText("OK"), role: .cancel) {}
            } message: {
                Text(stars?.errorMessage ?? "")
            }
            .onChange(of: currentConfig) { _, _ in reconcile() }
            .onChange(of: models) { _, _ in reconcile() }
            .onChange(of: traits) { _, _ in reconcile() }
            .onChange(of: extras) { _, _ in reconcile() }
            .onChange(of: session.state.extras.favoriteModelIDs) { _, next in
                // The computer's stars are saved where they are read, for every computer at once.
                guard stars?.modelIDs == nil else { return }
                storedFavorites = next.sorted().joined(separator: "\n")
            }
            .onChange(of: session.state.extras.hiddenModelIDs) { _, next in
                storedHidden = next.sorted().joined(separator: "\n")
            }
            .onChange(of: session.state.extras.unhiddenModelIDs) { _, next in
                storedUnhidden = next.sorted().joined(separator: "\n")
            }
    }

    private var starsNotSavedTitle: String {
        GoatL10n.sourceText("Favorites not saved", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }

    private func showFavorites(_ ids: Set<String>) {
        var state = session.state
        for id in state.extras.favoriteModelIDs.symmetricDifference(ids) { state.toggleFavorite(modelID: id) }
        _ = session.update(state)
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
        let hidden = Set(storedHidden.split(separator: "\n").map(String.init))
        for id in hidden where !state.extras.hiddenModelIDs.contains(id) {
            if let model = state.models.first(where: { $0.id == id }), !state.isHidden(model) {
                state.toggleHidden(modelID: id)
            }
        }
        let unhidden = Set(storedUnhidden.split(separator: "\n").map(String.init))
        for id in unhidden where !state.extras.unhiddenModelIDs.contains(id) {
            if let model = state.models.first(where: { $0.id == id }), state.isHidden(model) {
                state.toggleHidden(modelID: id)
            }
        }
        _ = session.update(state)
    }
}
