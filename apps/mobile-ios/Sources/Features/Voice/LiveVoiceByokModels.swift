import Foundation

// MARK: - Realtime v1 & BYOK Contracts (`crates/goat2-contracts/src/realtime_voice.rs`)

public enum LiveVoiceMode: String, Codable, Sendable, Equatable, Hashable {
    case threadLive = "thread_live"
    case botLive = "bot_live"
}

public enum LiveVoiceTransportKind: String, Codable, Sendable, Equatable, Hashable {
    case codexWebrtcV3Byos = "codex_webrtc_v3_byos"
    case byokRealtime = "byok_realtime"
    case composablePipeline = "composable_pipeline"
}

public enum LiveVoiceAuthPolicy: String, Codable, Sendable, Equatable, Hashable {
    case officialAppServerOnly = "official_app_server_only"
    case explicitApiKeyOnly = "explicit_api_key_only"
    case localOnly = "local_only"
}

public enum LiveVoiceSessionState: String, Codable, Sendable, Equatable, Hashable {
    case idle
    case connecting
    case listening
    case thinking
    case speaking
    case interrupted
    case closed
    case error
}

public enum LiveVoiceByokProvider: String, Codable, Sendable, Equatable, Hashable, CaseIterable, Identifiable {
    case elevenlabs
    case openai
    case gemini
    case xai

    public var id: String { rawValue }

    public var displayName: String {
        switch self {
        case .elevenlabs: return "ElevenLabs"
        case .openai: return "OpenAI"
        case .gemini: return "Gemini"
        case .xai: return "Grok (xAI)"
        }
    }

    public var defaultVoiceFallback: String {
        switch self {
        case .elevenlabs: return ""
        case .openai: return "marin"
        case .gemini: return "Aoede"
        case .xai: return "ara"
        }
    }
}

public enum LiveVoiceHearingProvider: String, Codable, Sendable, Equatable, Hashable, CaseIterable, Identifiable {
    case local
    case elevenlabs
    case openai
    case gemini
    case xai

    public var id: String { rawValue }

    public var displayName: String {
        switch self {
        case .local: return GoatL10n.sourceText("Local")
        case .elevenlabs: return "ElevenLabs"
        case .openai: return "OpenAI"
        case .gemini: return "Gemini"
        case .xai: return "Grok"
        }
    }

    public var byokProvider: LiveVoiceByokProvider? {
        switch self {
        case .local: return nil
        case .elevenlabs: return .elevenlabs
        case .openai: return .openai
        case .gemini: return .gemini
        case .xai: return .xai
        }
    }
}

public enum LiveVoiceSpeakingProvider: String, Codable, Sendable, Equatable, Hashable, CaseIterable, Identifiable {
    case auto
    case device
    case elevenlabs
    case openai
    case gemini
    case xai

    public var id: String { rawValue }

    public var displayName: String {
        switch self {
        case .auto: return GoatL10n.sourceText("Auto")
        case .device: return GoatL10n.sourceText("Device")
        case .elevenlabs: return "ElevenLabs"
        case .openai: return "OpenAI"
        case .gemini: return "Gemini"
        case .xai: return "Grok"
        }
    }

    public var byokProvider: LiveVoiceByokProvider? {
        switch self {
        case .auto, .device: return nil
        case .elevenlabs: return .elevenlabs
        case .openai: return .openai
        case .gemini: return .gemini
        case .xai: return .xai
        }
    }
}

public enum LiveVoiceKeySource: String, Codable, Sendable, Equatable, Hashable {
    case none
    case vault
    case env

    public var statusDescription: String {
        switch self {
        case .vault: return GoatL10n.sourceText("Stored in vault")
        case .env: return GoatL10n.sourceText("From environment")
        case .none: return GoatL10n.sourceText("Not configured")
        }
    }
}

public struct LiveVoiceVoiceOption: Codable, Sendable, Equatable, Hashable, Identifiable {
    public let id: String
    public let name: String
    public let category: String?

    public init(id: String, name: String, category: String? = nil) {
        self.id = id
        self.name = name
        self.category = category
    }
}

public struct LiveVoiceProviderStatus: Sendable, Equatable, Identifiable {
    public var id: LiveVoiceByokProvider { provider }
    public let provider: LiveVoiceByokProvider
    public let label: String
    public let hasStoredKey: Bool
    public let keySource: LiveVoiceKeySource
    public let ready: Bool
    public let supportsRealtime: Bool
    public let supportsStt: Bool
    public let supportsTts: Bool
    public let defaultVoice: String
    public let voices: [LiveVoiceVoiceOption]
    public let reason: String?

    public init(
        provider: LiveVoiceByokProvider,
        label: String,
        hasStoredKey: Bool,
        keySource: LiveVoiceKeySource,
        ready: Bool,
        supportsRealtime: Bool,
        supportsStt: Bool,
        supportsTts: Bool,
        defaultVoice: String,
        voices: [LiveVoiceVoiceOption] = [],
        reason: String? = nil
    ) {
        self.provider = provider
        self.label = label
        self.hasStoredKey = hasStoredKey
        self.keySource = keySource
        self.ready = ready
        self.supportsRealtime = supportsRealtime
        self.supportsStt = supportsStt
        self.supportsTts = supportsTts
        self.defaultVoice = provider == .elevenlabs ? "" : defaultVoice
        self.voices = provider == .elevenlabs ? [] : voices
        self.reason = reason
    }
}

