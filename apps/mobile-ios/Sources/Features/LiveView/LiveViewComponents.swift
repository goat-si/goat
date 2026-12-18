import SwiftUI

/// Fail-closed privacy curtain covering the entire viewport surface whenever the stream is not verified clear.
public struct LiveViewPrivacyCurtainOverlay: View {
    @Environment(\.goatPalette) private var palette
    public let reason: PrivacyCurtainReason

    public init(reason: PrivacyCurtainReason) {
        self.reason = reason
    }

    public var body: some View {
        VStack(spacing: 12) {
            Image(systemName: iconName)
                .font(.system(size: 30, weight: .medium))
                .foregroundStyle(accentColor)
            Text(reason.title)
                .font(GoatTokens.Typography.rowTitle)
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.center)
            Text(reason.guidance)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 300)
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.card.color)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
        .accessibilityLabel("Privacy curtain active: \(reason.title). \(reason.guidance)")
    }

    private var iconName: String {
        switch reason {
        case .accessOff: "hand.raised.slash"
        case .screenLocked: "lock.fill"
        case .secureField: "key.fill"
        case .privateWindow: "eye.slash.fill"
        case .permissionMissing, .appNotApproved: "exclamationmark.shield"
        case .awaitingVerification, .unknown: "lock.shield"
        }
    }

    private var accentColor: Color {
        switch reason {
        case .accessOff: palette.danger.color
        case .permissionMissing, .appNotApproved, .secureField: palette.warning.color
        case .awaitingVerification, .screenLocked, .privateWindow, .unknown: palette.icon.color
        }
    }
}

/// Control lease status badge, Take Control / Release action, and high-visibility Emergency Stop button (`>= 44pt`).
public struct LiveViewControlBar: View {
    @Environment(\.goatPalette) private var palette
    public let session: LiveViewSession
    public let isCurtainVisible: Bool
    public let hasLocalLease: Bool
    public let remainingSeconds: Int
    public let onTakeControl: () -> Void
    public let onReleaseControl: () -> Void
    public let onEmergencyStop: () -> Void

    public init(
        session: LiveViewSession,
        isCurtainVisible: Bool,
        hasLocalLease: Bool,
        remainingSeconds: Int,
        onTakeControl: @escaping () -> Void,
        onReleaseControl: @escaping () -> Void,
        onEmergencyStop: @escaping () -> Void
    ) {
        self.session = session
        self.isCurtainVisible = isCurtainVisible
        self.hasLocalLease = hasLocalLease
        self.remainingSeconds = remainingSeconds
        self.onTakeControl = onTakeControl
        self.onReleaseControl = onReleaseControl
        self.onEmergencyStop = onEmergencyStop
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                HStack(spacing: 6) {
                    Circle()
                        .fill(leaseColor)
                        .frame(width: 8, height: 8)
                    Text("Control: \(session.controlLease.holder.displayLabel)")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foreground.color)
                    if remainingSeconds > 0 {
                        Text("· \(remainingSeconds)s")
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()
                    }
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 5)
                .background(palette.groupedCard.color)
                .clipShape(Capsule())
                .overlay(
                    Capsule()
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )

                Spacer()

                Text(session.accessMode.label)
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 4)
                    .background(palette.groupedCard.color)
                    .clipShape(Capsule())
            }

            HStack(spacing: 10) {
                if hasLocalLease {
                    GoatSecondaryButton(
                        "Release",
                        systemImage: "hand.raised",
                        isFullWidth: true,
                        action: onReleaseControl
                    )
                } else {
                    GoatPrimaryButton(
                        "Take Control",
                        systemImage: "cursorarrow.click",
                        isFullWidth: true,
                        isDisabled: isCurtainVisible || session.accessMode != .control,
                        action: onTakeControl
                    )
                }

                Button(action: onEmergencyStop) {
                    HStack(spacing: 6) {
                        Image(systemName: "stop.circle.fill")
                            .font(.system(size: 14, weight: .semibold))
                        Text("Emergency Stop")
                            .font(GoatTokens.Typography.pill)
                    }
                    .foregroundStyle(palette.primaryForeground.color)
                    .padding(.horizontal, 14)
                    .frame(maxWidth: .infinity)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.danger.color)
                    .clipShape(Capsule())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Emergency Stop: immediately revoke control and disable live access")
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette)
    }

    private var leaseColor: Color {
        switch session.controlLease.holder {
        case .localOperator: palette.statusOnline.color
        case .agent: palette.focus.color
        case .remoteViewer: palette.warning.color
        case .none: palette.iconMuted.color
        }
    }
}

/// Tabular-digit telemetry strip displaying FPS, Dropped, Received, Age ms, and Viewport W×H.
public struct LiveViewTelemetryStrip: View {
    @Environment(\.goatPalette) private var palette
    public let telemetry: LiveViewTelemetry

    public init(telemetry: LiveViewTelemetry) {
        self.telemetry = telemetry
    }

    public var body: some View {
        HStack(spacing: 8) {
            metricCell("FPS", telemetry.formattedFps)
            metricCell("Dropped", "\(telemetry.framesDropped)", highlightWarning: telemetry.framesDropped > 0)
            metricCell("Received", "\(telemetry.framesReceived)")
            metricCell("Age", "\(telemetry.lastFrameAgeMs)ms")
            metricCell("Viewport", telemetry.formattedViewport)
        }
        .padding(10)
        .frame(maxWidth: .infinity)
        .goatCardStyle(palette)
    }

    private func metricCell(_ title: String, _ value: String, highlightWarning: Bool = false) -> some View {
        VStack(spacing: 2) {
            Text(title)
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(palette.foregroundMuted.color)
            Text(value)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(highlightWarning ? palette.warning.color : palette.foreground.color)
                .goatTabularDigits()
                .lineLimit(1)
        }
        .frame(maxWidth: .infinity)
    }
}

