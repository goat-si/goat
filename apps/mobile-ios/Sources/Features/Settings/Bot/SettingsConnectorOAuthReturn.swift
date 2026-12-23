import Foundation

// RN: useMobileConnectors.ts:151-184, 328-351. Callback carries state and result only.
enum SettingsConnectorOAuthReturn {
    struct PastedCallbackURL: Equatable, Sendable, CustomStringConvertible {
        let url: String
        let hasProviderError: Bool
        /// The person said no on the provider's page.
        var isDenied = false
        /// Google names itself in its return address.
        var isFromGoogle: Bool {
            URLComponents(string: url)?.queryItems?.contains { item in
                ["iss", "scope"].contains(item.name) && ["accounts.google.com", "googleapis.com", "mail.google.com"].contains { item.value?.contains($0) == true }
            } == true
        }
        var description: String { "PastedCallbackURL(providerError: \(hasProviderError))" }
    }

    /// Mirrors the host's callbackUrl contract without retaining or returning the code/state values.
    static func pastedCallbackURL(_ raw: String) -> PastedCallbackURL? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, let parts = URLComponents(string: trimmed),
              let scheme = parts.scheme?.lowercased(), parts.user == nil, parts.password == nil else { return nil }
        if scheme == "https" {
            guard let host = parts.host, !host.isEmpty, host.lowercased() != "pen.local" else { return nil }
        } else if scheme == "http" {
            guard let host = parts.host?.lowercased(), host == "localhost" || host == "127.0.0.1" || host == "::1" || host == "[::1]" else { return nil }
        } else {
            return nil
        }
        let items = parts.queryItems ?? []
        let states = items.filter { $0.name == "state" }
        let codes = items.filter { $0.name == "code" }
        let errors = items.filter { $0.name == "error" }
        guard states.count == 1, codes.count <= 1, errors.count <= 1,
              let state = states.first?.value?.trimmingCharacters(in: .whitespacesAndNewlines), !state.isEmpty else { return nil }
        let code = codes.first?.value?.trimmingCharacters(in: .whitespacesAndNewlines)
        let error = errors.first?.value?.trimmingCharacters(in: .whitespacesAndNewlines)
        guard (code.map { !$0.isEmpty } ?? false) || (error.map { !$0.isEmpty } ?? false) else { return nil }
        return PastedCallbackURL(url: trimmed, hasProviderError: error.map { !$0.isEmpty } ?? false, isDenied: error?.lowercased() == "access_denied")
    }

    /// Whether the build registers the scheme is the caller's check (GoatDeepLink.acceptsScheme, P12U-02).
    static func parse(_ url: URL, scheme: String, expectedState: String) -> String? {
        let scheme = scheme.lowercased()
        guard let parts = URLComponents(url: url, resolvingAgainstBaseURL: false),
              parts.scheme?.lowercased() == scheme, parts.host?.lowercased() == "oauth",
              parts.path.lowercased() == "/connector-callback", parts.user == nil, parts.password == nil,
              parts.port == nil, !(parts.fragment?.lowercased().contains("token") ?? false) else { return nil }
        let items = parts.queryItems ?? []
        guard !items.contains(where: { ["access_token", "refresh_token", "code"].contains($0.name.lowercased()) }) else { return nil }
        let states = items.filter { $0.name == "state" }
        let results = items.filter { $0.name == "result" }
        guard states.count == 1, let state = states[0].value?.trimmingCharacters(in: .whitespacesAndNewlines), !state.isEmpty, state == expectedState,
              results.count <= 1 else { return nil }
        let result = results.first?.value?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? "ok"
        if result == "error", items.contains(where: { $0.name != "state" && $0.value?.lowercased() == "access_denied" }) { return "cancelled" }
        return ["ok", "cancelled", "error"].contains(result) ? result : nil
    }
}
