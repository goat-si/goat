import Foundation

/// The AI that gets the data: its name, its company, and its own page about training. The computer sends only an id.
enum ConnectAppsAIProvider: String, CaseIterable {
    case openAI, anthropic, antigravity, gemini, xAI, cursor

    /// Nil for a provider this version does not know. The words then say "the AI you chose".
    init?(providerID: String?) {
        guard let id = providerID?.lowercased() else { return nil }
        let marks: [(String, Self)] = [
            ("antigravity", .antigravity), ("claude", .anthropic), ("anthropic", .anthropic), ("codex", .openAI), ("openai", .openAI),
            ("chatgpt", .openAI), ("gemini", .gemini), ("google", .gemini), ("grok", .xAI), ("xai", .xAI), ("cursor", .cursor),
        ]
        guard let found = marks.first(where: { id.contains($0.0) }) else { return nil }
        self = found.1
    }

    var name: String {
        switch self {
        case .openAI: "ChatGPT"
        case .anthropic: "Claude"
        case .antigravity: "Antigravity"
        case .gemini: "Gemini"
        case .xAI: "Grok"
        case .cursor: "Cursor"
        }
    }

    var company: String {
        switch self {
        case .openAI: "OpenAI"
        case .anthropic: "Anthropic"
        case .antigravity, .gemini: "Google"
        case .xAI: "xAI"
        case .cursor: "Cursor"
        }
    }

    /// The provider's own page about its training setting.
    var trainingHelp: URL {
        let page = switch self {
        case .openAI: "https://help.openai.com/en/articles/7730893-data-controls-faq"
        case .anthropic: "https://privacy.claude.com/en/articles/10023580-is-my-data-used-for-model-training"
        case .antigravity: "https://antigravity.google/docs/settings/"
        case .gemini: "https://support.google.com/gemini/answer/13594961"
        case .xAI: "https://help.x.com/en/using-x/about-grok"
        case .cursor: "https://cursor.com/data-use"
        }
        return URL(string: page)!
    }
}

/// The words of the question about Google data, for one AI and one app.
struct ConnectAppsConsentWords: Equatable {
    let title: String
    let sends: String
    /// Keeps a Latin name and its Korean ending on one line.
    static let joiner = "\u{2060}"

    init(_ transfer: SettingsGoogleAITransfer, connectorID: String, locale: Locale) {
        let provider = ConnectAppsAIProvider(providerID: transfer.providerID)
        let isKorean = locale.language.languageCode?.identifier == "ko"
        title = transfer.policy == .blocked
            ? ConnectAppsText.blockedTitle.string(locale)
            : ConnectAppsText.consentTitle.format(locale, (provider?.name ?? ConnectAppsText.consentAnyAI.string(locale)) + (isKorean ? Self.joiner : ""))
        var company = provider?.company ?? ConnectAppsText.consentAnyCompany.string(locale)
        // Korean joins "to" to the name, and its form follows the last sound.
        if isKorean { company += Self.joiner + (provider == .anthropic ? "으로" : "로") }
        sends = Self.sending(connectorID).format(locale, company)
    }

    /// Why a computer sends no Google data to this AI.
    static func blocked(_ transfer: SettingsGoogleAITransfer, locale: Locale) -> String {
        switch transfer.reason {
        case "gemini_api_key_unverified_billing": ConnectAppsText.blockedBody.string(locale)
        case "antigravity_personal_telemetry_unverified": ConnectAppsText.blockedAntigravity.string(locale)
        case "gemini_key_not_ruled_out": ConnectAppsText.blockedGeminiPossible.string(locale)
        case "unverified_provider_training_policy":
            ConnectAppsText.blockedPolicy.format(locale, ConnectAppsAIProvider(providerID: transfer.providerID)?.name ?? ConnectAppsText.consentAnyAI.string(locale))
        default: ConnectAppsText.blockedUnknown.string(locale)
        }
    }

    private static func sending(_ connectorID: String) -> ConnectAppsText {
        let id = connectorID.lowercased()
        if id.contains("calendar") { return .consentSendCalendar }
        if id.contains("mail") { return .consentSendMail }
        if ["drive", "docs", "sheets", "slides"].contains(where: id.contains) { return .consentSendFiles }
        return .consentSendOther
    }
}
