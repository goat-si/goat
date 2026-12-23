import SwiftUI

/// Route wrapper for `.newTaskThreadSettings` (RN `NewTaskThreadSettingsRouteScreen`): opens the
/// two-stage `ComposerModelPickerSheet` at Stage 1 (effort + model trigger + runtime/options) and writes
/// every tap directly to `viewModel.configuration`.
public struct NewTaskThreadSettingsScreen: View {
    @Bindable private var viewModel: NewTaskDraftViewModel

    public init(viewModel: NewTaskDraftViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        ComposerModelPickerSheet(
            models: viewModel.availableModels,
            currentConfig: viewModel.configuration ?? ComposerConfiguration(),
            traits: viewModel.modelTraits,
            initialStage: .effort,
            favorites: viewModel.record?.environmentId.map { ComposerFavoritesSource(client: viewModel.flow.client, environmentID: $0) },
            onChange: { next in
                viewModel.configuration = next
            }
        )
        #if os(iOS)
        .toolbar(.hidden, for: .navigationBar)
        #endif
    }
}

/// Route wrapper for `.newTaskModelPicker` (RN `NewTaskModelPickerRouteScreen`): opens `ComposerModelPickerSheet`
/// expanded directly to Stage 2 (the model catalog) and writes each selection to `viewModel.configuration`.
public struct NewTaskModelPickerScreen: View {
    @Bindable private var viewModel: NewTaskDraftViewModel

    public init(viewModel: NewTaskDraftViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        ComposerModelPickerSheet(
            models: viewModel.availableModels,
            currentConfig: viewModel.configuration ?? ComposerConfiguration(),
            traits: viewModel.modelTraits,
            initialStage: .models,
            mode: .catalog,
            favorites: viewModel.record?.environmentId.map { ComposerFavoritesSource(client: viewModel.flow.client, environmentID: $0) },
            onChange: { next in
                viewModel.configuration = next
            }
        )
        #if os(iOS)
        .toolbar(.hidden, for: .navigationBar)
        #endif
    }
}

/// A New task picker route opened with no active draft: it closes itself (pass 12 P12O1-02).
struct NewTaskClosingRoute: View {
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        Color.clear
            .onAppear { dismiss() }
    }
}