public struct LiveVoiceSettings: Sendable, Equatable {
    public var hearingProvider: LiveVoiceHearingProvider
    public var speakingProvider: LiveVoiceSpeakingProvider
    public var voices: [String: String]
    public var models: [String: String]

    public init(
        hearingProvider: LiveVoiceHearingProvider = .local,
        speakingProvider: LiveVoiceSpeakingProvider = .auto,
        voices: [String: String] = [:],
        models: [String: String] = [:]
    ) {
        self.hearingProvider = hearingProvider
        self.speakingProvider = speakingProvider
        self.voices = voices
        self.models = models
    }
}

public struct LiveVoiceByokConfigSnapshot: Sendable, Equatable {
    public let consumerOauthProxyingAllowed: Bool
    public let providers: [LiveVoiceProviderStatus]
    public let settings: LiveVoiceSettings

    public init(
        consumerOauthProxyingAllowed: Bool = false,
        providers: [LiveVoiceProviderStatus],
        settings: LiveVoiceSettings
    ) {
        self.consumerOauthProxyingAllowed = consumerOauthProxyingAllowed
        self.providers = providers
        self.settings = settings
    }
}

/// Write-only API key request body that redacts its secret across all string/debug representations.
public struct LiveVoiceKeySetRequest: Sendable, Equatable, CustomStringConvertible, CustomDebugStringConvertible {
    public let apiKey: String

    public init(apiKey: String) {
        self.apiKey = apiKey
    }

    public var description: String {
        "LiveVoiceKeySetRequest(apiKey: <redacted>)"
    }

    public var debugDescription: String {
        "LiveVoiceKeySetRequest(apiKey: <redacted>)"
    }
}

public struct LiveVoiceTtsRequest: Sendable, Equatable {
    public let text: String
    public let provider: LiveVoiceByokProvider?
    public let voice: String?
    public let model: String?

    public init(
        text: String,
        provider: LiveVoiceByokProvider? = nil,
        voice: String? = nil,
        model: String? = nil
    ) {
        self.text = text
        self.provider = provider
        self.voice = voice
        self.model = model
    }
}

public struct LiveVoiceBargeInRequest: Sendable, Equatable {
    public let expectedTurnID: UInt64?
    public let reason: String?

    public init(expectedTurnID: UInt64? = nil, reason: String? = nil) {
        self.expectedTurnID = expectedTurnID
        self.reason = reason
    }
}

public struct LiveVoiceBargeInResponse: Sendable, Equatable {
    public let sessionID: String
    public let accepted: Bool
    public let cancelledTurnID: UInt64
    public let activeTurnID: UInt64
    public let state: LiveVoiceSessionState

    public init(
        sessionID: String,
        accepted: Bool,
        cancelledTurnID: UInt64,
        activeTurnID: UInt64,
        state: LiveVoiceSessionState
    ) {
        self.sessionID = sessionID
        self.accepted = accepted
        self.cancelledTurnID = cancelledTurnID
        self.activeTurnID = activeTurnID
        self.state = state
    }
}

public struct LiveVoiceTransportCapability: Sendable, Equatable {
    public let transport: LiveVoiceTransportKind
    public let available: Bool
    public let authPolicy: LiveVoiceAuthPolicy
    public let reason: String?
    public let byokProviders: [LiveVoiceByokProvider]
    public let voices: [String]

    public init(
        transport: LiveVoiceTransportKind,
        available: Bool,
        authPolicy: LiveVoiceAuthPolicy,
        reason: String? = nil,
        byokProviders: [LiveVoiceByokProvider] = [],
        voices: [String] = []
    ) {
        self.transport = transport
        self.available = available
        self.authPolicy = authPolicy
        self.reason = reason
        self.byokProviders = byokProviders
        self.voices = voices
    }
}

public struct LiveVoiceCapabilitiesSnapshot: Sendable, Equatable {
    public let consumerOauthProxyingAllowed: Bool
    public let modes: [LiveVoiceMode]
    public let transports: [LiveVoiceTransportCapability]
    public let activeSessionCount: UInt32
    public let maxConcurrentSessions: UInt32

    public init(
        consumerOauthProxyingAllowed: Bool = false,
        modes: [LiveVoiceMode],
        transports: [LiveVoiceTransportCapability],
        activeSessionCount: UInt32,
        maxConcurrentSessions: UInt32
    ) {
        self.consumerOauthProxyingAllowed = consumerOauthProxyingAllowed
        self.modes = modes
        self.transports = transports
        self.activeSessionCount = activeSessionCount
        self.maxConcurrentSessions = maxConcurrentSessions
    }
}
