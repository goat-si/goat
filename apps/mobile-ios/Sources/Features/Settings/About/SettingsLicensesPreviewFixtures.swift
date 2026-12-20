#if DEBUG
import Foundation

public enum SettingsLicensesPreviewFixtures {
    @MainActor
    public static func populated() -> SettingsLicensesViewModel {
        SettingsLicensesViewModel(provider: Fixed(manifest: sample), onOpen: { _ in }, onOpenURL: { _ in })
    }

    @MainActor
    public static func unavailable() -> SettingsLicensesViewModel {
        SettingsLicensesViewModel(provider: Fixed(manifest: nil), onOpen: { _ in }, onOpenURL: { _ in })
    }

    private static let sample = OpenSourceLicenseManifest(entries: [
        OpenSourceLicenseEntry(
            bundles: ["ios"], kind: .package, license: "Apache-2.0", name: "Swift",
            noticeText: "Copyright Swift", sourceURL: "https://swift.org", version: "6.0"
        ),
    ])

    @MainActor
    private final class Fixed: OpenSourceLicenseProviding {
        let manifest: OpenSourceLicenseManifest?
        init(manifest: OpenSourceLicenseManifest?) { self.manifest = manifest }
        func loadManifest() -> OpenSourceLicenseManifest? { manifest }
    }
}
#endif
