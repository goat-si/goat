import SwiftUI

#if canImport(UIKit)
import UIKit
#endif

/// Recessed Precision monochrome voice dictation bar matching RN `ComposerDictationControl.tsx`.
///
/// Design invariants (`DESIGN.md` §1.3 `PHIL-01..06`, §10.2):
/// - One flat opaque raised bar (`palette.card`, `16pt` continuous radius, `1pt` `palette.border` rim),
///   with borderless flat tonal inline actions inside the card (zero nested bordered boxes).
/// - Pure monochrome ink waveform bars (`palette.foreground`, `2.5pt` capsules), tabular `M:SS`
///   timer (`>= 12pt` floor), and `>= 44x44pt` touch targets on every interactive control.
/// - Connects `@Environment(\.scenePhase)` so moving to background stops active capture cleanly.
public struct VoiceInputBarView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.locale) private var locale
    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    @Bindable public var viewModel: VoiceInputViewModel
    public let readDraft: (@MainActor () -> VoiceDraftSnapshot?)?
    public let onCommitTranscript: (@MainActor (String, Int) -> Void)?
    public let onInsertLastTranscript: (@MainActor (String) -> Void)?
    public let onOpenSettings: (() -> Void)?

    public init(
        viewModel: VoiceInputViewModel,
        readDraft: (@MainActor () -> VoiceDraftSnapshot?)? = nil,
        onCommitTranscript: (@MainActor (String, Int) -> Void)? = nil,
        onInsertLastTranscript: (@MainActor (String) -> Void)? = nil,
        onOpenSettings: (() -> Void)? = nil
    ) {
        self.viewModel = viewModel
        self.readDraft = readDraft
        self.onCommitTranscript = onCommitTranscript
        self.onInsertLastTranscript = onInsertLastTranscript
        self.onOpenSettings = onOpenSettings
    }

    public var body: some View {
        let presentation = viewModel.presentation

        VStack(alignment: .leading, spacing: 8) {
            switch viewModel.state.phase {
            case .idle:
                idleRow
            case .cancelled:
                cancelledRow
            case .preparing:
                activeStatusRow(label: presentation.statusLabel ?? GoatL10n.sourceText("Preparing", locale: language), isRecording: false)
            case .recording:
                recordingRow(presentation: presentation)
            case .transcribing:
                activeStatusRow(label: presentation.statusLabel ?? GoatL10n.sourceText("Transcribing", locale: language), isRecording: false)
            case .permissionDenied:
                permissionDeniedRow(presentation: presentation)
            case .error:
                errorRow(presentation: presentation)
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .goatCardStyle(palette, radius: GoatTokens.Radius.card)
        .onChange(of: scenePhase) { _, nextPhase in
            if nextPhase == .background {
                Task { await viewModel.handleBackgroundTransition() }
            }
        }
    }

    // MARK: - Phase Rows

    private var idleRow: some View {
        HStack(spacing: 10) {
            if let transcript = viewModel.state.lastTranscript, !transcript.isEmpty {
                VStack(alignment: .leading, spacing: 2) {
                    Text(GoatL10n.sourceText("Transcript ready", locale: language))
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                    Text(transcript)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(2)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .layoutPriority(1)

                if let onInsertLastTranscript {
                    flatTonalActionButton(GoatL10n.sourceText("Insert", locale: language), systemImage: "text.insert") {
                        onInsertLastTranscript(transcript)
                        viewModel.resetToIdle()
                    }
                }
            } else {
                Text(GoatL10n.sourceText(viewModel.isAvailable ? "Dictate into composer" : "Voice dictation unavailable", locale: language))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.leading, 4)
            }

            if viewModel.isAvailable {
                voiceIconButton(
                    symbol: "mic.fill",
                    accessibilityLabel: GoatL10n.sourceText("Start dictation", locale: language),
                    variant: .primary
                ) {
                    startDictation()
                }
            }
        }
    }

    private var cancelledRow: some View {
        HStack(spacing: 10) {
            Text(GoatL10n.sourceText("Dictation cancelled", locale: language))
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.leading, 4)

            if viewModel.isAvailable {
                voiceIconButton(
                    symbol: "mic.fill",
                    accessibilityLabel: GoatL10n.sourceText("Start dictation", locale: language),
                    variant: .primary
                ) {
                    startDictation()
                }
            }

            voiceIconButton(
                symbol: "xmark",
                accessibilityLabel: GoatL10n.sourceText("Dismiss voice status", locale: language),
                variant: .plain
            ) {
                viewModel.dismissError()
            }
        }
    }

    private func recordingRow(presentation: VoiceComposerPresentation) -> some View {
        HStack(spacing: 8) {
            voiceIconButton(
                symbol: "xmark",
                accessibilityLabel: GoatL10n.sourceText("Cancel dictation", locale: language),
                variant: .plain
            ) {
                Task { await viewModel.cancel() }
            }

            VoiceWaveformMeterView(
                levels: viewModel.audioLevels,
                barCount: 28,
                barHeight: 26,
                reduceMotion: reduceMotion
            )
            .frame(maxWidth: .infinity)
            .accessibilityHidden(true)

            VStack(alignment: .trailing, spacing: 1) {
                Text(VoiceComposerPresentation.formatElapsed(viewModel.elapsedSeconds))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foreground.color)
                    .goatTabularDigits()
                    .lineLimit(1)

                if let destination = presentation.destination {
                    Text(destination)
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                }
            }
            .fixedSize(horizontal: true, vertical: false)

            voiceIconButton(
                symbol: "checkmark",
                accessibilityLabel: GoatL10n.sourceText("Finish dictation and insert transcript", locale: language),
                variant: .primary
            ) {
                Task {
                    _ = await viewModel.stopAndTranscribe(
                        readCurrentDraft: readDraft,
                        onCommit: onCommitTranscript
                    )
                }
            }
        }
        .accessibilityElement(children: .contain)
    }

    private func activeStatusRow(label: String, isRecording: Bool) -> some View {
        HStack(spacing: 10) {
            voiceIconButton(
                symbol: "xmark",
                accessibilityLabel: GoatL10n.sourceText("Cancel dictation", locale: language),
                variant: .plain
            ) {
                Task { await viewModel.cancel() }
            }

            HStack(spacing: 8) {
                ProgressView()
                    .tint(palette.primary.color)
                Text(label)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .center)

            voiceIconButton(
                symbol: "checkmark",
                accessibilityLabel: label,
                variant: .subtle,
                isDisabled: !isRecording
            ) {}
        }
    }

    private func permissionDeniedRow(presentation: VoiceComposerPresentation) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "mic.slash")
                .font(.system(size: 16, weight: .medium))
                .foregroundStyle(palette.warning.color)
                .padding(.leading, 4)

            VStack(alignment: .leading, spacing: 2) {
                Text(GoatL10n.sourceText("Microphone access", locale: language))
                    .font(GoatTokens.Typography.pill)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                Text(presentation.statusLabel ?? GoatL10n.sourceText("Enable microphone access in Settings to dictate.", locale: language))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(2)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .layoutPriority(1)

            if presentation.trailingAction == .openSettings {
                flatTonalActionButton(GoatL10n.sourceText("Settings", locale: language)) {
                    openSystemSettings()
                }
            } else {
                flatTonalActionButton(GoatL10n.sourceText("Try Again", locale: language)) {
                    startDictation()
                }
            }

            voiceIconButton(
                symbol: "xmark",
                accessibilityLabel: GoatL10n.sourceText("Dismiss microphone permission alert", locale: language),
                variant: .plain
            ) {
                viewModel.dismissError()
            }
        }
    }

    private func errorRow(presentation: VoiceComposerPresentation) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "exclamationmark.circle")
                .font(.system(size: 16, weight: .medium))
                .foregroundStyle(palette.danger.color)
                .padding(.leading, 4)

            Text(presentation.statusLabel ?? GoatL10n.sourceText("Could not complete voice input.", locale: language))
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.danger.color)
                .lineLimit(2)
                .frame(maxWidth: .infinity, alignment: .leading)
                .layoutPriority(1)

            if viewModel.state.errorAction == .retry {
                flatTonalActionButton(GoatL10n.sourceText("Retry", locale: language)) {
                    startDictation()
                }
            }

            voiceIconButton(
                symbol: "xmark",
                accessibilityLabel: GoatL10n.sourceText("Dismiss voice input error", locale: language),
                variant: .plain
            ) {
                viewModel.dismissError()
            }
        }
    }

    // MARK: - Controls (Zero nested bordered boxes)

    private enum VoiceButtonVariant {
        case plain
        case subtle
        case primary
    }

    private func flatTonalActionButton(
        _ title: String,
        systemImage: String? = nil,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            HStack(spacing: 5) {
                if let systemImage {
                    Image(systemName: systemImage)
                        .font(.system(size: 13, weight: .medium))
                }
                Text(title)
                    .font(GoatTokens.Typography.pill)
                    .lineLimit(1)
            }
            .foregroundStyle(palette.foreground.color)
            .padding(.horizontal, 12)
            .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
            .background(palette.groupedCard.color)
            .clipShape(Capsule())
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .fixedSize()
    }

    private func voiceIconButton(
        symbol: String,
        accessibilityLabel: String,
        variant: VoiceButtonVariant,
        isDisabled: Bool = false,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            ZStack {
                switch variant {
                case .plain:
                    Color.clear
                case .subtle:
                    Circle()
                        .fill(palette.groupedCard.color)
                        .frame(width: 34, height: 34)
                case .primary:
                    Circle()
                        .fill(palette.primary.color)
                        .frame(width: 34, height: 34)
                }

                Image(systemName: symbol)
                    .font(.system(size: variant == .primary ? 15 : 17, weight: variant == .primary ? .semibold : .medium))
                    .foregroundStyle(variant == .primary ? palette.primaryForeground.color : palette.icon.color)
            }
            .goatMinTouchTarget()
            .opacity(isDisabled ? 0.38 : 1.0)
        }
        .buttonStyle(.plain)
        .disabled(isDisabled)
        .fixedSize()
        .accessibilityLabel(accessibilityLabel)
    }

    private func startDictation() {
        Task {
            await viewModel.start(
                readDraft: readDraft,
                onCommit: onCommitTranscript
            )
        }
    }

    private func openSystemSettings() {
        viewModel.dismissError()
        if let onOpenSettings {
            onOpenSettings()
            return
        }
        #if canImport(UIKit)
        if let url = URL(string: UIApplication.openSettingsURLString) {
            UIApplication.shared.open(url)
        }
        #endif
    }
}

