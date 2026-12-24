import SwiftUI

/// Navigator destination for `.threadSettingsSheet` (Stage 1 effort sheet) and `.threadModelPicker` (Stage 2 models).
/// Reuses the existing two-stage `ComposerModelPickerSheet` and applies each choice immediately through
/// `ThreadDetailViewModel.updateComposerConfiguration(_:)`.
public struct ComposerPickerRouteView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: ThreadDetailViewModel
    public let initialStage: ComposerPickerStage

    public init(viewModel: ThreadDetailViewModel, initialStage: ComposerPickerStage = .effort) {
        self.viewModel = viewModel
        self.initialStage = initialStage
    }

    public var body: some View {
        ComposerModelPickerSheet(
            models: viewModel.availableModels,
            currentConfig: viewModel.composerConfig,
            initialStage: initialStage,
            mode: Self.mode(for: initialStage),
            favorites: .thread(viewModel),
            onModelPick: { viewModel.pickedModel($0) }
        ) { updated in
            Task { await viewModel.updateComposerConfiguration(updated) }
        }
        .environment(\.goatPalette, palette)
        #if os(iOS)
        .toolbar(.hidden, for: .navigationBar)
        #endif
        .task(id: viewModel.loadTaskKey) {
            if case .idle = viewModel.loadState {
                await viewModel.load()
            }
        }
    }

    /// `.threadSettingsSheet` is the two-stage sheet; `.threadModelPicker` is RN's catalog alone.
    public static func mode(for initialStage: ComposerPickerStage) -> ComposerPickerSheetMode {
        initialStage == .models ? .catalog : .twoStage
    }
}

/// How the picker sheet behaves: the two-stage settings sheet (effort, then the models), or the catalog alone
/// (RN ThreadModelPicker, ThreadSettingsSheet.tsx:53-62: back and a pick both close it).
public enum ComposerPickerSheetMode: Sendable, Equatable {
    case twoStage
    case catalog

    public var showsCollapse: Bool { self == .twoStage }
    public var closesOnModelPick: Bool { self == .catalog }
    var detents: Set<PresentationDetent> {
        self == .catalog ? [.large] : [.height(ComposerPickerLayout.effortStageHeight), .large]
    }
}

/// Shared picker route dispatch used by the composer pill, `/model`, and the local `.sheet` fallback.
@MainActor
public enum ComposerPickerNavigation {
    public static func threadRef(for viewModel: ThreadDetailViewModel) -> GoatThreadRef {
        // The view model's own machine key, even when empty: the routed sheet asks the workspace for the view model
        // under this key, and another key would make a new, idle one (pass 11 P11T-03).
        GoatThreadRef(environmentId: viewModel.machineID ?? "", threadId: viewModel.threadID)
    }

    /// Opens `.threadSettingsSheet` (or `.threadModelPicker` for `.models`) via `GoatNavigator` when registered;
    /// falls back to `viewModel.isModelPickerPresented = true` when no navigator or registration exists.
    @discardableResult
    public static func open(
        stage: ComposerPickerStage = .effort,
        for viewModel: ThreadDetailViewModel,
        navigator: GoatNavigator?
    ) -> Bool {
        let ref = threadRef(for: viewModel)
        let route: GoatRoute = stage == .models ? .threadModelPicker(ref) : .threadSettingsSheet(ref)
        if let navigator, navigator.canOpen(route.name) {
            viewModel.isModelPickerPresented = false
            return navigator.navigate(route)
        }
        viewModel.isModelPickerPresented = true
        return false
    }

    /// True only when no navigator or `.threadSettingsSheet` registration exists, keeping previews/tests working.
    public static func usesLocalSheetFallback(navigator: GoatNavigator?) -> Bool {
        guard let navigator else { return true }
        return !navigator.canOpen(.threadSettingsSheet)
    }
}
