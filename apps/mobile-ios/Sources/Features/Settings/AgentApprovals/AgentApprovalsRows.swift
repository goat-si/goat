import SwiftUI

struct WaitingApprovalsBanner: View {
    @Environment(\.goatPalette) private var palette

    let count: Int
    let text: AgentApprovalsText
    let onOpenInbox: (() -> Void)?

    var body: some View {
        ApprovalsSectionCard {
            HStack(spacing: 12) {
                HStack(spacing: 8) {
                    Circle()
                        .fill(palette.attention.color)
                        .frame(width: 7, height: 7)
                        .accessibilityHidden(true)
                    Text(text.waiting(count))
                        .goatScaledFont(size: 14, weight: .semibold)
                        .foregroundStyle(palette.foreground.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 8)
                if let onOpenInbox {
                    ApprovalOutlineButton(label: text.openInbox, isDisabled: false, action: onOpenInbox)
                }
            }
        }
    }
}

struct ScopedTaskLeaseRow: View {
    @Environment(\.goatPalette) private var palette
    @State private var detailsOpen = false

    let lease: ProjectedLease
    let actionStatus: ApprovalRowActionStatus?
    let text: AgentApprovalsText
    let onRevoke: (() -> Void)?

    private var machines: String { lease.targetNodes.joined(separator: ", ") }
    private var isPending: Bool { actionStatus == .pending }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 12) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(machines)
                        .goatScaledFont(size: 14, weight: .semibold)
                        .foregroundStyle(palette.foreground.color)
                        .fixedSize(horizontal: false, vertical: true)
                    HStack(spacing: 10) {
                        ApprovalStatusBadge(label: text.riskLabel(lease.riskClass), tone: lease.riskTone)
                        Text(text.timeLeft(lease.compactTimeLeft))
                            .goatScaledFont(size: 12, weight: .regular)
                            .monospacedDigit()
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }
                Spacer(minLength: 8)
                if lease.canRevoke, let onRevoke {
                    ApprovalOutlineButton(
                        label: isPending ? text.revoking : text.revoke,
                        isDisabled: isPending,
                        a11yLabel: isPending ? nil : text.revokeForA11y(machines),
                        action: onRevoke
                    )
                }
            }
            if actionStatus == .failed {
                Text(text.revokeFailed)
                    .goatScaledFont(size: 12, weight: .regular)
                    .foregroundStyle(palette.danger.color)
                    .onAppear { AccessibilityNotification.Announcement(text.revokeFailed).post() }
            }
            SignedFactsBlock(fields: lease.signedDisplayFields)
            UnverifiedAgentReasonBox(reason: lease.unverifiedAgentReason, label: text.unverified)
            VStack(alignment: .leading, spacing: 4) {
                Button {
                    detailsOpen.toggle()
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: detailsOpen ? "chevron.down" : "chevron.right")
                            .goatScaledFont(size: 12, weight: .medium)
                            .accessibilityHidden(true)
                        Text(text.details)
                            .goatScaledFont(size: 12, weight: .medium)
                    }
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                }
                .buttonStyle(.plain)
                if detailsOpen {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("\(text.leaseID): \(lease.leaseId)")
                            .goatScaledFont(size: 12, design: .monospaced)
                            .foregroundStyle(palette.foregroundMuted.color)
                        Text("\(text.planHash): \(lease.planHash)")
                            .goatScaledFont(size: 12, design: .monospaced)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }
            }
        }
    }
}

struct StandingPermissionRow: View {
    @Environment(\.goatPalette) private var palette

    let grant: StandingPermissionView
    let actionStatus: ApprovalRowActionStatus?
    let text: AgentApprovalsText
    let onRevoke: (() -> Void)?

    private var isPending: Bool { actionStatus == .pending }
    private var allowed: String {
        if let target = grant.target, !target.isEmpty { return "\(grant.action) → \(target)" }
        return grant.action
    }
    private var metaLine: String {
        var parts: [String] = []
        if !grant.account.isEmpty { parts.append(grant.account) }
        if let bot = grant.bot, !bot.isEmpty { parts.append(text.onlyBot(bot)) }
        if let createdAtMs = grant.createdAtMs { parts.append(text.since(createdAtMs)) }
        return parts.joined(separator: " · ")
    }
    private var a11yTarget: String {
        [grant.app, allowed, grant.bot].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: ", ")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .top, spacing: 12) {
                VStack(alignment: .leading, spacing: 3) {
                    Text(grant.app)
                        .goatScaledFont(size: 14, weight: .semibold)
                        .foregroundStyle(palette.foreground.color)
                    Text(allowed)
                        .goatScaledFont(size: 12, weight: .regular)
                        .foregroundStyle(palette.foreground.color)
                        .fixedSize(horizontal: false, vertical: true)
                    if !metaLine.isEmpty {
                        Text(metaLine)
                            .goatScaledFont(size: 12, weight: .regular)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                Spacer(minLength: 8)
                if grant.canRevoke, let onRevoke {
                    ApprovalOutlineButton(
                        label: isPending ? text.revoking : text.revoke,
                        isDisabled: isPending,
                        a11yLabel: isPending ? nil : text.revokeForA11y(a11yTarget),
                        action: onRevoke
                    )
                }
            }
            if actionStatus == .failed {
                Text(text.revokeFailed)
                    .goatScaledFont(size: 12, weight: .regular)
                    .foregroundStyle(palette.danger.color)
                    .onAppear { AccessibilityNotification.Announcement(text.revokeFailed).post() }
            }
        }
    }
}

struct ApprovalReceiptRow: View {
    @Environment(\.goatPalette) private var palette

    let receipt: ProjectedReceipt
    let actionStatus: ApprovalRowActionStatus?
    let text: AgentApprovalsText
    let onUndo: (() -> Void)?

    private var isPending: Bool { actionStatus == .pending }
    private var badgeTone: String { receipt.undo == .undone ? "muted" : receipt.statusTone }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 12) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(receipt.targetNode)
                        .goatScaledFont(size: 14, weight: .semibold)
                        .foregroundStyle(palette.foreground.color)
                    HStack(spacing: 10) {
                        ApprovalStatusBadge(label: text.statusLabel(receipt.status, undo: receipt.undo), tone: badgeTone)
                        Text(text.decidedAt(receipt.decidedAtMs))
                            .goatScaledFont(size: 12, weight: .regular)
                            .monospacedDigit()
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }
                Spacer(minLength: 8)
                if receipt.canUndo, let onUndo {
                    ApprovalOutlineButton(
                        label: isPending ? text.undoing : text.undo,
                        isDisabled: isPending,
                        a11yLabel: isPending ? nil : text.undoForA11y(receipt.targetNode),
                        action: onUndo
                    )
                }
            }
            if actionStatus == .failed {
                let message = text.undoFailed(receipt.targetNode)
                Text(message)
                    .goatScaledFont(size: 12, weight: .regular)
                    .foregroundStyle(palette.danger.color)
                    .onAppear { AccessibilityNotification.Announcement(message).post() }
            }
            if receipt.status == .unknownOutcome {
                Text(text.unknownHint(receipt.targetNode))
                    .goatScaledFont(size: 12, weight: .regular)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            SignedFactsBlock(fields: receipt.signedDisplayFields)
            UnverifiedAgentReasonBox(reason: receipt.unverifiedAgentReason, label: text.unverified)
        }
    }
}
