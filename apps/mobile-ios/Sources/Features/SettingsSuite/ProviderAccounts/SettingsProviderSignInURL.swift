import Foundation

/// SignInUrl (packages/contracts/src/providerSetup.ts:33-38, origin/goat2).
enum SettingsProviderSignInURL {
    static func parse(_ value: String) -> URL? {
        guard value.count <= 16_384, let url = URL(string: value),
              let scheme = url.scheme?.lowercased(), scheme == "http" || scheme == "https",
              url.host != nil else { return nil }
        return url
    }
}
