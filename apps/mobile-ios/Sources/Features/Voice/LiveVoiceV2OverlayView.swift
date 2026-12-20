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
            return "Live Voice muted"
        }
        return "Live Voice \(phase.displayLabel.lowercased())"
    }
}

/// Full-duplex Live Voice v2 overlay (`DESIGN.md` Recessed Precision: `PHIL-01..07`, `INV-01..10`).
///
/// Layout hierarchy:
/// - Opaque `palette.screen` floor (`INV-06`, zero default blur) with top header, central Velvet
///   Orb + live waveform + scrollable transcript captions, and one raised `24pt` bottom thumb-zone
///   dock (`PHIL-01`, `PHIL-07`) with invariant control silhouette (`PHIL-04`).
/// - Automatic `.onChange(of: scenePhase)` triggers clean audio teardown on background transitions.
public struct LiveVoiceV2OverlayView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.scenePhase) private var scenePhase

    @Bindable public var controller: LiveVoiceV2SessionController
    @Bindable public var byokViewModel: LiveVoiceByokViewModel
    public let target: LiveVoiceV2Target
    public let computerName: String?
    public let onDismiss: () -> Void
    public let onOpenSystemSettings: (() -> Void)?

    @State private var showByokSettings = false

    public init(
        controller: LiveVoiceV2SessionController,
        byokViewModel: LiveVoiceByokViewModel,
        target: LiveVoiceV2Target,
        computerName: String? = nil,
        onDismiss: @escaping () -> Void,
        onOpenSystemSettings: (() -> Void)? = nil
    ) {
        self.controller = controller
        self.byokViewModel = byokViewModel
        self.target = target
        self.computerName = computerName
        self.onDismiss = onDismiss
        self.onOpenSystemSettings = onOpenSystemSettings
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
                .onChange(of: controller.transcriptSegments.last?.text) { _, _ in
                    if let lastID = controller.transcriptSegments.last?.id {
                        proxy.scrollTo(lastID, anchor: .bottom)
                    }
                }
            }

            bottomControlDock
        }
        .background(palette.screen.color.ignoresSafeArea())
        .sheet(isPresented: $showByokSettings) {
            NavigationStack {
                LiveVoiceByokSettingsView(viewModel: byokViewModel)
                    .toolbar {
                        ToolbarItem(placement: .confirmationAction) {
                            Button("Done") { showByokSettings = false }
                                .font(GoatTokens.Typography.pill)
                        }
                    }
            }
        }
        .onChange(of: scenePhase) { _, nextPhase in
            if nextPhase == .background {
                Task {
                    byokViewModel.clearAllDraftSecrets()
                    await controller.handleBackgroundTransition()
                }
            }
        }
    }

    // MARK: - Header

    private var headerBar: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(target.title)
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
            .accessibilityLabel("Live Voice provider settings")

            Button {
                Task {
                    await controller.endSession(reason: "user_end")
                    onDismiss()
                }
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: GoatTokens.Layout.headerIconSize, weight: .medium))
                    .foregroundStyle(palette.icon.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Close Live Voice")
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

            HStack(spacing: 8) {
                Text(statusHeadline)
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(controller.phase == .error ? palette.danger.color : palette.foreground.color)

                if controller.phase.isActiveSession {
                    Text(VoiceComposerPresentation.formatElapsed(controller.elapsedSeconds))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }
            }

            if controller.phase == .listening || controller.phase == .speaking {
                VoiceWaveformMeterView(
                    levels: controller.audioLevels,
                    barCount: 24,
                    barHeight: 22,
                    reduceMotion: reduceMotion
                )
                .frame(maxWidth: 240)
                .accessibilityHidden(true)
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 8)
    }

    private var statusHeadline: String {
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
            Text(cause.userMessage)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foreground.color)
                .fixedSize(horizontal: false, vertical: true)

            HStack(spacing: 10) {
                switch cause.recoveryAction {
                case .retry, .reconnect:
                    Button(cause.recoveryAction == .reconnect ? "Reconnect" : "Try Again") {
                        Task {
                            await controller.startSession(
                                target: target,
                                offer: .localStt(format: .pcm16, sampleRateHz: 16_000)
                            )
                        }
                    }
                    .font(GoatTokens.Typography.pill)
                    .foregroundStyle(palette.primaryForeground.color)
                    .padding(.horizontal, 16)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.primary.color)
                    .clipShape(Capsule())
                    .buttonStyle(.plain)

                case .openSettings:
                    Button("Open Settings") {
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
                    Button("Configure Providers") {
                        showByokSettings = true
                    }
                    .font(GoatTokens.Typography.pill)
                    .foregroundStyle(palette.primaryForeground.color)
                    .padding(.horizontal, 16)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.primary.color)
                    .clipShape(Capsule())
                    .buttonStyle(.plain)

                case .close:
                    Button("Close") {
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
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 8) {
                        if work.state == .needsConfirmation {
                            Circle()
                                .fill(palette.attention.color)
                                .frame(width: GoatTokens.Layout.attentionDotSize, height: GoatTokens.Layout.attentionDotSize)
                        }
                        Text(work.title)
                            .font(GoatTokens.Typography.rowTitle)
                            .foregroundStyle(palette.foreground.color)
                    }

                    if let summary = work.summary, !summary.isEmpty {
                        Text(summary)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }

                    if work.state == .needsConfirmation, let requestID = work.requestID {
                        HStack(spacing: 10) {
                            Button("Approve") {
                                Task { await controller.decideWork(requestID: requestID, approve: true) }
                            }
                            .font(GoatTokens.Typography.pill)
                            .foregroundStyle(palette.primaryForeground.color)
                            .padding(.horizontal, 16)
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                            .background(palette.primary.color)
                            .clipShape(Capsule())
                            .buttonStyle(.plain)

                            Button("Decline") {
                                Task { await controller.decideWork(requestID: requestID, approve: false) }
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
        }
    }

    // MARK: - Transcript Captions

    private var transcriptSection: some View {
        VStack(alignment: .leading, spacing: 12) {
            if controller.transcriptSegments.isEmpty {
                Text(controller.phase.isActiveSession ? "Speak naturally — live captions appear here." : "Start a live voice session to speak with your host.")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity, alignment: .center)
                    .padding(.vertical, 12)
            } else {
                ForEach(controller.transcriptSegments) { segment in
                    VStack(alignment: .leading, spacing: 4) {
                        HStack(spacing: 6) {
                            Text(segment.role == .user ? "You" : "Assistant")
                                .font(GoatTokens.Typography.badge)
                                .foregroundStyle(palette.foregroundMuted.color)

                            if segment.isInterrupted {
                                Text("Stopped")
                                    .font(GoatTokens.Typography.badge)
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                        }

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

    // MARK: - Thumb-Zone Bottom Control Dock (`PHIL-01`, `PHIL-04`, `PHIL-07`)

    private var bottomControlDock: some View {
        HStack(spacing: 12) {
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
                symbol: controller.isSpeakerEnabled ? "speaker.wave.2.fill" : "speaker.slash.fill",
                label: controller.isSpeakerEnabled ? "Speaker on" : "Speaker off",
                isPrimary: false,
                isDestructive: false,
                isDisabled: !controller.phase.isActiveSession
            ) {
                Task { await controller.toggleSpeaker() }
            }

            dockButton(
                symbol: "hand.raised.fill",
                label: "Stop speaking",
                isPrimary: false,
                isDestructive: false,
                isDisabled: !controller.canBargeIn
            ) {
                Task { await controller.bargeIn(reason: "user_barge_in") }
            }

            dockButton(
                symbol: "phone.down.fill",
                label: "End call",
                isPrimary: false,
                isDestructive: true,
                isDisabled: false
            ) {
                Task {
                    await controller.endSession(reason: "user_end")
                    onDismiss()
                }
            }
        }
        .padding(.horizontal, 16)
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

    private func dockButton(
        symbol: String,
        label: String,
        isPrimary: Bool,
        isDestructive: Bool,
        isDisabled: Bool,
        action: @escaping () -> Void
    ) -> some View {
        let fill: Color = isDestructive
            ? palette.danger.color
            : (isPrimary ? palette.primary.color : palette.groupedCard.color)
        let ink: Color = (isDestructive || isPrimary)
            ? palette.primaryForeground.color
            : palette.foreground.color

        return Button(action: action) {
            VStack(spacing: 4) {
                Image(systemName: symbol)
                    .font(.system(size: 18, weight: .semibold))
                    .foregroundStyle(ink)
                    .frame(width: 48, height: 48)
                    .background(fill)
                    .clipShape(Circle())

                Text(label)
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
            .opacity(isDisabled ? 0.38 : 1.0)
        }
        .buttonStyle(.plain)
        .disabled(isDisabled)
        .accessibilityLabel(label)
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

/// Recessed Precision BYOK Live Voice provider & key management UI (`#6862` parity).
public struct LiveVoiceByokSettingsView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: LiveVoiceByokViewModel

    public init(viewModel: LiveVoiceByokViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                if let error = viewModel.loadErrorMessage {
                    Text(error)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.danger.color)
                        .padding(GoatTokens.Layout.cardPadding)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .goatCardStyle(palette, radius: GoatTokens.Radius.card)
                }

                hearingSection
                speakingSection
                providersSection
            }
            .padding(GoatTokens.Layout.screenHorizontalPadding)
        }
        .background(palette.screen.color.ignoresSafeArea())
        .navigationTitle("Live Voice Providers")
        .task {
            await viewModel.load()
        }
        .onDisappear {
            viewModel.clearAllDraftSecrets()
        }
    }

    private var hearingSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Hearing (Speech-to-Text)")
                .font(GoatTokens.Typography.sectionTitle)
                .foregroundStyle(palette.foreground.color)

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(LiveVoiceHearingProvider.allCases) { option in
                        let selected = viewModel.settings.hearingProvider == option
                        let ready = viewModel.isHearingProviderReady(option)
                        choiceChip(label: option.displayName, selected: selected, disabled: viewModel.isBusy || !ready) {
                            Task { await viewModel.selectHearingProvider(option) }
                        }
                    }
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette, radius: GoatTokens.Radius.card)
    }

    private var speakingSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Speaking (Text-to-Speech)")
                .font(GoatTokens.Typography.sectionTitle)
                .foregroundStyle(palette.foreground.color)

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(LiveVoiceSpeakingProvider.allCases) { option in
                        let selected = viewModel.settings.speakingProvider == option
                        let ready = viewModel.isSpeakingProviderReady(option)
                        choiceChip(label: option.displayName, selected: selected, disabled: viewModel.isBusy || !ready) {
                            Task { await viewModel.selectSpeakingProvider(option) }
                        }
                    }
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette, radius: GoatTokens.Radius.card)
    }

    private var providersSection: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Provider API Keys (Host Vault Only)")
                .font(GoatTokens.Typography.sectionTitle)
                .foregroundStyle(palette.foreground.color)

            Text("Keys are sent write-only over encrypted Pen 2 transport to your computer's secrets vault and are never stored on this device.")
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)

            ForEach(viewModel.providers) { entry in
                providerCard(entry)
            }
        }
    }

    private func providerCard(_ entry: LiveVoiceProviderStatus) -> some View {
        let isEditing = viewModel.isEditingKey(for: entry.provider)
        let voices = viewModel.voices(for: entry)
        let activeVoice = viewModel.selectedVoiceID(for: entry)

        return VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(entry.label)
                        .font(GoatTokens.Typography.rowTitle)
                        .foregroundStyle(palette.foreground.color)
                    Text(entry.keySource.statusDescription)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .frame(maxWidth: .infinity, alignment: .leading)

                if !isEditing {
                    Button(entry.hasStoredKey ? "Replace key" : "Add key") {
                        viewModel.beginEditingKey(for: entry.provider)
                    }
                    .font(GoatTokens.Typography.pill)
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 12)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.groupedCard.color)
                    .clipShape(Capsule())
                    .buttonStyle(.plain)
                    .disabled(viewModel.isBusy)

                    if entry.hasStoredKey {
                        Button("Remove") {
                            Task { await viewModel.removeKey(for: entry.provider) }
                        }
                        .font(GoatTokens.Typography.pill)
                        .foregroundStyle(palette.danger.color)
                        .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                        .buttonStyle(.plain)
                        .disabled(viewModel.isBusy)
                    }
                }
            }

            if isEditing {
                let draftBinding = Binding<String>(
                    get: { viewModel.draftKey(for: entry.provider) },
                    set: { viewModel.updateDraftKey($0, for: entry.provider) }
                )
                SecureField("Enter API key", text: draftBinding)
                    .textContentType(.password)
                    .autocorrectionDisabled()
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 12)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.screen.color)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .stroke(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                    )
                    .accessibilityLabel("\(entry.label) API key")

                HStack(spacing: 10) {
                    Button("Save key") {
                        Task { _ = await viewModel.saveKey(for: entry.provider) }
                    }
                    .font(GoatTokens.Typography.pill)
                    .foregroundStyle(palette.primaryForeground.color)
                    .padding(.horizontal, 16)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.primary.color)
                    .clipShape(Capsule())
                    .buttonStyle(.plain)
                    .disabled(viewModel.isBusy)

                    Button("Cancel") {
                        viewModel.cancelEditingKey(for: entry.provider)
                    }
                    .font(GoatTokens.Typography.pill)
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 16)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.groupedCard.color)
                    .clipShape(Capsule())
                    .buttonStyle(.plain)
                    .disabled(viewModel.isBusy)
                }
            }

            if let rowError = viewModel.errorMessage(for: entry.provider) {
                Text(rowError)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.danger.color)
            }

            if !voices.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    HStack {
                        Text("Voice")
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.foregroundMuted.color)
                        Spacer()
                        if entry.provider == .elevenlabs && entry.ready {
                            Button("Load voices") {
                                Task { await viewModel.refreshVoices(for: .elevenlabs) }
                            }
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.focus.color)
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                            .buttonStyle(.plain)
                            .disabled(viewModel.isBusy)
                        }
                    }

                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(voices) { voice in
                                choiceChip(
                                    label: voice.name,
                                    selected: voice.id == activeVoice,
                                    disabled: viewModel.isBusy
                                ) {
                                    Task { await viewModel.selectVoice(provider: entry.provider, voiceID: voice.id) }
                                }
                            }
                        }
                    }
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette, radius: GoatTokens.Radius.card)
    }

    private func choiceChip(
        label: String,
        selected: Bool,
        disabled: Bool,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Text(label)
                .font(GoatTokens.Typography.pill)
                .foregroundStyle(selected ? palette.primaryForeground.color : palette.foreground.color)
                .padding(.horizontal, 14)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(selected ? palette.primary.color : palette.groupedCard.color)
                .clipShape(Capsule())
                .opacity(disabled && !selected ? 0.45 : 1.0)
        }
        .buttonStyle(.plain)
        .disabled(disabled)
        .accessibilityAddTraits(selected ? [.isSelected] : [])
    }
}
