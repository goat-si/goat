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
            onChange: { next in
                viewModel.configuration = next
            }
        )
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
            onChange: { next in
                viewModel.configuration = next
            }
        )
    }
}
