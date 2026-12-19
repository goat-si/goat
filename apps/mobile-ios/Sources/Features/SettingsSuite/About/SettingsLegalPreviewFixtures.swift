#if DEBUG
import Foundation

public enum SettingsLegalPreviewFixtures {
    @MainActor
    public static func failed() -> SettingsLegalViewModel {
        let model = SettingsLegalViewModel(onClose: {}, onOpenURL: { _ in })
        model.loadFailed(description: "The page could not be loaded.")
        return model
    }

    @MainActor
    public static func ready() -> SettingsLegalViewModel {
        SettingsLegalViewModel(onClose: {}, onOpenURL: { _ in })
    }
}
#endif
