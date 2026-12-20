#if DEBUG
import Foundation

public enum SettingsAboutPreviewFixtures {
    @MainActor
    public static func production() -> SettingsAboutViewModel {
        SettingsAboutViewModel(
            build: SettingsAboutBuildInfo(
                version: "2.0.0", build: "8",
                bundleIdentifier: GoatAppIdentity.productionCutover.bundleIdentifier,
                penChannel: .release
            ),
            onOpen: { _ in }, onOpenURL: { _ in true }
        )
    }

    @MainActor
    public static func development() -> SettingsAboutViewModel {
        SettingsAboutViewModel(
            build: SettingsAboutBuildInfo(
                version: "1.2.3", build: "45", bundleIdentifier: "si.goat.goat2.mobile.dev", penChannel: .dev
            ),
            onOpen: { _ in }, onOpenURL: { _ in true }
        )
    }
}
#endif
