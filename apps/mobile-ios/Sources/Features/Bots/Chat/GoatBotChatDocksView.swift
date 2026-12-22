import SwiftUI

/// Approvals the threads this chat started are waiting on, above the composer (RN ChildThreadApprovals.tsx).
struct GoatBotChildApprovalsStack: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: GoatBotFullViewModel
    var staticLayout = false
    @State private var height: CGFloat = 0

    /// RN MAX_APPROVAL_DETAILS (MobileBotApprovals.tsx); the rest show as a line that opens the worker.
    static let detailLimit = 4

    var body: some View {
        let approvals = viewModel.parity.live.childApprovals
        if !approvals.isEmpty {
            if staticLayout {
                cards(approvals)
            } else {
                ScrollView(.vertical) {
                    cards(approvals)
                        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = $0 }
                }
                .scrollBounceBehavior(.basedOnSize)
                .frame(maxHeight: min(GoatBotFullMetrics.approvalsMaxHeight, height > 0 ? height : .infinity))
                .layoutPriority(1)
            }
        }
    }

    private func cards(_ approvals: [GoatBotChildApproval]) -> some View {
        let copy = GoatBotParityCopy(GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        return VStack(alignment: .leading, spacing: 0) {
            ForEach(approvals.prefix(Self.detailLimit)) { child in
                GoatBotApprovalCard(
                    approval: child.approval,
                    isResponding: viewModel.parity.childInFlight.contains(child.id),
                    isClosed: false,
                    error: viewModel.parity.childErrors[child.id]
                ) { decision in
                    Task { await viewModel.respond(toChild: child, decision: decision) }
                }
                GoatBotActionChip(label: copy.openWorker) { viewModel.navigation.openThread(child.threadID) }
                    .padding(.horizontal, 14)
            }
            ForEach(approvals.dropFirst(Self.detailLimit)) { child in
                HStack(spacing: 8) {
                    Text(copy.moreWaiting(child.approval.threadTitle))
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    GoatBotActionChip(label: copy.openWorker) { viewModel.navigation.openThread(child.threadID) }
                }
                .padding(.horizontal, 14)
            }
        }
    }
}

/// Messages held in a queue no run is reading, with Send now (RN GoatBotQueuedSendNow.tsx).
struct GoatBotPausedQueueStrip: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: GoatBotFullViewModel

    var body: some View {
        if viewModel.parity.isQueueStuck {
            let copy = GoatBotParityCopy(GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
            HStack(spacing: 6) {
                Text(viewModel.parity.queueFailed ? copy.queueFailed : copy.waitingInQueue)
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                if viewModel.chatCanSend {
                    Text(verbatim: "·")
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .accessibilityHidden(true)
                    Button(copy.sendNow) { Task { await viewModel.sendQueuedNow() } }
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                        .buttonStyle(.plain)
                        .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                        .disabled(viewModel.parity.isResumingQueue)
                        .opacity(viewModel.parity.isResumingQueue ? GoatBotFullMetrics.pendingOpacity : 1)
                        .accessibilityLabel(copy.sendNowLabel)
                }
                Spacer(minLength: 0)
            }
            .padding(.horizontal, GoatBotFullMetrics.feedGutter)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        }
    }
}

/// What keeps the bot from working, on the Home hero (RN MobileBotStatusCard.tsx). A bot that can work shows nothing.
struct GoatBotHomeStatusLinesView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss
    let viewModel: GoatBotFullViewModel

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let copy = GoatBotParityCopy(effectiveLocale)
        let lines = viewModel.homeStatusLines(locale: effectiveLocale)
        if !lines.isEmpty {
            VStack(alignment: .leading, spacing: 6) {
                ForEach(lines) { line in
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Circle()
                            .fill(line.isError ? palette.danger.color : palette.warning.color)
                            .frame(width: 7, height: 7)
                            .accessibilityHidden(true)
                        Text(line.text)
                            .font(.footnote)
                            .foregroundStyle(palette.foreground.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    if let action = line.action { chip(action, copy) }
                }
                if let error = viewModel.parity.homeMoveError {
                    Text(error)
                        .font(.caption)
                        .foregroundStyle(palette.danger.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }

    private func chip(_ action: GoatBotHomeStatusLine.Action, _ copy: GoatBotParityCopy) -> some View {
        switch action {
        case .moveHome(let move):
            GoatBotActionChip(label: copy.moveHome(move.label), isDisabled: viewModel.parity.isMovingHome) {
                Task { await viewModel.moveHome(to: move) }
            }
        case .openChat:
            // Home is a sheet over the chat, so closing it shows the request.
            GoatBotActionChip(label: copy.openChat) { dismiss() }
        case .openThread(let threadID):
            GoatBotActionChip(label: copy.answer) { viewModel.navigation.openThread(threadID) }
        }
    }
}
