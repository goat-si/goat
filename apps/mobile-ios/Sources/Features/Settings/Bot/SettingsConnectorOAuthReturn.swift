import Foundation

// RN: useMobileConnectors.ts:151-184, 328-351. Callback carries state and result only.
enum SettingsConnectorOAuthReturn {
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
        return ["ok", "cancelled", "error"].contains(result) ? result : nil
    }
}
