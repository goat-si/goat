import Foundation
import Observation

/// The voice service of a call. Automatic follows GOAT's own order.
public enum LiveVoiceCallService: String, CaseIterable, Identifiable, Sendable {
    case automatic, chatGPT = "chatgpt", openAI = "openai", gemini, grok, onComputer = "on_computer"

    public var id: String { rawValue }

    var transport: LiveVoiceV2Transport? {
        switch self {
        case .automatic: nil
        case .chatGPT: .codexWebrtc
        case .openAI: .openaiWebrtc
        case .gemini: .geminiPcm
        case .grok: .xaiPcm
        case .onComputer: .localStt
        }
    }

    func title(_ locale: Locale) -> String {
        switch self {
        case .automatic: LiveVoiceCallServiceL10n.string(.automatic, locale)
        case .chatGPT: "ChatGPT"
        case .openAI: "OpenAI"
        case .gemini: "Gemini"
        case .grok: "Grok"
        case .onComputer: LiveVoiceCallServiceL10n.string(.onComputer, locale)
        }
    }
}

enum LiveVoiceCallServiceL10n {
    enum Key: String, CaseIterable, Sendable {
        case title = "live_voice_service_title"
        case hint = "live_voice_service_hint"
        case automatic = "live_voice_service_automatic"
        case onComputer = "live_voice_service_on_computer"
    }

    static func string(_ key: Key, _ locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.string(forKey: key.rawValue, defaultValue: key.rawValue, locale: locale)
    }
}

/// The person's choice, kept on this phone for the calls to every computer.
@Observable
@MainActor
public final class LiveVoiceCallServiceStore {
    public static let shared = LiveVoiceCallServiceStore()
    static let key = "goat.liveVoice.callService"

    @ObservationIgnored private let defaults: UserDefaults
    public var service: LiveVoiceCallService {
        didSet { defaults.set(service.rawValue, forKey: Self.key) }
    }

    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        service = defaults.string(forKey: Self.key).flatMap(LiveVoiceCallService.init(rawValue:)) ?? .automatic
    }
}
