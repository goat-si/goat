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
            // Fixed single-line status rail preserves invariant silhouette (`PHIL-04`) across lease changes.
            HStack(spacing: 8) {
                if session.controlLease.holder != .none {
                    HStack(spacing: 6) {
                        Circle()
                            .fill(leaseColor)
                            .frame(width: 7, height: 7)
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
                } else {
                    Text(" ")
                        .font(GoatTokens.Typography.badge)
                        .accessibilityHidden(true)
                }

                Spacer()

                if session.accessMode != .control {
                    Text(session.accessMode.label)
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(
                            session.accessMode == .off ? palette.danger.color : palette.foregroundMuted.color
                        )
                }
            }
            .frame(minHeight: 18)
            .padding(.horizontal, 2)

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
        .padding(.vertical, 4)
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
            metricCell("Age", "\(telemetry.lastFrameAgeMs)ms")
            metricCell("Viewport", telemetry.formattedViewport)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity)
        .background(palette.groupedCard.color)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .accessibilityElement(children: .combine)
        .accessibilityLabel("Stream telemetry: \(telemetry.formattedFps) FPS, \(telemetry.framesDropped) dropped, \(telemetry.lastFrameAgeMs) milliseconds age, viewport \(telemetry.formattedViewport)")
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
/// Serves as the single raised hero surface (`PHIL-01`) and enforces local control lease gating before dispatching input.
public struct LiveViewViewportSurface: View {
    @Environment(\.goatPalette) private var palette
    public let session: LiveViewSession
    public let isCurtainVisible: Bool
    public let curtainReason: PrivacyCurtainReason
    public let hasLocalLease: Bool
    public let lastInteractionPoint: (x: Double, y: Double)?
    public let onTap: (Double, Double) -> Void
    public let onScroll: (Double, Double, Double, Double) -> Void
    public let onHistoryNavigate: (Bool) -> Void

    public init(
        session: LiveViewSession,
        isCurtainVisible: Bool,
        curtainReason: PrivacyCurtainReason,
        hasLocalLease: Bool,
        lastInteractionPoint: (x: Double, y: Double)? = nil,
        onTap: @escaping (Double, Double) -> Void,
        onScroll: @escaping (Double, Double, Double, Double) -> Void,
        onHistoryNavigate: @escaping (Bool) -> Void
    ) {
        self.session = session
        self.isCurtainVisible = isCurtainVisible
        self.curtainReason = curtainReason
        self.hasLocalLease = hasLocalLease
        self.lastInteractionPoint = lastInteractionPoint
        self.onTap = onTap
        self.onScroll = onScroll
        self.onHistoryNavigate = onHistoryNavigate
    }

    private var canDispatchInput: Bool {
        !isCurtainVisible && hasLocalLease
    }

    private var normalizedAspectRatio: CGFloat {
        guard session.telemetry.viewportWidth > 0, session.telemetry.viewportHeight > 0 else {
            return 16.0 / 10.0
        }
        let raw = CGFloat(session.telemetry.viewportWidth) / CGFloat(session.telemetry.viewportHeight)
        return min(max(raw, 0.55), 2.1)
    }

