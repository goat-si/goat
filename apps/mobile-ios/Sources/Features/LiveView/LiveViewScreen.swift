import SwiftUI

/// Primary Live View surface pairing fail-closed privacy curtain protection, control lease management,
/// tabular FPS/drop telemetry, clamped touch/scroll input, and redacted keystroke dispatch.
public struct LiveViewScreen: View {
    @Environment(\.goatPalette) private var palette
    @State private var viewModel: LiveViewViewModel
    private let onBack: (() -> Void)?

    public init(
        client: any LiveViewClientProtocol,
        onBack: (() -> Void)? = nil
    ) {
        self._viewModel = State(initialValue: LiveViewViewModel(client: client))
        self.onBack = onBack
    }

    public var body: some View {
        VStack(spacing: 0) {
            headerBar
            Divider().overlay(palette.border.color)

            if let feedback = viewModel.feedback {
                feedbackBanner(feedback)
            }

            contentBody
        }
        .background(palette.screen.color)
        .task {
            if case .idle = viewModel.loadState {
                await viewModel.load()
            }
        }
    }

    private var headerBar: some View {
        HStack(spacing: 10) {
            if let onBack {
                Button(action: onBack) {
                    Image(systemName: "chevron.left")
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(palette.icon.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Back")
            }

            VStack(alignment: .leading, spacing: 2) {
                Text("Live View")
                    .font(GoatTokens.Typography.headerTitle)
                    .foregroundStyle(palette.foreground.color)
                if let session = viewModel.selectedSession {
                    Text("\(session.targetKind.label) · \(session.status.label)")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }

            Spacer()

            Button {
                Task { await viewModel.load() }
            } label: {
                Image(systemName: "arrow.clockwise")
                    .font(.system(size: GoatTokens.Layout.headerIconSize, weight: .medium))
                    .foregroundStyle(palette.icon.color)
                    .frame(
                        width: GoatTokens.Layout.headerActionButtonSize,
                        height: GoatTokens.Layout.headerActionButtonSize
                    )
                    .background(palette.groupedCard.color)
                    .clipShape(Circle())
                    .overlay(
                        Circle()
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                    )
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Refresh live sessions")
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .frame(height: GoatTokens.Layout.workspaceHeaderHeight)
    }

    private func feedbackBanner(_ feedback: LiveViewActionFeedback) -> some View {
        HStack(spacing: 8) {
            Circle()
                .fill(feedbackColor(feedback.tone))
                .frame(width: 7, height: 7)
            Text(feedback.message)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(2)
            Spacer()
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 8)
        .background(palette.groupedCard.color)
    }

    private func feedbackColor(_ tone: LiveViewActionFeedback.Tone) -> Color {
        switch tone {
        case .neutral: palette.iconMuted.color
        case .success: palette.statusOnline.color
        case .warning: palette.warning.color
        case .danger: palette.danger.color
        }
    }

    @ViewBuilder
    private var contentBody: some View {
        switch viewModel.loadState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: "Connecting Live View", rowCount: 3)
        case .offline(let message):
            GoatErrorStateView(
                symbolName: "wifi.slash",
                title: "Live View offline",
                message: message,
                onRetry: { Task { await viewModel.load() } }
            )
        case .failed(let message):
            GoatErrorStateView(
                title: "Live View unavailable",
                message: message,
                onRetry: { Task { await viewModel.load() } }
            )
        case .loaded:
            if let session = viewModel.selectedSession {
                TimelineView(.periodic(from: .now, by: 1.0)) { timeline in
                    let tickNowMs = UInt64(timeline.date.timeIntervalSince1970 * 1000)
                    let isCurtainVisible = viewModel.isCurtainOverlayVisible
                    let hasLocalLease = !isCurtainVisible
                        && session.accessMode == .control
                        && session.controlLease.holder == .localOperator
                        && session.controlLease.isActive(at: tickNowMs)
                    let remainingSeconds = session.controlLease.remainingSeconds(at: tickNowMs)

                    ScrollView {
                        VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                            if viewModel.sessions.count > 1 {
                                sessionPickerStrip
                            }

                            LiveViewTelemetryStrip(telemetry: session.telemetry)

                            LiveViewViewportSurface(
                                session: session,
                                isCurtainVisible: isCurtainVisible,
                                curtainReason: viewModel.activeCurtainReason,
                                hasLocalLease: hasLocalLease,
                                onTap: { x, y in
                                    Task { _ = await viewModel.dispatchTap(x: x, y: y) }
                                },
                                onScroll: { x, y, dx, dy in
                                    Task { _ = await viewModel.dispatchScroll(x: x, y: y, deltaX: dx, deltaY: dy) }
                                },
                                onHistoryNavigate: { back in
                                    Task { _ = await viewModel.navigateHistory(back: back) }
                                }
                            )

                            LiveViewControlBar(
                                session: session,
                                isCurtainVisible: isCurtainVisible,
                                hasLocalLease: hasLocalLease,
                                remainingSeconds: remainingSeconds,
                                onTakeControl: { Task { await viewModel.takeControl() } },
                                onReleaseControl: { Task { await viewModel.releaseControl() } },
                                onEmergencyStop: { Task { await viewModel.emergencyStop() } }
                            )

                            LiveViewRedactedKeystrokeDock(
                                secureText: $viewModel.pendingSecureText,
                                keystrokeState: viewModel.keystrokeState,
                                isEnabled: hasLocalLease && !isCurtainVisible,
                                onSendText: { Task { _ = await viewModel.sendRedactedTextInput() } },
                                onSendKey: { key in Task { _ = await viewModel.sendRedactedKeyPress(key: key, down: true) } }
                            )
                        }
                        .padding(GoatTokens.Layout.screenHorizontalPadding)
                    }
                    .scrollDismissesKeyboard(.interactively)
                }
            } else {
                GoatEmptyStateView(
                    symbolName: "rectangle.dashed",
                    title: "No active live view sessions",
                    subtitle: "Start a browser, desktop, or phone live stream on a connected GOAT host.",
                    actionTitle: "Refresh",
                    onAction: { Task { await viewModel.load() } }
                )
            }
        }
    }

    private var sessionPickerStrip: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(viewModel.sessions) { session in
                    GoatFilterChip(
                        session.targetKind.label,
                        isSelected: session.sessionId == viewModel.selectedSession?.sessionId
                    ) {
                        viewModel.selectSession(session.sessionId)
                    }
                }
            }
        }
    }
}