/// Pure monochrome acoustic waveform bars matching RN `VoiceWaveform` (`2.5pt` capsules, `2pt..height`).
public struct VoiceWaveformMeterView: View {
    @Environment(\.goatPalette) private var palette
    public let levels: [Double]
    public let barCount: Int
    public let barHeight: CGFloat
    public let reduceMotion: Bool

    public init(
        levels: [Double],
        barCount: Int = 28,
        barHeight: CGFloat = 26,
        reduceMotion: Bool = false
    ) {
        self.levels = levels
        self.barCount = max(1, barCount)
        self.barHeight = max(8, barHeight)
        self.reduceMotion = reduceMotion
    }

    public var body: some View {
        let slice = trailingSamples
        HStack(alignment: .center, spacing: 3) {
            ForEach(Array(slice.enumerated()), id: \.offset) { _, level in
                let clamped = level.isFinite ? min(1.0, max(0.0, level)) : 0.0
                let height = 2.0 + clamped * (barHeight - 2.0)
                Capsule(style: .continuous)
                    .fill(palette.foreground.color.opacity(0.22 + clamped * 0.78))
                    .frame(width: 2.5, height: height)
                    .animation(reduceMotion ? nil : .easeOut(duration: 0.1), value: clamped)
            }
        }
        .frame(height: barHeight, alignment: .center)
    }

    private var trailingSamples: [Double] {
        if levels.count >= barCount {
            return Array(levels.suffix(barCount))
        }
        return Array(repeating: 0.0, count: barCount - levels.count) + levels
    }
}
