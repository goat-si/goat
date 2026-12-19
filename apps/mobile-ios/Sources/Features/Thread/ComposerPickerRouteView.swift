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
            initialStage: initialStage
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
}

/// Shared picker route dispatch used by the composer pill, `/model`, and the local `.sheet` fallback.
@MainActor
public enum ComposerPickerNavigation {
    public static func threadRef(for viewModel: ThreadDetailViewModel) -> GoatThreadRef {
        let environmentID: String
        if let machineID = viewModel.machineID, !machineID.isEmpty {
            environmentID = machineID
        } else if case .loaded(let detail) = viewModel.loadState {
            environmentID = detail.summary.machineID
        } else {
            environmentID = ""
        }
        return GoatThreadRef(environmentId: environmentID, threadId: viewModel.threadID)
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
