import SwiftUI

/// Settings -> Agent approvals page mirroring `AgentApprovalsSection.tsx` in GOAT 2 Recessed Precision.
public struct SettingsAgentApprovalsPage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @State private var liveNowMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000)

    let model: AgentApprovalsModel
    private let fixedNowMs: Int64?

    public init(model: AgentApprovalsModel, fixedNowMs: Int64? = nil) {
        self.model = model
        self.fixedNowMs = fixedNowMs
    }

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private var text: AgentApprovalsText { AgentApprovalsText(locale: effectiveLocale) }
    private var nowMs: Int64 { fixedNowMs ?? liveNowMs }
    private var hasActiveLeases: Bool { !model.activeLeases.isEmpty }

    public var body: some View {
        ScrollView {
            SettingsAgentApprovalsContent(model: model, nowMs: nowMs)
        }
        .background(palette.screen.color)
        .navigationTitle(text.title)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .tint(palette.primary.color)
        .task {
            if fixedNowMs == nil {
                await model.refresh()
            }
        }
        .task(id: hasActiveLeases) {
            // Tick once per second ONLY while active leases exist (INV-10 zero idle wakeups).
            guard fixedNowMs == nil, hasActiveLeases else { return }
            while !Task.isCancelled {
                liveNowMs = Int64(Date().timeIntervalSince1970 * 1000)
                try? await Task.sleep(nanoseconds: 1_000_000_000)
            }
        }
    }
}

/// Scroll-free content view shared between `SettingsAgentApprovalsPage` and headless snapshot tests.
struct SettingsAgentApprovalsContent: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    let model: AgentApprovalsModel
    let nowMs: Int64

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private var text: AgentApprovalsText { AgentApprovalsText(locale: effectiveLocale) }

    var body: some View {
        let projection = model.projection(nowMs: nowMs)
        let shownReceipts = model.showAllReceipts
            ? projection.receipts
            : Array(projection.receipts.prefix(projection.defaultReceiptsShown))

        VStack(alignment: .leading, spacing: 18) {
            Text(text.description)
                .goatScaledFont(size: 14, weight: .regular)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, 4)

            if projection.waitingCount > 0 {
                WaitingApprovalsBanner(
                    count: projection.waitingCount,
                    text: text,
                    onOpenInbox: model.openInbox
                )
            }

            if !projection.activeLeases.isEmpty {
                ApprovalsSectionCard {
                    Text(text.leasesTitle)
                        .goatScaledFont(size: 15, weight: .semibold)
                        .foregroundStyle(palette.foreground.color)
                    ForEach(Array(projection.activeLeases.enumerated()), id: \.element.id) { index, lease in
                        if index > 0 { ApprovalsRowDivider() }
                        ScopedTaskLeaseRow(
                            lease: lease,
                            actionStatus: model.leaseActions[lease.leaseId],
                            text: text,
                            onRevoke: lease.canRevoke ? { Task { await model.revokeLease(lease.leaseId) } } : nil
                        )
                    }
                }
            }

            if !projection.standing.isEmpty {
                ApprovalsSectionCard {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(text.standingTitle)
                            .goatScaledFont(size: 15, weight: .semibold)
                            .foregroundStyle(palette.foreground.color)
                        Text(projection.isRemoteReadOnly ? text.remoteNote : text.standingDescription)
                            .goatScaledFont(size: 12, weight: .regular)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    ForEach(Array(projection.standing.enumerated()), id: \.element.id) { index, grant in
                        if index > 0 { ApprovalsRowDivider() }
                        StandingPermissionRow(
                            grant: grant,
                            actionStatus: model.standingActions[grant.grantId],
                            text: text,
                            onRevoke: (!projection.isRemoteReadOnly && grant.canRevoke)
                                ? { Task { await model.revokeStanding(grant) } }
                                : nil
                        )
                    }
                }
            }

            statusOrEmptyCard(projection: projection)

            if !projection.receipts.isEmpty {
                ApprovalsSectionCard {
                    Text(text.receiptsTitle)
                        .goatScaledFont(size: 15, weight: .semibold)
                        .foregroundStyle(palette.foreground.color)
                    ForEach(Array(shownReceipts.enumerated()), id: \.element.id) { index, receipt in
                        if index > 0 { ApprovalsRowDivider() }
                        ApprovalReceiptRow(
                            receipt: receipt,
                            actionStatus: model.undoActions[receipt.receiptId],
                            text: text,
                            onUndo: receipt.canUndo ? { Task { await model.undoReceipt(receipt.receiptId) } } : nil
                        )
                    }
                    if projection.receipts.count > shownReceipts.count {
                        ApprovalOutlineButton(
                            label: text.showAll(projection.receipts.count),
                            isDisabled: false,
                            action: { model.showAllReceipts = true }
                        )
                    }
                }
            }
        }
        .padding(.horizontal, 16)
        .padding(.top, 14)
        .padding(.bottom, 32)
    }

    @ViewBuilder
    private func statusOrEmptyCard(projection: AgentApprovalsProjection) -> some View {
        if model.standingStatus == .loading && projection.standing.isEmpty {
            ApprovalsSectionCard {
                HStack(spacing: 12) {
                    ProgressView()
                    Text(text.loading)
                        .goatScaledFont(size: 14, weight: .regular)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
        } else if model.standingStatus == .error {
            ApprovalsSectionCard {
                HStack(spacing: 12) {
                    Text(text.loadFailed)
                        .goatScaledFont(size: 14, weight: .regular)
                        .foregroundStyle(palette.foreground.color)
                    Spacer(minLength: 8)
                    ApprovalOutlineButton(label: text.retry, isDisabled: false) {
                        Task { await model.refresh() }
                    }
                }
            }
        } else if projection.isEmptyActive {
            ApprovalsSectionCard {
                VStack(alignment: .leading, spacing: 4) {
                    Text(text.emptyTitle)
                        .goatScaledFont(size: 14, weight: .semibold)
                        .foregroundStyle(palette.foreground.color)
                    Text(text.emptyDetail)
                        .goatScaledFont(size: 12, weight: .regular)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }
}
