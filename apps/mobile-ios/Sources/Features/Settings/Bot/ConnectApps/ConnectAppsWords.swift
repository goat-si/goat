import Foundation

/// Which words an app gets. The projection stays free of them.
enum ConnectAppsWords {
    /// One plain line about what a bot can do with the app.
    static func about(_ app: ConnectApp, locale: Locale) -> String {
        if let text = known[app.brandID] { return text.string(locale) }
        // A newer computer can send an app this version has no words for. Its own line shows unless it is technical.
        if !app.summary.isEmpty, !isTechnical(app.summary) { return app.summary }
        return (app.connector != nil ? ConnectAppsText.aboutCustom : .aboutOther).string(locale)
    }

    private static let known: [String: ConnectAppsText] = [
        "gmail": .aboutGmail, "google-calendar": .aboutCalendar, "google-drive": .aboutDrive, "google-docs": .aboutDocs,
        "google-sheets": .aboutSheets, "google-slides": .aboutSlides, "notion": .aboutNotion, "linear": .aboutLinear,
        "figma": .aboutFigma, "sentry": .aboutSentry, "supabase": .aboutSupabase, "cloudflare": .aboutCloudflare,
        "github": .aboutGitHub, "slack": .aboutSlack, "discord": .aboutDiscord, "telegram": .aboutTelegram, "apple-apps": .aboutApple,
    ]

    static let technicalWords = ["mcp", "stdio", "http", "oauth", "dcr", "json", "webhook", "endpoint", "token"]

    static func isTechnical(_ text: String) -> Bool {
        let words = text.lowercased().split { !$0.isLetter }.map(String.init)
        return words.contains(where: technicalWords.contains)
    }

    /// The Korean names people type for apps whose own name is English.
    private static let koreanNames: [String: String] = [
        "gmail": "지메일 구글 메일", "google-calendar": "구글 캘린더", "google-drive": "구글 드라이브", "google-docs": "구글 문서 독스",
        "google-sheets": "구글 시트", "google-slides": "구글 슬라이드", "notion": "노션", "linear": "리니어", "figma": "피그마",
        "sentry": "센트리", "supabase": "수파베이스", "cloudflare": "클라우드플레어", "github": "깃허브 깃헙", "slack": "슬랙",
        "discord": "디스코드", "telegram": "텔레그램", "apple-apps": "애플 앱 맥",
    ]

    static func search(_ app: ConnectApp, locale: Locale) -> [String] {
        [app.name, about(app, locale: locale), koreanNames[app.brandID], app.accountName].compactMap(\.self)
    }

    static func topic(_ topic: ConnectAppsTopic) -> ConnectAppsText {
        switch topic {
        case .productivity: .topicProductivity
        case .communication: .topicCommunication
        case .developer: .topicDeveloper
        case .design: .topicDesign
        case .device: .topicDevice
        }
    }

    static func section(_ kind: ConnectAppsSection.Kind) -> ConnectAppsText {
        switch kind {
        case .attention: .sectionAttention
        case .recommended: .sectionRecommended
        case .featured: .sectionFeatured
        case .more: .sectionMore
        }
    }

    /// The word on the row's button. A connected app shows it as plain text.
    static func button(_ app: ConnectApp) -> ConnectAppsText {
        switch app.state {
        case .connecting: return .actionConnecting
        case .connected where app.action != .signInAgain: return .actionConnected
        case .cancelled: return .actionRetry
        case .failed where app.action == .install || app.action == .retry: return .actionRetry
        default: break
        }
        switch app.action {
        case .connect: return .actionSignIn
        case .install, .openChannels, .openSourceControl: return .actionConnect
        case .setUpClient: return .actionSetUp
        case .signInAgain: return .actionSignInAgain
        case .retry: return .actionRetry
        case .reviewApproval, .reviewAccess, .confirmAI: return .actionReview
        case .turnOn: return .actionTurnOn
        case .addOnComputer: return .actionAddOnComputer
        case .details: return app.isUnavailable ? .actionNotYet : .actionDetails
        }
    }
}
