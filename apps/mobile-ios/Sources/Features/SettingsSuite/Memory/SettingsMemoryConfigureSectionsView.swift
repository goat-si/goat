import SwiftUI

/// Container mounting the five M-d legacy Configure sections
/// (MemoryGenerationSettings, MemorySyncDiagnostics, MemoryProjectSettings,
/// MemorySharingSettings, MemoryImportSettings) inside Configure when available.
public struct SettingsMemoryConfigureSectionsView: View {
    let generation: SettingsMemoryGenerationViewModel?
    let syncDiagnostics: SettingsMemorySyncDiagnosticsViewModel?
    let projectSettings: SettingsMemoryProjectSettingsViewModel?
    let projectPicker: SettingsMemoryProjectPickerViewModel?
    let sharing: SettingsMemorySharingViewModel?
    let importSettings: SettingsMemoryImportViewModel?

    public init(
        generation: SettingsMemoryGenerationViewModel? = nil,
        syncDiagnostics: SettingsMemorySyncDiagnosticsViewModel? = nil,
        projectSettings: SettingsMemoryProjectSettingsViewModel? = nil,
        projectPicker: SettingsMemoryProjectPickerViewModel? = nil,
        sharing: SettingsMemorySharingViewModel? = nil,
        importSettings: SettingsMemoryImportViewModel? = nil
    ) {
        self.generation = generation
        self.syncDiagnostics = syncDiagnostics
        self.projectSettings = projectSettings
        self.projectPicker = projectPicker
        self.sharing = sharing
        self.importSettings = importSettings
    }

    public var body: some View {
        if let generation {
            SettingsMemoryGenerationSectionView(model: generation)
        }
        if let syncDiagnostics {
            SettingsMemorySyncDiagnosticsView(model: syncDiagnostics)
        }
        if let projectSettings, let projectPicker {
            SettingsMemoryProjectSettingsView(model: projectSettings, pickerModel: projectPicker)
        }
        if let sharing {
            SettingsMemorySharingSectionView(model: sharing)
        }
        if let importSettings {
            SettingsMemoryImportSectionView(model: importSettings)
        }
    }
}
