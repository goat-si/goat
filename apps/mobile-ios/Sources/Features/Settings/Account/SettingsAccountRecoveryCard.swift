import SwiftUI

/// Step-by-step pending account deletion recovery card matching Web `AccountDeletionPendingCard.tsx`
/// (`AccountSettingsPage.tsx:743-754`) with full EN/KO localization and Dynamic Type (`U-P2-4`).
public struct SettingsAccountPendingDeletionCard: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    public let email: String?
    public let maskedAccountID: String?
    public let inFlight: Bool
    public let busy: Bool
    public let steps: [SettingsAccountStep]
    public let error: String?
    public let canRetryDeletion: Bool
    public let onRetryDeletion: () -> Void
    public let onRefreshStatus: (() -> Void)?

    public init(
        email: String?,
        maskedAccountID: String?,
        inFlight: Bool,
        busy: Bool,
        steps: [SettingsAccountStep],
        error: String?,
        canRetryDeletion: Bool,
        onRetryDeletion: @escaping () -> Void,
        onRefreshStatus: (() -> Void)? = nil
    ) {
        self.email = email
        self.maskedAccountID = maskedAccountID
        self.inFlight = inFlight
        self.busy = busy
        self.steps = steps
        self.error = error
        self.canRetryDeletion = canRetryDeletion
        self.onRetryDeletion = onRetryDeletion
        self.onRefreshStatus = onRefreshStatus
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .center, spacing: 8) {
                Image(systemName: "exclamationmark.triangle")
                    .font(.body.weight(.semibold))
                    .foregroundStyle(palette.danger.color)
                    .accessibilityHidden(true)
                Text(GoatL10n.sourceText("Account deletion pending", ko: "계정 삭제 대기 중", locale: effectiveLocale))
                    .font(.body.weight(.semibold))
                    .foregroundStyle(palette.danger.color)
                Spacer(minLength: 4)
                statusBadge
            }

            Text(
                inFlight
                    ? (GoatL10n.sourceText("Your cloud account deletion is still finishing. Wait for completion or refresh live status.", ko: "이전 클라우드 계정 삭제가 아직 진행 중입니다. 완료 여부를 확인하거나 상태를 새로고침하세요.", locale: effectiveLocale))
                    : (GoatL10n.sourceText("Your previous cloud account deletion did not finish. Complete it below to finish removing cloud access.", ko: "이전 클라우드 계정 삭제가 완료되지 않았습니다. 아래에서 삭제를 다시 시도해 클라우드 접근 권한을 완전히 제거하세요.", locale: effectiveLocale))
            )
            .font(.subheadline)
            .foregroundStyle(palette.foregroundMuted.color)
            .fixedSize(horizontal: false, vertical: true)

            if email != nil || maskedAccountID != nil {
                VStack(alignment: .leading, spacing: 4) {
                    if let email {
                        Text(email)
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                    }
                    if let maskedAccountID {
                        Text(maskedAccountID)
                            .font(.caption.monospaced())
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }
                .padding(10)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(palette.screen.color)
                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                )
            }

            if !steps.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    Text(GoatL10n.sourceText("Deletion steps", ko: "삭제 단계", locale: effectiveLocale))
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                    ForEach(Array(steps.enumerated()), id: \.offset) { _, step in
                        stepRow(step)
                    }
                }
                .padding(10)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(palette.screen.color)
                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                )
            }

            if let error, !error.isEmpty {
                HStack(alignment: .top, spacing: 8) {
                    Image(systemName: "exclamationmark.triangle")
                        .font(.footnote)
                        .foregroundStyle(palette.danger.color)
                        .accessibilityHidden(true)
                    Text(SettingsAccountErrorCopy.display(error, locale: effectiveLocale))
                        .font(.footnote)
                        .foregroundStyle(palette.danger.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .padding(10)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(palette.screen.color)
                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .strokeBorder(palette.danger.color.opacity(0.45), lineWidth: GoatTokens.Layout.borderWidth)
                )
            }

            VStack(spacing: 8) {
                if canRetryDeletion {
                    Button(action: onRetryDeletion) {
                        HStack(spacing: 6) {
                            Image(systemName: "exclamationmark.triangle")
                                .font(.footnote.weight(.semibold))
                            Text(
                                inFlight
                                    ? (GoatL10n.sourceText("Checking deletion status…", ko: "삭제 상태 확인 중…", locale: effectiveLocale))
                                    : (GoatL10n.sourceText("Retry completing deletion", ko: "삭제 완료 다시 시도", locale: effectiveLocale))
                            )
                            .font(.subheadline.weight(.semibold))
                        }
                        .foregroundStyle(palette.primaryForeground.color)
                        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(palette.danger.color)
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    }
                    .buttonStyle(.settingsRowAction)
                    .disabled(busy || inFlight)
                    .opacity((busy || inFlight) ? 0.55 : 1.0)
                }

                if let onRefreshStatus {
                    Button(action: onRefreshStatus) {
                        HStack(spacing: 6) {
                            Image(systemName: "arrow.clockwise")
                                .font(.footnote.weight(.medium))
                            Text(GoatL10n.sourceText("Refresh status", ko: "상태 새로고침", locale: effectiveLocale))
                                .font(.subheadline.weight(.medium))
                        }
                        .foregroundStyle(palette.foreground.color)
                        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(palette.screen.color)
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                        )
                    }
                    .buttonStyle(.settingsRowAction)
                    .disabled(busy)
                    .opacity(busy ? 0.55 : 1.0)
                }
            }
        }
        .padding(.vertical, 4)
    }

    private var statusBadge: some View {
        Text(
            inFlight
                ? (GoatL10n.sourceText("Deleting…", ko: "삭제 중…", locale: effectiveLocale))
                : (GoatL10n.string(forKey: "account_deletion_step_pending", defaultValue: "Pending", locale: effectiveLocale))
        )
        .font(.caption.weight(.semibold))
        .foregroundStyle(palette.danger.color)
        .padding(.horizontal, 8)
        .padding(.vertical, 3)
        .background(palette.screen.color, in: Capsule())
        .overlay(
            Capsule().strokeBorder(palette.danger.color.opacity(0.45), lineWidth: GoatTokens.Layout.hairlineWidth)
        )
    }

    private func stepRow(_ step: SettingsAccountStep) -> some View {
        let lower = step.status.lowercased()
        let isFailed = lower == "failed" || lower == "error"
        let isDone = lower == "done" || lower == "completed" || lower == "ok" || lower == "skipped"
        let symbolName = isFailed ? "xmark.circle" : (isDone ? "checkmark.circle" : "clock")
        let statusColor: Color = isFailed
            ? palette.danger.color
            : (isDone ? palette.statusOnline.color : palette.foregroundMuted.color)
        let localizedStatus = step.localizedStatus(effectiveLocale)
        let summary = step.detail.map { "\(localizedStatus) · \($0)" } ?? localizedStatus
        return HStack(alignment: .top, spacing: 8) {
            Image(systemName: symbolName)
                .font(.caption)
                .foregroundStyle(statusColor)
                .accessibilityHidden(true)
            Text(step.step)
                .font(.caption.monospaced())
                .foregroundStyle(palette.foreground.color)
            Spacer(minLength: 6)
            Text(summary)
                .font(.caption.weight(isFailed ? .semibold : .regular))
                .foregroundStyle(statusColor)
                .multilineTextAlignment(.trailing)
        }
    }
}

