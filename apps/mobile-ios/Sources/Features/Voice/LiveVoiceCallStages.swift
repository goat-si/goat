import SwiftUI

/// The computers whose live voice notice the person has read and accepted (RN liveVoiceConsent). Kept on this device.
@MainActor
@Observable
public final class LiveVoiceConsentStore {
    public static let shared = LiveVoiceConsentStore()
    /// A new key: the notice before it did not name the provider.
    private static let key = "goat.liveVoice.acceptedNamedProviders"
    private static let limit = 50
    @ObservationIgnored private let defaults: UserDefaults
    private var accepted: [String]

    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        accepted = defaults.stringArray(forKey: Self.key) ?? []
    }

    var hasAccepted: Bool { !accepted.isEmpty }

    public func isAccepted(environmentID: String) -> Bool { accepted.contains(environmentID) }

    public func accept(environmentID: String) {
        accepted = Array((accepted.filter { $0 != environmentID } + [environmentID]).suffix(Self.limit))
        defaults.set(accepted, forKey: Self.key)
    }

    func withdrawAll() {
        accepted = []
        defaults.removeObject(forKey: Self.key)
    }
}

/// A finished call whose words stay readable until it is closed (RN EndedLiveCall). It holds no microphone.
public struct EndedLiveCall: Equatable, Sendable {
    public let elapsedSeconds: Int
    public let transcript: [LiveVoiceTranscriptSegment]

    init(elapsedSeconds: Int, transcript: [LiveVoiceTranscriptSegment]) {
        self.elapsedSeconds = elapsedSeconds
        self.transcript = transcript
    }

    /// Nil for a call that never got through: there is nothing to look back at.
    @MainActor
    init?(_ controller: LiveVoiceV2SessionController) {
        elapsedSeconds = controller.elapsedSeconds
        transcript = controller.transcriptSegments.filter { !$0.text.isEmpty }
        guard controller.activeSession != nil || elapsedSeconds > 0 || !transcript.isEmpty else { return nil }
    }
}

/// Header, content and one row of actions: the frame of the notice and of the ended call.
private struct LiveVoiceStageLayout<Content: View, Actions: View>: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let target: LiveVoiceV2Target
    let computerName: String?
    @ViewBuilder let content: Content
    @ViewBuilder let actions: Actions

    var body: some View {
        VStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 2) {
                Text(target.shownTitle(locale))
                    .font(GoatTokens.Typography.headerTitle)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                if let computerName, !computerName.isEmpty {
                    Text(computerName)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                }
            }
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.workspaceHeaderHeight, alignment: .leading)
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            Divider().overlay(palette.hairlineColor)
            content.frame(maxWidth: .infinity, maxHeight: .infinity)
            HStack(spacing: 12) { actions }
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                .padding(.vertical, 12)
        }
        .background(palette.screen.color.ignoresSafeArea())
    }
}

private struct LiveVoiceStageButton: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    let isPrimary: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Text(title)
                .font(GoatTokens.Typography.pill)
                .foregroundStyle((isPrimary ? palette.primaryForeground : palette.foreground).color)
                .padding(.horizontal, 20)
                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                .background((isPrimary ? palette.primary : palette.groupedCard).color, in: Capsule())
        }
        .buttonStyle(.plain)
    }
}

/// Who hears a call that has not started, as far as the computer says.
enum LiveVoiceNoticeProvider: Equatable, Sendable {
    /// The notice was accepted before. The call starts by itself once the chat's AI provider turns out to be agreed to as well.
    case checking
    case loading
    /// The computer did not answer, so nobody knows yet who would hear the call.
    case unknown
    /// The computer answered that it has no voice provider. The call's own screen shows how to set one up.
    case notSetUp
    /// The provider the call uses first, then the one it falls back to.
    case named([String])
    /// A speech model on the computer. No voice provider gets the sound.
    case computer

    init(_ capabilities: LiveVoiceV2Capabilities?, hasWebRTC: Bool, chosen: LiveVoiceV2Transport?) {
        guard let capabilities else { self = .unknown; return }
        guard capabilities.isUsable else { self = .notSetUp; return }
        var names: [String] = []
        for rtc in hasWebRTC ? [true, false] : [false] {
            guard let transport = LiveVoiceV2SessionController.preferredOffer(for: capabilities, hasWebRTC: rtc, chosen: chosen)?.transport,
                  capabilities.supportsTransport(transport), let name = Self.name(transport), !names.contains(name) else { continue }
            names.append(name)
        }
        self = names.isEmpty ? (capabilities.supportsTransport(.localStt) ? .computer : .notSetUp) : .named(names)
    }

    private static func name(_ transport: LiveVoiceV2Transport) -> String? {
        switch transport {
        case .codexWebrtc: "OpenAI (ChatGPT)"
        case .openaiWebrtc: "OpenAI"
        case .geminiPcm: "Google (Gemini)"
        case .xaiPcm: "xAI (Grok)"
        case .localStt: nil
        }
    }
}

