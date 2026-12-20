import Foundation

enum SettingsChannelAuthorizationError: Error { case cancelled }

// RN: mobileBotChannels.ts:45-121, checks the redirect URI and its state before completing OAuth.
enum SettingsChannelOAuthCallback {
    private static func equalState(_ left: String, _ right: String) -> Bool {
        let a = Array(left.utf8), b = Array(right.utf8)
        guard a.count == b.count else { return false }
        var difference: UInt8 = 0
        for (x, y) in zip(a, b) { difference |= x ^ y }
        return difference == 0
    }
    static func parse(_ url: URL, expectedScheme: String, expectedState: String, expectedStateRef: String? = nil) throws -> (state: String, handoff: String) {
        guard let parts = URLComponents(url: url, resolvingAgainstBaseURL: false),
              parts.scheme?.lowercased() == expectedScheme.lowercased(), parts.host?.lowercased() == "oauth",
              parts.path == "/callback", parts.user == nil, parts.password == nil,
              parts.port == nil, parts.fragment == nil else {
            throw GoatCoreError.rpcFailure(message: "OAuth callback did not match the allowlisted app redirect URI.")
        }
        let items = parts.queryItems ?? []
        for key in ["state", "state_ref", "handoff", "handoff_code", "code", "error"] {
            guard items.filter({ $0.name == key }).count <= 1 else {
                throw GoatCoreError.rpcFailure(message: "Malformed OAuth callback URL.")
            }
        }
        func value(_ name: String) -> String? {
            let matches = items.filter { $0.name == name }
            return matches.count == 1 ? matches[0].value : nil
        }
        // RN reports the provider's error before anything else (mobileBotChannels.ts:79-85).
        if let error = value("error"), !error.isEmpty {
            let redacted = SettingsChannelPresentation.redact(error)
            throw GoatCoreError.rpcFailure(message: redacted.isEmpty ? "Sign-in was declined." : redacted)
        }
        let handoffs = items.filter { ["handoff", "handoff_code", "code"].contains($0.name) }
        guard handoffs.count <= 1 else { throw GoatCoreError.rpcFailure(message: "Malformed OAuth callback URL.") }
        guard handoffs.count == 1,
              let handoff = handoffs[0].value?.trimmingCharacters(in: .whitespacesAndNewlines),
              !handoff.isEmpty else { throw GoatCoreError.rpcFailure(message: "OAuth callback did not include a handoff code.") }
        if let state = value("state"), !state.isEmpty {
            guard equalState(state, expectedState) else { throw GoatCoreError.rpcFailure(message: Self.stateMismatch) }
            return (state, handoff)
        }
        // The bridge's handoff + state_ref redirect (mobileBotChannels.ts:115-120): a non-empty reference and a
        // strong expected state are enough, since the host redeems the original state. When the start response
        // named its reference, it must also match.
        let stateRef = (value("state_ref") ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !stateRef.isEmpty, expectedState.count >= 16 else {
            throw GoatCoreError.rpcFailure(message: "OAuth state reference missing. Please try connecting again.")
        }
        if let expectedStateRef, !expectedStateRef.isEmpty, !equalState(stateRef, expectedStateRef) {
            throw GoatCoreError.rpcFailure(message: Self.stateMismatch)
        }
        return (expectedState, handoff)
    }
    static let stateMismatch = "OAuth state mismatch. Please try connecting again."
}
