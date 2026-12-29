import SwiftUI

#if canImport(UIKit)
import UIKit
#endif

/// Sculpted Velvet Acoustic Live Orb (`DESIGN.md` §10.2 / `docs/MOTION.md` §3).
///
/// Monochrome obsidian (Light) / porcelain (Dark) velvet sphere with state-specific acoustic
/// geometry and full stillness under `accessibilityReduceMotion`. Never relies on color alone.
public struct LiveVoiceVelvetOrbView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    public let phase: LiveVoiceV2SessionPhase
    public let audioLevel: Double
    public let isMuted: Bool
    public let reduceMotion: Bool
    public let diameter: CGFloat

    public init(
        phase: LiveVoiceV2SessionPhase,
        audioLevel: Double,
        isMuted: Bool,
        reduceMotion: Bool,
        diameter: CGFloat = 104
    ) {
        self.phase = phase
        self.audioLevel = min(1.0, max(0.0, audioLevel.isFinite ? audioLevel : 0))
        self.isMuted = isMuted
        self.reduceMotion = reduceMotion
        self.diameter = max(48, diameter)
    }

    public var body: some View {
        let clampedLevel = reduceMotion ? 0 : audioLevel
        let rippleScale: CGFloat = (phase == .listening && !isMuted) ? (1.0 + CGFloat(clampedLevel) * 0.24) : 1.0

        ZStack {
            // Soft concentric outward acoustic ripple when actively listening.
            if phase == .listening && !isMuted {
                Circle()
                    .stroke(palette.foreground.color.opacity(0.16), lineWidth: 1.5)
                    .frame(width: diameter * 1.18, height: diameter * 1.18)
                    .scaleEffect(rippleScale)
                    .animation(reduceMotion ? nil : .easeOut(duration: 0.14), value: clampedLevel)
            }

            // Inner-rim orbital cue for transient connecting / thinking / reconnecting states.
            if phase == .connecting || phase == .thinking || phase == .reconnecting {
                Circle()
                    .trim(from: 0.08, to: 0.68)
                    .stroke(palette.foregroundMuted.color, style: StrokeStyle(lineWidth: 2, lineCap: .round))
                    .frame(width: diameter + 10, height: diameter + 10)
            }

            // Sculpted Velvet Sphere (neutral monochrome obsidian / porcelain).
            Circle()
                .fill(sphereFillColor)
                .frame(width: diameter, height: diameter)
                .overlay(
                    Circle()
                        .stroke(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                )

            // Inner acoustic glyph / harmonic bars so every state is readable in grayscale.
            orbInnerSymbol
        }
        .frame(width: diameter + 28, height: diameter + 28)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(orbAccessibilityLabel)
    }

    private var sphereFillColor: Color {
        if phase == .error {
            return palette.danger.color
        }
        if isMuted {
            return palette.groupedCard.color
        }
        return palette.primary.color
    }

    private var symbolForegroundColor: Color {
        if phase == .error {
            return palette.primaryForeground.color
        }
        if isMuted {
            return palette.foreground.color
        }
        return palette.primaryForeground.color
    }

    @ViewBuilder
    private var orbInnerSymbol: some View {
        if phase == .error {
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.system(size: diameter * 0.30, weight: .semibold))
                .foregroundStyle(symbolForegroundColor)
        } else if isMuted {
            Image(systemName: "mic.slash.fill")
                .font(.system(size: diameter * 0.30, weight: .semibold))
                .foregroundStyle(symbolForegroundColor)
        } else if phase == .speaking {
            HStack(spacing: 4) {
                ForEach(0..<5, id: \.self) { index in
                    let weights: [Double] = [0.35, 0.72, 1.0, 0.72, 0.35]
                    let dynamic = reduceMotion ? 0.55 : max(0.28, weights[index] * (0.45 + audioLevel * 0.55))
                    Capsule()
                        .fill(symbolForegroundColor)
                        .frame(width: 4, height: diameter * 0.36 * dynamic)
                }
            }
            .animation(reduceMotion ? nil : .easeInOut(duration: 0.14), value: audioLevel)
        } else if phase == .connecting || phase == .thinking || phase == .reconnecting {
            Image(systemName: "ellipsis")
                .font(.system(size: diameter * 0.30, weight: .semibold))
                .foregroundStyle(symbolForegroundColor)
        } else {
            Image(systemName: "waveform")
                .font(.system(size: diameter * 0.30, weight: .semibold))
                .foregroundStyle(symbolForegroundColor)
        }
    }

    private var orbAccessibilityLabel: String {
        if isMuted && phase.isActiveSession {
            return LiveVoiceL10n(locale).orb("Muted")
        }
        return LiveVoiceL10n(locale).orb(phase.displayLabel)
    }
}