/// Shown before the first call to a computer: what leaves for the voice provider (LiveCallSheet.tsx:213).
struct LiveVoiceNoticeView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let target: LiveVoiceV2Target
    let computerName: String?
    var provider = LiveVoiceNoticeProvider.unknown
    /// Who answers what is sent to the chat.
    var chat: AIDataRecipient?
    let onStart: () -> Void
    let onCancel: () -> Void

    static func notice(for target: LiveVoiceV2Target) -> String {
        target.botID == nil
            ? "On this computer, voice follows the thread you open. Recent messages go to the voice provider. Speech can be sent as chat messages."
            : "Live voice shares recent chat context with the voice provider. Your speech may be sent directly to this chat."
    }

    /// Names who gets the speech. Without an answer from the computer it stays general.
    static func words(for target: LiveVoiceV2Target, provider: LiveVoiceNoticeProvider, chat: AIDataRecipient? = nil, locale: Locale) -> String {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let hears: String
        switch provider {
        case .checking: return LiveVoiceL10n(locale)("Connecting")
        case .unknown: return AppStoreComplianceL10n.voiceProviderUnknown(language)
        case .loading, .notSetUp: return LiveVoiceL10n(locale)(notice(for: target))
        case .computer: hears = AppStoreComplianceL10n.voiceNoticeOnComputer(language)
        case .named(let names):
            let all = names.formatted(.list(type: .or, width: .standard).locale(language))
            hears = AppStoreComplianceL10n.voiceNotice(provider: all, isBot: target.botID != nil, language)
        }
        guard let chat else { return hears }
        return hears + "\n\n" + (chat.provider.map { AppStoreComplianceL10n.voiceChatProvider($0, language) } ?? AppStoreComplianceL10n.voiceChatUnnamed(language))
    }

    var body: some View {
        let t = LiveVoiceL10n(locale), language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        LiveVoiceStageLayout(target: target, computerName: computerName) {
            ViewThatFits(in: .vertical) {
                VStack(spacing: 20) {
                    LiveVoiceVelvetOrbView(phase: .idle, audioLevel: 0, isMuted: false, reduceMotion: true, diameter: 96)
                        .accessibilityHidden(true)
                    words
                }
                ScrollView { words }
            }
            .padding(24)
        } actions: {
            LiveVoiceStageButton(title: t("Cancel"), isPrimary: false, action: onCancel)
            LiveVoiceStageButton(title: provider == .unknown ? BotL10n.tryAgain(language) : t("Start call"), isPrimary: true, action: onStart)
                .disabled(provider == .loading || provider == .checking)
                .opacity(provider == .loading || provider == .checking ? 0.5 : 1)
        }
    }

    private var words: some View {
        Text(Self.words(for: target, provider: provider, chat: chat, locale: locale))
            .font(GoatTokens.Typography.body)
            .foregroundStyle(palette.foregroundMuted.color)
            .fixedSize(horizontal: false, vertical: true)
    }
}

/// After End: how long it took, what was said, and Call again (LiveCallSheet.tsx:242-253).
struct LiveVoiceEndedCallView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let call: EndedLiveCall
    let target: LiveVoiceV2Target
    let computerName: String?
    let onCallAgain: () -> Void
    let onClose: () -> Void

    var body: some View {
        let t = LiveVoiceL10n(locale)
        LiveVoiceStageLayout(target: target, computerName: computerName) {
            VStack(spacing: 0) {
                ScrollView {
                    LiveVoiceTranscriptView(segments: call.transcript, emptyText: "Nothing was said in this call.")
                        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                        .padding(.vertical, 20)
                }
                Text(t.callEnded(after: VoiceComposerPresentation.formatElapsed(call.elapsedSeconds)))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
                    .padding(.top, 8)
            }
        } actions: {
            LiveVoiceStageButton(title: t("Close"), isPrimary: false, action: onClose)
            LiveVoiceStageButton(title: t("Call again"), isPrimary: true, action: onCallAgain)
        }
    }
}

/// The words of a running or an ended call.
struct LiveVoiceTranscriptView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let segments: [LiveVoiceTranscriptSegment]
    let emptyText: String

    var body: some View {
        let t = LiveVoiceL10n(locale)
        VStack(alignment: .leading, spacing: 12) {
            if segments.isEmpty {
                Text(t(emptyText))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity, alignment: .center)
                    .padding(.vertical, 12)
            }
            ForEach(segments) { segment in
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 6) {
                        Text(t(segment.role == .user ? "You" : "Assistant"))
                        if segment.isInterrupted { Text(t("Stopped")) }
                    }
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)

                    Text(segment.text)
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foreground.color)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .padding(GoatTokens.Layout.cardPadding)
                .background(segment.role == .user ? palette.groupedCard.color : palette.card.color)
                .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
                .id(segment.id)
            }
        }
    }
}

/// Whether the call's captions keep scrolling to the newest line. Only the person's own scroll decides: scrolling up
/// stops it and scrolling back to the end starts it again. New lines growing the text never stop it by themselves.
struct LiveVoiceTranscriptFollow: Equatable {
    /// How close to the end still counts as at the end.
    static let tolerance: CGFloat = 32

    private(set) var follows = true
    private var isUserScrolling = false
    private var lastAtBottom = true

    static func isAtBottom(contentHeight: CGFloat, visibleMaxY: CGFloat) -> Bool {
        visibleMaxY >= contentHeight - tolerance
    }

    /// The scroll view moved or its content changed size.
    mutating func observe(atBottom: Bool) {
        lastAtBottom = atBottom
        if isUserScrolling { follows = atBottom }
    }

    /// True while a finger drags or flings the captions, false once they rest.
    mutating func userScrollChanged(isScrolling: Bool) {
        if !isScrolling, isUserScrolling { follows = lastAtBottom }
        isUserScrolling = isScrolling
    }
}
