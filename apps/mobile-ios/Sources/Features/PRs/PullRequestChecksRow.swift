import SwiftUI

public struct PullRequestChecksRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var environmentLocale
    public let checks: [PrCheckRunItem]
    public let rollupState: PrCheckRollupState
    public let checksUrl: String?
    public let providerName: String
    public let canApproveWorkflows: Bool
    @Binding public var isExpanded: Bool
    public let onApproveWorkflows: () -> Void
    public let onOpenChecks: (URL) -> Void
    public let onFixFailingChecks: (() -> Void)?
    public let onViewCheckLog: ((PrCheckRunItem) -> Void)?
    public let onRerunFailedChecks: (() -> Void)?
    public let onRerunAllChecks: (() -> Void)?

    public init(
        checks: [PrCheckRunItem], rollupState: PrCheckRollupState, checksUrl: String?, providerName: String,
        canApproveWorkflows: Bool, isExpanded: Binding<Bool>, onApproveWorkflows: @escaping () -> Void,
        onOpenChecks: @escaping (URL) -> Void, onFixFailingChecks: (() -> Void)? = nil,
        onViewCheckLog: ((PrCheckRunItem) -> Void)? = nil,
        onRerunFailedChecks: (() -> Void)? = nil,
        onRerunAllChecks: (() -> Void)? = nil
    ) {
        self.checks = checks; self.rollupState = rollupState; self.checksUrl = checksUrl; self.providerName = providerName
        self.canApproveWorkflows = canApproveWorkflows; self._isExpanded = isExpanded
        self.onApproveWorkflows = onApproveWorkflows; self.onOpenChecks = onOpenChecks
        self.onFixFailingChecks = onFixFailingChecks; self.onViewCheckLog = onViewCheckLog
        self.onRerunFailedChecks = onRerunFailedChecks; self.onRerunAllChecks = onRerunAllChecks
    }

    public static func sortPriority(for item: PrCheckRunItem) -> Int {
        if item.status != .completed && item.conclusion == .pending { return 2 }
        return switch item.conclusion {
        case .failure, .timedOut: 0
        case .actionRequired: 1
        case .pending: 2
        case .cancelled: 3
        case .neutral: 4
        case .skipped: 5
        case .success: 6
        }
    }

    private var sortedChecks: [PrCheckRunItem] {
        checks.sorted {
            let lp = Self.sortPriority(for: $0), rp = Self.sortPriority(for: $1)
            return lp == rp ? $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending : lp < rp
        }
    }

    private var locale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale) }

    public var body: some View {
        let rollup = rollupVisual
        return VStack(alignment: .leading, spacing: 0) {
            Button { isExpanded.toggle() } label: {
                HStack(spacing: 10) {
                    Image(systemName: rollup.symbol).font(.system(size: 15, weight: .semibold)).foregroundStyle(rollup.tint)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(rollupState.localizedLabel(locale)).font(GoatTokens.Typography.rowTitle).foregroundStyle(palette.foreground.color)
                        if !checks.isEmpty { Text(ForgeText.checkCount(checks.count, locale: locale)).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).goatTabularDigits() }
                    }
                    Spacer(minLength: 4)
                    Image(systemName: isExpanded ? "chevron.up" : "chevron.down").font(.system(size: 12, weight: .semibold)).foregroundStyle(palette.iconMuted.color)
                }
                .padding(GoatTokens.Layout.cardPadding).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            if isExpanded {
                VStack(alignment: .leading, spacing: 8) {
                    if let onFixFailingChecks {
                        GoatSecondaryButton(ForgeText.fixFailingChecks.string(locale), systemImage: "wrench", isFullWidth: true, action: onFixFailingChecks)
                    }
                    ForEach(sortedChecks) { check in
                        let visual = checkVisual(for: check)
                        Button {
                            if let onViewCheckLog, check.detailsURL != nil {
                                onViewCheckLog(check)
                            } else if let raw = check.detailsURL, let url = URL(string: raw) {
                                onOpenChecks(url)
                            }
                        } label: {
                            HStack(spacing: 8) {
                                Image(systemName: visual.symbol).font(.system(size: 13, weight: .semibold)).foregroundStyle(visual.tint)
                                Text(check.name).font(GoatTokens.Typography.body).foregroundStyle(palette.foreground.color).lineLimit(1)
                                Spacer(minLength: 4)
                                if check.detailsURL != nil {
                                    Image(systemName: onViewCheckLog != nil ? "doc.text" : "arrow.up.right")
                                        .font(.system(size: 12, weight: .medium))
                                        .foregroundStyle(palette.iconMuted.color)
                                }
                            }
                            .padding(.vertical, 2).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain).disabled(check.detailsURL == nil)
                    }
                    if let onRerunFailedChecks {
                        GoatSecondaryButton(PullRequestExtendedL10n.rerunFailed(locale: locale), systemImage: "arrow.clockwise", isFullWidth: true, action: onRerunFailedChecks)
                    }
                    if let onRerunAllChecks {
                        GoatSecondaryButton(ForgeText.rerunAll.string(locale), systemImage: "arrow.clockwise", isFullWidth: true, action: onRerunAllChecks)
                    }
                    if canApproveWorkflows { GoatPrimaryButton(ForgeText.approveWorkflows.string(locale), systemImage: "checkmark.shield", isFullWidth: true, action: onApproveWorkflows) }
                    if let checksUrl, let url = URL(string: checksUrl) { GoatSecondaryButton(ForgeText.openChecksOn.format(locale, providerName), systemImage: "arrow.up.right", isFullWidth: true) { onOpenChecks(url) } }
                }
                .padding(.horizontal, GoatTokens.Layout.cardPadding).padding(.bottom, GoatTokens.Layout.cardPadding)
            }
        }
    }

    private var rollupVisual: (symbol: String, tint: Color) {
        switch rollupState {
        case .passing: ("checkmark.circle.fill", palette.statusOnline.color)
        case .failing: ("xmark.circle.fill", palette.danger.color)
        case .pending: ("clock.fill", palette.warning.color)
        case .cancelled: ("slash.circle", palette.iconMuted.color)
        case .empty: ("minus.circle", palette.iconMuted.color)
        }
    }

    private func checkVisual(for item: PrCheckRunItem) -> (symbol: String, tint: Color) {
        switch item.conclusion {
        case .success: ("checkmark.circle.fill", palette.statusOnline.color)
        case .failure, .timedOut: ("xmark.circle.fill", palette.danger.color)
        case .actionRequired: ("exclamationmark.circle.fill", palette.warning.color)
        case .pending: ("clock.fill", palette.warning.color)
        case .cancelled, .neutral, .skipped: ("minus.circle", palette.iconMuted.color)
        }
    }
}
