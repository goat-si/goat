import SwiftUI

/// Dictation running while its composer is off screen (RN `EdgeDictationPill.tsx`): a small tab at the trailing edge
/// that opens into cancel, the draft's name and finish.
public struct EdgeDictationPillView: View {
    static let height: CGFloat = 44
    static let collapsedWidth: CGFloat = 72
    static let expandedWidth: CGFloat = 288

    @Environment(\.goatPalette) private var palette
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.locale) private var locale
    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private let store: GlobalVoiceInputStore
    private let hostID: UUID
    @Binding private var isExpanded: Bool

    public init(store: GlobalVoiceInputStore, hostID: UUID, isExpanded: Binding<Bool>) {
        self.store = store
        self.hostID = hostID
        _isExpanded = isExpanded
    }

    public var body: some View {
        if let session = store.floatingSession(hostID: hostID) {
            let shape = UnevenRoundedRectangle(
                topLeadingRadius: Self.height / 2,
                bottomLeadingRadius: Self.height / 2,
                style: .continuous
            )
            Group {
                if isExpanded {
                    expanded(session)
                } else {
                    collapsed(session)
                }
            }
            .frame(width: isExpanded ? Self.expandedWidth : Self.collapsedWidth, height: Self.height)
            .background(palette.card.color, in: shape)
            .overlay(shape.strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
            .clipShape(shape)
            .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
            .animation(reduceMotion ? nil : .easeOut(duration: 0.26), value: isExpanded)
            .onDisappear { isExpanded = false }
        }
    }

    private func isError(_ session: GlobalVoiceInputStore.Session) -> Bool {
        let kind = session.voice.presentation.statusKind
        return kind == .error || kind == .permissionDenied
    }

    private func collapsed(_ session: GlobalVoiceInputStore.Session) -> some View {
        let status = session.voice.presentation.statusLabel ?? GoatL10n.sourceText("Dictation", locale: language)
        return Button { isExpanded = true } label: {
            HStack(spacing: 6) {
                if isError(session) {
                    Image(systemName: "exclamationmark.circle")
                        .font(.system(size: 16, weight: .medium))
                        .foregroundStyle(palette.danger.color)
                } else if session.voice.state.phase == .recording {
                    Circle().fill(palette.danger.color).frame(width: 8, height: 8)
                    elapsed(session)
                } else {
                    ProgressView().controlSize(.small)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(GoatL10n.sourceText("\(status), dictating into \(session.label)", locale: language))
        .accessibilityHint(GoatL10n.sourceText("Shows dictation controls", locale: language))
    }

    private func expanded(_ session: GlobalVoiceInputStore.Session) -> some View {
        let presentation = session.voice.presentation
        let failed = isError(session)
        return HStack(spacing: 0) {
            iconButton("xmark", size: 13, label: GoatL10n.sourceText(failed ? "Dismiss voice input error" : "Cancel dictation", locale: language)) {
                Task { await store.cancel() }
            }
            Button { isExpanded = false } label: {
                VStack(alignment: .leading, spacing: 0) {
                    Text(failed ? (presentation.statusLabel ?? session.label) : session.label)
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(failed ? palette.danger.color : palette.foreground.color)
                    if !failed, let destination = presentation.destination {
                        Text(destination)
                            .font(.system(.caption))
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }
                .lineLimit(failed ? 2 : 1)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityHint(GoatL10n.sourceText("Hides dictation controls", locale: language))

            if session.voice.state.phase == .recording {
                VoiceWaveformMeterView(
                    levels: session.voice.audioLevels,
                    barCount: VoiceInputMetering.compactWaveformBarCount,
                    barHeight: 16,
                    reduceMotion: reduceMotion
                )
                .frame(width: 36)
                .accessibilityHidden(true)
                elapsed(session).padding(.leading, 6)
                Button {
                    Task { await store.finish() }
                } label: {
                    Image(systemName: "checkmark")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(palette.primaryForeground.color)
                        .frame(width: 28, height: 28)
                        .background(palette.primary.color, in: Circle())
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel(GoatL10n.sourceText("Finish dictation", locale: language))
            } else if failed {
                if ComposerDictationButtons.opensSettings(session.voice.state) {
                    iconButton("mic", size: 16, label: GoatL10n.sourceText("Open microphone settings", locale: language)) {
                        Task { await store.cancel() }
                        ComposerAttachmentPickers.openSettings()
                    }
                } else if session.voice.state.errorAction == .retry, session.voice.isAvailable {
                    iconButton("mic", size: 16, label: GoatL10n.sourceText("Retry dictation", locale: language)) {
                        Task { await store.retry() }
                    }
                }
            } else {
                ProgressView()
                    .controlSize(.small)
                    .goatMinTouchTarget()
                    .accessibilityLabel(presentation.statusLabel ?? GoatL10n.sourceText("Working", locale: language))
            }
        }
    }

    private func elapsed(_ session: GlobalVoiceInputStore.Session) -> some View {
        Text(VoiceComposerPresentation.formatElapsed(session.voice.elapsedSeconds))
            .font(GoatTokens.Typography.badge)
            .foregroundStyle(palette.foreground.color)
            .goatTabularDigits()
    }

    private func iconButton(_ symbol: String, size: CGFloat, label: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: size, weight: .medium))
                .foregroundStyle(palette.iconMuted.color)
                .goatMinTouchTarget()
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }
}