/// Interactive touch & scroll viewport covered by the fail-closed Privacy Curtain whenever unverified.
public struct LiveViewViewportSurface: View {
    @Environment(\.goatPalette) private var palette
    public let session: LiveViewSession
    public let isCurtainVisible: Bool
    public let curtainReason: PrivacyCurtainReason
    public let hasLocalLease: Bool
    public let onTap: (Double, Double) -> Void
    public let onScroll: (Double, Double, Double, Double) -> Void
    public let onHistoryNavigate: (Bool) -> Void

    public init(
        session: LiveViewSession,
        isCurtainVisible: Bool,
        curtainReason: PrivacyCurtainReason,
        hasLocalLease: Bool,
        onTap: @escaping (Double, Double) -> Void,
        onScroll: @escaping (Double, Double, Double, Double) -> Void,
        onHistoryNavigate: @escaping (Bool) -> Void
    ) {
        self.session = session
        self.isCurtainVisible = isCurtainVisible
        self.curtainReason = curtainReason
        self.hasLocalLease = hasLocalLease
        self.onTap = onTap
        self.onScroll = onScroll
        self.onHistoryNavigate = onHistoryNavigate
    }

    public var body: some View {
        VStack(spacing: 8) {
            if session.targetKind == .browserTab {
                HStack(spacing: 8) {
                    GoatSecondaryButton(
                        "Back",
                        systemImage: "chevron.left",
                        isDisabled: !hasLocalLease || isCurtainVisible
                    ) {
                        onHistoryNavigate(true)
                    }
                    GoatSecondaryButton(
                        "Forward",
                        systemImage: "chevron.right",
                        isDisabled: !hasLocalLease || isCurtainVisible
                    ) {
                        onHistoryNavigate(false)
                    }
                    Spacer()
                    Text(session.targetId)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                }
            }

            ZStack {
                GeometryReader { proxy in
                    let surfaceWidth = max(proxy.size.width, 1.0)
                    let surfaceHeight = max(proxy.size.height, 1.0)
                    let viewportW = Double(max(session.telemetry.viewportWidth, 1))
                    let viewportH = Double(max(session.telemetry.viewportHeight, 1))

                    VStack(spacing: 8) {
                        Image(systemName: session.targetKind.sfSymbol)
                            .font(.system(size: 34, weight: .regular))
                            .foregroundStyle(palette.iconMuted.color)
                        Text(session.targetId)
                            .font(GoatTokens.Typography.sectionTitle)
                            .foregroundStyle(palette.foreground.color)
                        Text(hasLocalLease ? "Tap or drag to send clamped input" : "Acquire control lease to interact")
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(palette.groupedCard.color)
                    .contentShape(Rectangle())
                    .gesture(
                        SpatialTapGesture()
                            .onEnded { value in
                                guard !isCurtainVisible else { return }
                                let mappedX = Double(value.location.x / surfaceWidth) * viewportW
                                let mappedY = Double(value.location.y / surfaceHeight) * viewportH
                                onTap(mappedX, mappedY)
                            }
                    )
                    .simultaneousGesture(
                        DragGesture(minimumDistance: 12)
                            .onEnded { value in
                                guard !isCurtainVisible else { return }
                                let mappedX = Double(value.location.x / surfaceWidth) * viewportW
                                let mappedY = Double(value.location.y / surfaceHeight) * viewportH
                                onScroll(
                                    mappedX,
                                    mappedY,
                                    Double(value.translation.width),
                                    Double(value.translation.height)
                                )
                            }
                    )
                    .allowsHitTesting(!isCurtainVisible)
                }

                if isCurtainVisible {
                    LiveViewPrivacyCurtainOverlay(reason: curtainReason)
                }
            }
            .frame(height: 260)
            .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
        }
    }
}

/// Redacted keystroke dock using `SecureField` and displaying ONLY redacted byte confirmations.
public struct LiveViewRedactedKeystrokeDock: View {
    @Environment(\.goatPalette) private var palette
    @Binding public var secureText: String
    public let keystrokeState: RedactedKeystrokeState
    public let isEnabled: Bool
    public let onSendText: () -> Void
    public let onSendKey: (String) -> Void

    public init(
        secureText: Binding<String>,
        keystrokeState: RedactedKeystrokeState,
        isEnabled: Bool,
        onSendText: @escaping () -> Void,
        onSendKey: @escaping (String) -> Void
    ) {
        self._secureText = secureText
        self.keystrokeState = keystrokeState
        self.isEnabled = isEnabled
        self.onSendText = onSendText
        self.onSendKey = onSendKey
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Label("Redacted Input", systemImage: "lock.fill")
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
                Spacer()
                if let confirmation = keystrokeState.confirmationLabel {
                    Text(confirmation)
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.statusOnline.color)
                        .goatTabularDigits()
                }
            }

            HStack(spacing: 8) {
                SecureField("Type redacted input...", text: $secureText)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foreground.color)
                    .textFieldStyle(.plain)
                    .padding(.horizontal, 12)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.groupedCard.color)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                    )
                    .disabled(!isEnabled)

                GoatPrimaryButton(
                    "Send",
                    systemImage: "arrow.up",
                    isDisabled: !isEnabled || secureText.isEmpty,
                    action: onSendText
                )
            }

            HStack(spacing: 8) {
                ForEach(["Return", "Escape", "Tab"], id: \.self) { keyName in
                    GoatSecondaryButton(keyName, isDisabled: !isEnabled) {
                        onSendKey(keyName)
                    }
                }
                Spacer()
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette)
    }
}