    public var body: some View {
        VStack(spacing: 0) {
            if session.targetKind == .browserTab {
                HStack(spacing: 4) {
                    Button {
                        guard canDispatchInput else { return }
                        onHistoryNavigate(true)
                    } label: {
                        Image(systemName: "chevron.left")
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(canDispatchInput ? palette.icon.color : palette.iconMuted.color.opacity(0.5))
                            .goatMinTouchTarget()
                    }
                    .buttonStyle(.plain)
                    .disabled(!canDispatchInput)
                    .accessibilityLabel("Navigate browser back")

                    Button {
                        guard canDispatchInput else { return }
                        onHistoryNavigate(false)
                    } label: {
                        Image(systemName: "chevron.right")
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(canDispatchInput ? palette.icon.color : palette.iconMuted.color.opacity(0.5))
                            .goatMinTouchTarget()
                    }
                    .buttonStyle(.plain)
                    .disabled(!canDispatchInput)
                    .accessibilityLabel("Navigate browser forward")

                    Text(session.targetId)
                        .font(GoatTokens.Typography.mono)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .padding(.horizontal, 8)
                .background(palette.card.color)

                Divider().overlay(palette.border.color)
            }

            ZStack {
                GeometryReader { proxy in
                    let surfaceWidth = max(proxy.size.width, 1.0)
                    let surfaceHeight = max(proxy.size.height, 1.0)
                    let viewportW = Double(max(session.telemetry.viewportWidth, 1))
                    let viewportH = Double(max(session.telemetry.viewportHeight, 1))

                    ZStack {
                        palette.groupedCard.color

                        // Calibrated subtle viewport reference grid for spatial pointer targeting.
                        Canvas { context, size in
                            let stepX = size.width / 4.0
                            let stepY = size.height / 4.0
                            var gridPath = Path()
                            for idx in 1..<4 {
                                let x = CGFloat(idx) * stepX
                                gridPath.move(to: CGPoint(x: x, y: 0))
                                gridPath.addLine(to: CGPoint(x: x, y: size.height))
                                let y = CGFloat(idx) * stepY
                                gridPath.move(to: CGPoint(x: 0, y: y))
                                gridPath.addLine(to: CGPoint(x: size.width, y: y))
                            }
                            context.stroke(
                                gridPath,
                                with: .color(palette.border.color.opacity(0.45)),
                                lineWidth: 0.5
                            )
                        }
                        .allowsHitTesting(false)

                        VStack(spacing: 6) {
                            Image(systemName: session.targetKind.sfSymbol)
                                .font(.system(size: 28, weight: .regular))
                                .foregroundStyle(palette.iconMuted.color)
                            Text(session.targetId)
                                .font(GoatTokens.Typography.sectionTitle)
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)
                                .truncationMode(.middle)
                            Text(
                                hasLocalLease
                                    ? "Interactive · \(session.telemetry.formattedViewport) · frame #\(session.telemetry.lastFrameSeq)"
                                    : "View only · Take Control to interact"
                            )
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()
                        }
                        .padding(.horizontal, 16)
                        .allowsHitTesting(false)

                        if let point = lastInteractionPoint, hasLocalLease {
                            let indicatorX = min(max(CGFloat(point.x / viewportW) * surfaceWidth, 10), surfaceWidth - 10)
                            let indicatorY = min(max(CGFloat(point.y / viewportH) * surfaceHeight, 10), surfaceHeight - 10)
                            Circle()
                                .strokeBorder(palette.primary.color, lineWidth: 1.5)
                                .background(Circle().fill(palette.primary.color.opacity(0.18)))
                                .frame(width: 20, height: 20)
                                .position(x: indicatorX, y: indicatorY)
                                .allowsHitTesting(false)
                        }
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .contentShape(Rectangle())
                    .gesture(
                        SpatialTapGesture()
                            .onEnded { value in
                                guard canDispatchInput else { return }
                                let mappedX = Double(value.location.x / surfaceWidth) * viewportW
                                let mappedY = Double(value.location.y / surfaceHeight) * viewportH
                                onTap(mappedX, mappedY)
                            }
                    )
                    .simultaneousGesture(
                        DragGesture(minimumDistance: 12)
                            .onEnded { value in
                                guard canDispatchInput else { return }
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
                    .allowsHitTesting(canDispatchInput)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(
                        hasLocalLease
                            ? "Live viewport for \(session.targetId), interactive control active"
                            : "Live viewport for \(session.targetId), view only"
                    )
                    .accessibilityAction(named: "Tap center") {
                        guard canDispatchInput else { return }
                        onTap(viewportW / 2.0, viewportH / 2.0)
                    }
                    .accessibilityAction(named: "Scroll down") {
                        guard canDispatchInput else { return }
                        onScroll(viewportW / 2.0, viewportH / 2.0, 0, -160)
                    }
                    .accessibilityAction(named: "Scroll up") {
                        guard canDispatchInput else { return }
                        onScroll(viewportW / 2.0, viewportH / 2.0, 0, 160)
                    }
                }

                if isCurtainVisible {
                    LiveViewPrivacyCurtainOverlay(reason: curtainReason)
                }
            }
            .frame(height: 260)
        }
        .goatCardStyle(palette)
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
                    .accessibilityLabel("Redacted secure input field")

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
                    .accessibilityLabel("Send \(keyName) key")
                }
                Spacer()
            }
        }
        .padding(.vertical, 4)
    }
}
