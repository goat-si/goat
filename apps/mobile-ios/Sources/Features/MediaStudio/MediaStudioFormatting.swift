import Foundation
import CoreGraphics

/// Display formatting, ratio descriptor/glyph math, provider status copy, and error sanitization
/// matching RN `displayFormat.ts`, `mediaRatioGlyph.tsx`, and `MobileMediaProvidersSheet.tsx`.
public extension MediaStudioLogic {
    private static let providerDisplayNames: [String: String] = [
        "openai": "OpenAI",
        "google": "Google Gemini",
        "xai": "xAI",
        "codex_cli": "Codex (ChatGPT)",
        "antigravity_cli": "Antigravity (Gemini)",
        "grok_cli": "Grok",
    ]

    /// CLI auth state resolution (`mediaGen.ts:60-71`).
    static func providerCliAuth(_ provider: MediaProviderStatus) -> MediaCliAuthState {
        if let state = provider.cliAuth { return state }
        return provider.detected ? .signedIn : .notSignedIn
    }

    /// Provider status row subtitle (`MobileMediaProvidersSheet.tsx:81-95`).
    static func providerStatusLabel(_ provider: MediaProviderStatus) -> String {
        if provider.routeKind == .byok {
            if provider.hasStoredKey { return "Key saved" }
            if provider.detected { return "From environment" }
            return "Not set"
        }
        switch providerCliAuth(provider) {
        case .notInstalled: return "Not installed"
        case .notSignedIn: return "Not signed in"
        case .signedIn: return "Signed in"
        }
    }

    /// Human-readable provider display name (`displayFormat.ts:29-38`).
    static func formatProviderName(
        _ provider: String?,
        capabilities: MediaCapabilitiesResponse?
    ) -> String {
        guard let raw = provider?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else { return "" }
        if let match = capabilities?.providers.first(where: { $0.provider == raw }), !match.displayName.isEmpty {
            return match.displayName
        }
        return providerDisplayNames[raw.lowercased()] ?? raw
    }

    /// Human-readable model display name (`displayFormat.ts:40-56`).
    static func formatModelDisplayName(
        provider: String?,
        modelId: String?,
        capabilities: MediaCapabilitiesResponse?
    ) -> String {
        let rawModel = modelId?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let rawProvider = provider?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !rawModel.isEmpty, let models = capabilities?.models {
            if let exact = models.first(where: { $0.modelId == rawModel && (rawProvider.isEmpty || $0.provider == rawProvider) }),
               !exact.displayName.isEmpty
            {
                return exact.displayName
            }
            if let byId = models.first(where: { $0.modelId == rawModel }), !byId.displayName.isEmpty {
                return byId.displayName
            }
        }
        return rawModel
    }

    /// Combined `Provider · Model` label (`displayFormat.ts:58-69`).
    static func formatMediaModelLabel(
        provider: String?,
        modelId: String?,
        capabilities: MediaCapabilitiesResponse?
    ) -> String {
        let providerName = formatProviderName(provider, capabilities: capabilities)
        let modelName = formatModelDisplayName(provider: provider, modelId: modelId, capabilities: capabilities)
        if !providerName.isEmpty, !modelName.isEmpty, modelName.lowercased().contains(providerName.lowercased()) {
            return modelName
        }
        if !providerName.isEmpty, !modelName.isEmpty {
            return "\(providerName) · \(modelName)"
        }
        return !modelName.isEmpty ? modelName : providerName
    }

    /// Ratio descriptor word (`displayFormat.ts:71-96`).
    static func formatRatioDescriptor(_ ratio: String?) -> String? {
        switch ratio?.trimmingCharacters(in: .whitespacesAndNewlines) {
        case "1:1": return "Square"
        case "16:9": return "Widescreen"
        case "9:16": return "Vertical"
        case "4:3": return "Classic"
        case "3:4", "2:3", "4:5": return "Portrait"
        case "3:2", "5:4": return "Landscape"
        case "21:9": return "Cinema"
        default: return nil
        }
    }

    /// Aspect-proportioned ratio glyph size (`mediaRatioGlyph.tsx:3-7`).
    static func ratioGlyphSize(_ ratio: String, size: CGFloat = 16) -> CGSize {
        let parts = ratio.split(separator: ":")
        guard parts.count == 2,
              let w = Double(parts[0]), let h = Double(parts[1]),
              w.isFinite, h.isFinite, w > 0, h > 0
        else {
            return CGSize(width: size, height: size)
        }
        let m = max(w, h)
        return CGSize(
            width: max(3, size * CGFloat(w / m)),
            height: max(3, size * CGFloat(h / m))
        )
    }

    /// Sanitizes raw host/HTTP/secret errors before showing in UI (`displayFormat.ts:98-148`).
    static func sanitizeError(_ raw: String?, fallback: String) -> String {
        guard let text = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else {
            return fallback
        }
        let lower = text.lowercased()
        if lower.contains("rate_limit") || lower.contains("rate limit") || lower.contains("too many requests") || lower.range(of: #"\b429\b"#, options: .regularExpression) != nil {
            return "Too many requests. Please wait a moment and try again."
        }
        if text.range(of: #"\b[A-Z]{2,}_(?:API_KEY|KEY|TOKEN|SECRET)\b"#, options: .regularExpression) != nil
            || lower.contains("unauthorized")
            || lower.contains("invalid_api_key")
            || lower.contains("invalid api key")
            || lower.contains("authentication")
            || lower.range(of: #"\b(401|403)\b"#, options: .regularExpression) != nil
        {
            return "Authentication failed. Check your provider account or API key."
        }
        if lower.contains("econnrefused") || lower.contains("failed to fetch") || lower.contains("networkerror") || lower.contains("enotfound") || lower.contains("socket hang up") {
            return "Could not reach the host. Check your connection and try again."
        }
        if lower.contains("content_policy") || lower.contains("safety") || lower.contains("moderation") || lower.contains("policy_violation") {
            return "The request was blocked by safety filters. Try adjusting your prompt."
        }
        if lower.contains("timed out") || lower.contains("timeout") || lower.contains("etimedout") {
            return "The request timed out. Please try again."
        }
        if text.range(of: #"^\s*[\{\[]|\n\s*at\s+\S+|\bHTTP\s+\d{3}\b"#, options: [.regularExpression, .caseInsensitive]) != nil
            || text.range(of: #"^[a-z][a-z0-9_.:-]{2,}$"#, options: .regularExpression) != nil
        {
            return fallback
        }
        if text.count > 220 {
            return String(text.prefix(217)) + "…"
        }
        return text
    }
}
