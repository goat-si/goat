import Foundation

/// SignInUrl and external-link allowlist (providerSetup.ts:33-38; apps/mobile/src/lib/openExternalUrl.ts:52-82).
enum SettingsProviderSignInURL {
    static func parse(_ value: String) -> URL? {
        guard value.utf16.count <= 16_384, value == value.trimmingCharacters(in: .whitespacesAndNewlines),
              !value.unicodeScalars.contains(where: { $0.value <= 0x1f || $0.value == 0x7f }),
              value.range(of: "^https?://", options: [.regularExpression, .caseInsensitive]) != nil,
              let url = URL(string: value), let scheme = url.scheme?.lowercased(),
              scheme == "http" || scheme == "https", let host = url.host, !host.isEmpty,
              url.user == nil || url.user == "", url.password == nil || url.password == "" else { return nil }
        return url
    }
}