/// Full-duplex Live Voice v2 overlay (`DESIGN.md` Recessed Precision: `PHIL-01..07`, `INV-01..10`).
///
/// Layout hierarchy:
/// - Opaque `palette.screen` floor (`INV-06`, zero default blur) with top header, central Velvet
///   Orb + live waveform + scrollable transcript captions, and one raised `24pt` bottom thumb-zone
///   dock (`PHIL-01`, `PHIL-07`) with invariant control silhouette (`PHIL-04`).
/// - `.onChange(of: scenePhase)` closes the microphone in the background and keeps the call.
public struct LiveVoiceV2OverlayView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.scenePhase) private var scenePhase

    @Bindable public var controller: LiveVoiceV2SessionController
    @Bindable public var byokViewModel: LiveVoiceByokViewModel
    public let target: LiveVoiceV2Target
    public let computerName: String?
    public let handlesBackgroundTransitions: Bool
    public let onMinimize: (() -> Void)?
    public let onDismiss: () -> Void
    /// End, when the presenter keeps a summary. Nil ends the call here and dismisses.
    public let onEnd: (() -> Void)?
    public let onOpenSystemSettings: (() -> Void)?
    /// Opens a work card's thread and keeps the call. Nil hides the button.
    public let onOpenThread: ((String) -> Void)?
    private let onAskAgain: (() -> Void)?

    @State private var showByokSettings = false
    @State private var transcriptFollow = LiveVoiceTranscriptFollow()

    public init(
        controller: LiveVoiceV2SessionController,
        byokViewModel: LiveVoiceByokViewModel,
        target: LiveVoiceV2Target,
        computerName: String? = nil,
        handlesBackgroundTransitions: Bool = true,
        onMinimize: (() -> Void)? = nil,
        onDismiss: @escaping () -> Void,
        onEnd: (() -> Void)? = nil,
        onOpenSystemSettings: (() -> Void)? = nil,
        onOpenThread: ((String) -> Void)? = nil,
        onAskAgain: (() -> Void)? = nil
    ) {
        self.controller = controller
        self.byokViewModel = byokViewModel
        self.target = target
        self.computerName = computerName
        self.handlesBackgroundTransitions = handlesBackgroundTransitions
        self.onMinimize = onMinimize
        self.onDismiss = onDismiss
        self.onEnd = onEnd
        self.onOpenSystemSettings = onOpenSystemSettings
        self.onOpenThread = onOpenThread
        self.onAskAgain = onAskAgain
    }

    /// A provider that was set up since the notice has not been named yet, so the notice comes first.
    private func tryAgain() {
        if let onAskAgain { return onAskAgain() }
        Task { await controller.retryLastSession(fallbackTarget: target) }
    }

    private var t: LiveVoiceL10n { LiveVoiceL10n(locale) }

    /// Kept with the call, so minimizing does not lose what was typed.
    private var typedReply: LiveVoiceTypedReply { controller.typedReply }

    private func followTranscript(_ proxy: ScrollViewProxy) {
        guard transcriptFollow.follows, let lastID = controller.transcriptSegments.last?.id else { return }
        proxy.scrollTo(lastID, anchor: .bottom)
    }

    public var body: some View {
        VStack(spacing: 0) {
            headerBar
            Divider().overlay(palette.hairlineColor)

            ScrollViewReader { proxy in
                ScrollView {
                    VStack(spacing: 18) {
                        orbStatusSection
                        if controller.phase == .error, let cause = controller.errorCause {
                            errorRecoveryCard(cause: cause)
                        }
                        if !controller.workItems.isEmpty {
                            workCardsSection
                        }
                        transcriptSection
                    }
                    .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                    .padding(.vertical, 20)
                }
                .onScrollGeometryChange(for: Bool.self) { @Sendable geometry in
                    LiveVoiceTranscriptFollow.isAtBottom(contentHeight: geometry.contentSize.height, visibleMaxY: geometry.visibleRect.maxY)
                } action: { _, atBottom in
                    transcriptFollow.observe(atBottom: atBottom)
                }
                .onScrollPhaseChange { _, phase in
                    transcriptFollow.userScrollChanged(isScrolling: phase == .interacting || phase == .decelerating)
                }
                // A new line, a line that grows, or one put in before it: someone who scrolled up to reread keeps their place.
                .onChange(of: controller.transcriptSegments.last) { _, _ in followTranscript(proxy) }
                .onChange(of: controller.transcriptSegments.count) { _, _ in followTranscript(proxy) }
            }

            bottomControlDock
        }
        .background(palette.screen.color.ignoresSafeArea())
        .sheet(isPresented: $showByokSettings) {
            NavigationStack {
                LiveVoiceByokSettingsView(viewModel: byokViewModel)
                    .toolbar {
                        ToolbarItem(placement: .confirmationAction) {
                            Button(t("Done")) { showByokSettings = false }
                                .font(GoatTokens.Typography.pill)
                        }
                    }
            }
        }
        .onChange(of: scenePhase) { _, nextPhase in
            guard handlesBackgroundTransitions else { return }
            if nextPhase == .active { Task { await controller.handleForegroundTransition() } }
            guard nextPhase == .background else { return }
            Task {
                byokViewModel.clearAllDraftSecrets()
                await controller.handleBackgroundTransition()
            }
        }
    }

    // MARK: - Header

    /// What the header's × does. During a call it folds the call into its pill, as Minimize does, so only the dock's
    /// labelled End hangs up. Without a call, or where nothing can hold a minimized call, it closes.
    enum HeaderClose: Equatable { case minimize, close }

    static func headerClose(isActiveSession: Bool, canMinimize: Bool) -> HeaderClose {
        isActiveSession && canMinimize ? .minimize : .close
    }

    private var headerBar: some View {
        let close = Self.headerClose(isActiveSession: controller.phase.isActiveSession, canMinimize: onMinimize != nil)
        return HStack(spacing: 12) {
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
            .frame(maxWidth: .infinity, alignment: .leading)

            Button {
                showByokSettings = true
            } label: {
                Image(systemName: "slider.horizontal.3")
                    .font(.system(size: GoatTokens.Layout.headerIconSize, weight: .medium))
                    .foregroundStyle(palette.icon.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel(t("Live Voice provider settings"))

            Button {
                if close == .minimize, let onMinimize { onMinimize() } else { end() }
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: GoatTokens.Layout.headerIconSize, weight: .medium))
                    .foregroundStyle(palette.icon.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel(t(close == .minimize ? "Minimize Live Voice" : "Close Live Voice"))
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .frame(minHeight: GoatTokens.Layout.workspaceHeaderHeight)
    }

    // MARK: - Velvet Orb & Live Waveform

    private var orbStatusSection: some View {
        VStack(spacing: 12) {
            LiveVoiceVelvetOrbView(
                phase: controller.phase,
                audioLevel: controller.audioLevel,
                isMuted: controller.isMuted,
                reduceMotion: reduceMotion
            )
            // The orb and the words below it say the same.
            .accessibilityLabel(LiveVoiceL10n(locale).orb(controller.phase == .error ? statusHeadline : orbState))

            HStack(spacing: 8) {
                Text(t(statusHeadline))
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(controller.phase == .error ? palette.danger.color : palette.foreground.color)

                if controller.phase.isActiveSession {
                    Text(VoiceComposerPresentation.formatElapsed(controller.elapsedSeconds))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }
            }

            if controller.phase.isActiveSession {
                HStack(spacing: 8) {
                    VoiceWaveformMeterView(
                        levels: controller.audioLevels,
                        barCount: 24,
                        barHeight: 22,
                        reduceMotion: reduceMotion
                    )
                    .frame(maxWidth: 240)
                    .opacity(controller.phase == .listening || controller.phase == .speaking ? 1 : 0)
                    .accessibilityHidden(true)
                    silenceRepliesButton
                }
                if controller.isReplySilenced {
                    Text(t("Replies silenced"))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 8)
    }

    /// The call goes on in words only (Android LiveVoiceCallControls.kt).
    private var silenceRepliesButton: some View {
        Button {
            Task { await controller.toggleReplySilence() }
        } label: {
            Image(systemName: controller.isReplySilenced ? "speaker.slash.fill" : "speaker.wave.2.fill")
                .font(.system(size: 18, weight: .medium))
                .foregroundStyle((controller.isReplySilenced ? palette.foregroundMuted : palette.foreground).color)
                .goatMinTouchTarget()
        }
        .buttonStyle(.plain)
        .accessibilityLabel(t(controller.isReplySilenced ? "Speak replies" : "Silence replies"))
    }

    private var orbState: String { controller.isMuted && controller.phase.isActiveSession ? "Muted" : controller.phase.displayLabel }

    private var statusHeadline: String {
        // This call never started, so nothing was interrupted.
        if controller.phase == .error, controller.errorCause == .connectionUnsupported { return LiveVoiceL10n.cannotCallYet }
        if controller.pendingApprovalCount > 0 && controller.phase.isActiveSession {
            return "Waiting for your OK"
        }
        if controller.isMuted && controller.phase.isActiveSession {
            return "Muted"
        }
        return controller.phase.displayLabel
    }

    // MARK: - Error Recovery (`UX-STATE-01`)

    private func errorRecoveryCard(cause: LiveVoiceErrorCause) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(t(cause.userMessage))
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foreground.color)
                .fixedSize(horizontal: false, vertical: true)

            HStack(spacing: 10) {
                switch cause.recoveryAction {
                case .retry, .reconnect:
                    Button(t(cause.recoveryAction == .reconnect ? "Reconnect" : "Try Again")) { tryAgain() }
                    .font(GoatTokens.Typography.pill)
                    .foregroundStyle(palette.primaryForeground.color)
                    .padding(.horizontal, 16)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.primary.color)
                    .clipShape(Capsule())
                    .buttonStyle(.plain)

                case .openSettings:
                    Button(t("Open Settings")) {
                        openSystemSettings()
                    }
                    .font(GoatTokens.Typography.pill)
                    .foregroundStyle(palette.primaryForeground.color)
                    .padding(.horizontal, 16)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.primary.color)
                    .clipShape(Capsule())
                    .buttonStyle(.plain)

                case .configureProvider:
                    Button(t("Configure Providers")) {
                        showByokSettings = true
                    }
                    .font(GoatTokens.Typography.pill)
                    .foregroundStyle(palette.primaryForeground.color)
                    .padding(.horizontal, 16)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.primary.color)
                    .clipShape(Capsule())
                    .buttonStyle(.plain)

                    // The computer is asked again, so a key added a moment ago counts.
                    Button(t("Try Again")) { tryAgain() }
                    .font(GoatTokens.Typography.pill)
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 16)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.recessedTray.color)
                    .clipShape(Capsule())
                    .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                    .buttonStyle(.plain)

                case .close:
                    Button(t("Close")) {
                        onDismiss()
                    }
                    .font(GoatTokens.Typography.pill)
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 16)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.groupedCard.color)
                    .clipShape(Capsule())
                    .buttonStyle(.plain)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette, radius: GoatTokens.Radius.card)
    }

    // MARK: - Live Work & Approval Cards

    private var workCardsSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(controller.workItems) { work in
                LiveVoiceV2WorkCardView(
                    work: work,
                    canType: controller.canType,
                    onOpenThread: onOpenThread,
                    onType: { typedReply.open(subject: work.title) },
                    onDecide: { requestID, approve in
                        Task { await controller.decideWork(requestID: requestID, approve: approve) }
                    }
                )
                if work.state == .needsConfirmation, let id = work.requestID, controller.unsentDecisionIDs.contains(id) {
                    LiveVoiceUnsentDecisionNote()
                }
            }
        }
    }

    // MARK: - Transcript Captions

    private var transcriptSection: some View {
        LiveVoiceTranscriptView(
            segments: controller.transcriptSegments,
            emptyText: controller.phase.isActiveSession
                ? "Speak naturally — live captions appear here." : "Start a live voice session to speak with your host."
        )
    }

    // MARK: - Thumb-Zone Bottom Control Dock (`PHIL-01`, `PHIL-04`, `PHIL-07`)

    private var bottomControlDock: some View {
        VStack(spacing: 12) {
            if typedReply.isOpen, controller.phase.isActiveSession {
                LiveVoiceTypedReplyField(reply: typedReply, canType: controller.canType) {
                    Task { await typedReply.send(with: controller) }
                }
            }
            dockButtons
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.pairingCard, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.pairingCard, style: .continuous)
                .stroke(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.bottom, 12)
    }

    private var dockButtons: some View {
        HStack(spacing: 4) {
            dockButton(
                symbol: controller.isMuted ? "mic.slash.fill" : "mic.fill",
                label: controller.isMuted ? "Unmute" : "Mute",
                isPrimary: controller.isMuted,
                isDestructive: false,
                isDisabled: !controller.phase.isActiveSession
            ) {
                Task { await controller.toggleMute() }
            }

            dockButton(
                symbol: controller.isSpeakerEnabled ? "speaker.wave.2.fill" : "ear",
                label: controller.isSpeakerEnabled ? "Speaker" : "Earpiece",
                accessibilityLabel: controller.isSpeakerEnabled ? "Speaker on, switch to earpiece" : "Earpiece on, switch to speaker",
                isPrimary: false,
                isDestructive: false,
                isDisabled: !controller.phase.isActiveSession
            ) {
                Task { await controller.toggleSpeaker() }
            }

            dockButton(
                symbol: "hand.raised.fill",
                label: "Stop",
                accessibilityLabel: "Stop speaking",
                isPrimary: controller.canBargeIn,
                isDestructive: false,
                isDisabled: !controller.canBargeIn
            ) {
                Task { await controller.bargeIn(reason: "user_barge_in") }
            }

            dockButton(
                symbol: "keyboard",
                label: "Type",
                accessibilityLabel: "Type a message",
                isPrimary: false,
                isDestructive: false,
                isDisabled: !controller.canType
            ) {
                if typedReply.isOpen { typedReply.close() } else { typedReply.open() }
            }

            dockButton(
                symbol: "phone.down.fill",
                label: "End",
                accessibilityLabel: "End call",
                isPrimary: false,
                isDestructive: true,
                isDisabled: false
            ) {
                end()
            }
        }
    }

    private func dockButton(
        symbol: String,
        label: String,
        accessibilityLabel: String? = nil,
        isPrimary: Bool,
        isDestructive: Bool,
        isDisabled: Bool,
        action: @escaping () -> Void
    ) -> some View {
        let style = ComposerCapsuleStyle.resolved(for: palette)
        let fill: Color = {
            if isDisabled {
                return style.sendDisabledBackground.color
            }
            if isDestructive {
                return palette.danger.color
            }
            return isPrimary ? palette.primary.color : palette.groupedCard.color
        }()
        let ink: Color = {
            if isDisabled {
                return style.sendDisabledForeground.color
            }
            return (isDestructive || isPrimary)
                ? palette.primaryForeground.color
                : palette.foreground.color
        }()

        return Button(action: action) {
            VStack(spacing: 4) {
                Image(systemName: symbol)
                    .font(.system(size: 18, weight: .semibold))
                    .foregroundStyle(ink)
                    .frame(width: 48, height: 48)
                    .background(fill)
                    .clipShape(Circle())

                Text(t(label))
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
        }
        .buttonStyle(OpaqueComposerActionButtonStyle())
        .disabled(isDisabled)
        .accessibilityLabel(t(accessibilityLabel ?? label))
    }

    private func end() {
        if let onEnd { return onEnd() }
        Task {
            await controller.endSession(reason: "user_end")
            onDismiss()
        }
    }

    private func openSystemSettings() {
        if let onOpenSystemSettings {
            onOpenSystemSettings()
            return
        }
        #if canImport(UIKit)
        if let url = URL(string: UIApplication.openSettingsURLString) {
            UIApplication.shared.open(url)
        }
        #endif
    }
}