extension SettingsAccountStep {
    /// English shows the computer's own word.
    func localizedStatus(_ locale: Locale) -> String {
        let raw = status
        guard GoatSupportedLocale.resolve(from: locale) != .en else { return raw }
        switch raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "done", "completed", "ok": return GoatL10n.sourceText("Done", locale: locale)
        case "failed", "error": return GoatL10n.sourceText("Failed", locale: locale)
        case "running", "in_progress", "in-progress":
            return GoatL10n.string(forKey: "remote_report_in_progress", defaultValue: raw, locale: locale)
        case "pending", "waiting":
            return GoatL10n.string(forKey: "account_deletion_step_pending", defaultValue: raw, locale: locale)
        case "skipped": return GoatL10n.sourceText("Skipped", locale: locale)
        default: return raw
        }
    }
}

/// Account plan, relay entitlement, and billing summary card (`U-P2-4`, EN/KO, Dynamic Type).
public struct SettingsAccountSubscriptionCard: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    public let planLabel: String
    public let billingStatus: String?
    public let meshBound: Bool
    public let activeRunsCount: Int

    public init(
        planLabel: String,
        billingStatus: String? = nil,
        meshBound: Bool,
        activeRunsCount: Int = 0
    ) {
        self.planLabel = planLabel
        self.billingStatus = billingStatus
        self.meshBound = meshBound
        self.activeRunsCount = activeRunsCount
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var localizedPlanLabel: String {
        guard GoatSupportedLocale.resolve(from: effectiveLocale) != .en else { return planLabel }
        switch planLabel.lowercased() {
        case "free": return GoatL10n.sourceText("Free", locale: effectiveLocale)
        case "waitlist": return GoatL10n.sourceText("Waitlist", locale: effectiveLocale)
        default: return planLabel
        }
    }

    private func localizedBillingStatus(_ raw: String) -> String {
        guard GoatSupportedLocale.resolve(from: effectiveLocale) != .en else { return raw }
        switch raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "active": return GoatL10n.sourceText("Active", locale: effectiveLocale)
        case "trialing": return GoatL10n.sourceText("Trialing", locale: effectiveLocale)
        case "past_due", "past due": return GoatL10n.sourceText("Past due", locale: effectiveLocale)
        case "canceled", "cancelled": return GoatL10n.sourceText("Cancelled", locale: effectiveLocale)
        default: return raw
        }
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .center, spacing: 8) {
                Text(GoatL10n.sourceText("Plan & relay", ko: "구독 및 릴레이", locale: effectiveLocale))
                    .font(.body.weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
                Spacer(minLength: 4)
                Text(localizedPlanLabel)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 4)
                    .background(palette.screen.color, in: Capsule())
                    .overlay(
                        Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                    )
            }

            if let billingStatus, !billingStatus.isEmpty {
                summaryRow(
                    title: GoatL10n.sourceText("Subscription status", ko: "구독 상태", locale: effectiveLocale),
                    value: localizedBillingStatus(billingStatus)
                )
            }

            summaryRow(
                title: GoatL10n.sourceText("Managed E2EE relay", ko: "E2EE 릴레이", locale: effectiveLocale),
                value: meshBound
                    ? (GoatL10n.string(forKey: "account_relay_active", defaultValue: "Active", locale: effectiveLocale))
                    : (GoatL10n.sourceText("Not bound", ko: "바인딩 필요", locale: effectiveLocale))
            )

            if activeRunsCount > 0 {
                summaryRow(
                    title: GoatL10n.sourceText("Active agent runs", ko: "실행 중인 에이전트", locale: effectiveLocale),
                    value: GoatL10n.sourceText("\(activeRunsCount) running", ko: "\(activeRunsCount)개 실행 중", locale: effectiveLocale)
                )
            }

            Text(
                GoatL10n.sourceText("Manage billing details and plan upgrades from GOAT on desktop or web Account settings.", ko: "결제 수단과 구독 플랜 변경은 GOAT 데스크톱 앱 또는 웹 계정 설정에서 관리할 수 있습니다.", locale: effectiveLocale)
            )
            .font(.caption)
            .foregroundStyle(palette.foregroundMuted.color)
            .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.vertical, 4)
    }

    private func summaryRow(title: String, value: String) -> some View {
        HStack {
            Text(title)
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            Spacer()
            Text(value)
                .font(.caption.weight(.medium))
                .foregroundStyle(palette.foreground.color)
                .goatTabularDigits()
                .lineLimit(1)
        }
    }
}
