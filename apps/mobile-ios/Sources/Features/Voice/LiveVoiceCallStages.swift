import SwiftUI

/// The computers whose live voice notice the person has read and accepted (RN liveVoiceConsent). Kept on this device.
@MainActor
public final class LiveVoiceConsentStore {
    public static let shared = LiveVoiceConsentStore()
    private static let key = "goat.liveVoice.acceptedComputers"
    private static let limit = 50
    private let defaults: UserDefaults

    public init(defaults: UserDefaults = .standard) { self.defaults = defaults }

    public func isAccepted(environmentID: String) -> Bool { accepted.contains(environmentID) }

    public func accept(environmentID: String) {
        defaults.set(Array((accepted.filter { $0 != environmentID } + [environmentID]).suffix(Self.limit)), forKey: Self.key)
    }

    private var accepted: [String] { defaults.stringArray(forKey: Self.key) ?? [] }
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

/// Shown before the first call to a computer: what leaves for the voice provider (LiveCallSheet.tsx:213).
struct LiveVoiceNoticeView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let target: LiveVoiceV2Target
    let computerName: String?
    let onStart: () -> Void
    let onCancel: () -> Void

    static func notice(for target: LiveVoiceV2Target) -> String {
        target.botID == nil
            ? "On this computer, voice follows the thread you open. Recent messages go to the voice provider. Speech can be sent as chat messages."
            : "Live voice shares recent chat context with the voice provider. Your speech may be sent directly to this chat."
    }

    var body: some View {
        let t = LiveVoiceL10n(locale)
        LiveVoiceStageLayout(target: target, computerName: computerName) {
            ViewThatFits(in: .vertical) {
                VStack(spacing: 20) {
                    LiveVoiceVelvetOrbView(phase: .idle, audioLevel: 0, isMuted: false, reduceMotion: true, diameter: 96)
                        .accessibilityHidden(true)
                    words(t)
                }
                ScrollView { words(t) }
            }
            .padding(24)
        } actions: {
            LiveVoiceStageButton(title: t("Cancel"), isPrimary: false, action: onCancel)
            LiveVoiceStageButton(title: t("Start call"), isPrimary: true, action: onStart)
        }
    }

    private func words(_ t: LiveVoiceL10n) -> some View {
        Text(t(Self.notice(for: target)))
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
