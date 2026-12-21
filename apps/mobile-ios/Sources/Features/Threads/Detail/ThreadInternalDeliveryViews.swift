import SwiftUI

// MARK: - RN-Parity `<remote_reports>` Card View (`RemoteReportCard.tsx`)

struct ThreadRemoteReportsCardView: View {
    @Environment(\.goatPalette) private var palette
    let parsed: ThreadRemoteReportsMessage

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(parsed.reports) { report in
                ThreadSingleRemoteReportCard(report: report)
            }
            if !parsed.outside.isEmpty {
                Text(parsed.outside)
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, 4)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

private struct ThreadSingleRemoteReportCard: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.goatOpenFeedFile) private var openFeedFile
    let report: ThreadRemoteReport
    @State private var isExpanded = false

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var title: String {
        if let threadID = report.threadID, !threadID.isEmpty {
            return ThreadRemoteReportsParser.shortThreadIDLabel(threadID)
        }
        if let machine = report.machine, !machine.isEmpty {
            return machine
        }
        return MobileFeatureL10n.string(.threadDeliveryReport, locale: effectiveLocale)
    }

    private var statusLabel: String {
        switch report.status {
        case .completed:
            return MobileFeatureL10n.string(.remoteReportCompleted, locale: effectiveLocale)
        case .progress:
            return MobileFeatureL10n.string(.remoteReportInProgress, locale: effectiveLocale)
        case .needsInput:
            return MobileFeatureL10n.string(.remoteReportNeedsInput, locale: effectiveLocale)
        case .failed:
            return MobileFeatureL10n.string(.remoteReportFailed, locale: effectiveLocale)
        case .unknown:
            let trimmed = report.statusText.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? MobileFeatureL10n.string(.remoteReportFallback, locale: effectiveLocale) : trimmed
        }
    }

    private var statusColor: Color {
        switch report.status {
        case .completed: return palette.statusOnline.color
        case .progress: return palette.focus.color
        case .needsInput: return palette.warning.color
        case .failed: return palette.danger.color
        case .unknown: return palette.foregroundMuted.color
        }
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 18, style: .continuous)
        VStack(alignment: .leading, spacing: 0) {
            Button {
                withAnimation(.snappy(duration: 0.18)) {
                    isExpanded.toggle()
                }
            } label: {
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 8) {
                        Circle()
                            .fill(statusColor)
                            .frame(width: 8, height: 8)
                            .accessibilityHidden(true)
                        Text(title)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)
                        if let machine = report.machine, !machine.isEmpty, machine != title {
                            Text(machine)
                                .font(.caption2.weight(.medium))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .lineLimit(1)
                                .padding(.horizontal, 6)
                                .padding(.vertical, 2)
                                .background(palette.recessedTray.color, in: Capsule())
                        }
                        Text(statusLabel)
                            .font(.caption2.weight(.medium))
                            .foregroundStyle(statusColor)
                            .lineLimit(1)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(palette.recessedTray.color, in: Capsule())
                        Spacer(minLength: 0)
                        Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(palette.iconMuted.color)
                            .accessibilityHidden(true)
                    }
                    if !isExpanded, !report.preview.isEmpty {
                        Text(report.preview)
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(2)
                            .multilineTextAlignment(.leading)
                    }
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 10)
                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if isExpanded {
                VStack(alignment: .leading, spacing: 8) {
                    if !report.body.isEmpty {
                        ThreadMarkdownRendererView(
                            markdown: report.body,
                            isMutedProse: false,
                            insideBorderedSurface: true
                        )
                        .environment(\.genUiHost, GenUiHostActions(openFile: openFeedFile))
                    }
                    if report.observedByGoat {
                        Text(MobileFeatureL10n.string(.remoteReportObservedByGoat, locale: effectiveLocale))
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }
                .padding(.horizontal, 14)
                .padding(.bottom, 12)
                .padding(.top, 2)
            }
        }
        .background(palette.card.color, in: shape)
        .overlay(
            shape.strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }
}

// MARK: - RN-Parity Internal / Cross-Thread / Bot Delivery Card View (`InternalSystemMessageRow.tsx`)

struct ThreadInternalDeliveryCardView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.goatOpenFeedFile) private var openFeedFile
    let presentation: ThreadInternalDeliveryPresentation
    let timestampLabel: String
    let attachments: [ThreadMessageAttachment]
    let inlineAttachmentIDs: Set<String>
    let threadRef: GoatThreadRef?
    @State private var isExpanded = false

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var iconName: String {
        switch presentation.kind {
        case .crossThread: return "bubble.left.and.bubble.right"
        case .watchdog: return "exclamationmark.triangle"
        case .runtimeNote: return "arrow.clockwise"
        case .remoteReports, .decision, .systemNotice: return "info.circle"
        }
    }

    static func localizedTitle(for presentation: ThreadInternalDeliveryPresentation, locale: Locale) -> String {
        switch presentation.kind {
        case .crossThread:
            if let sender = presentation.senderLabel, !sender.isEmpty {
                return MobileFeatureL10n.formatString(.threadDeliverySentBy, locale: locale, sender)
            }
            return MobileFeatureL10n.string(.threadDeliveryCrossThread, locale: locale)
        case .watchdog:
            return MobileFeatureL10n.string(.threadDeliveryWatchdog, locale: locale)
        case .runtimeNote:
            return MobileFeatureL10n.string(.threadDeliveryRuntimeNote, locale: locale)
        case .remoteReports:
            return MobileFeatureL10n.string(.threadDeliveryReport, locale: locale)
        case .decision:
            return MobileFeatureL10n.string(.threadDeliveryDecision, locale: locale)
        case .systemNotice:
            return MobileFeatureL10n.string(.threadDeliverySystem, locale: locale)
        }
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 18, style: .continuous)
        let title = Self.localizedTitle(for: presentation, locale: effectiveLocale)
        let badge = presentation.watchdogCode?.replacingOccurrences(of: "_", with: " ")

        VStack(alignment: .leading, spacing: 0) {
            Button {
                withAnimation(.snappy(duration: 0.18)) {
                    isExpanded.toggle()
                }
            } label: {
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 8) {
                        Image(systemName: iconName)
                            .font(.system(size: 13, weight: .medium))
                            .foregroundStyle(palette.iconMuted.color)
                            .accessibilityHidden(true)
                        Text(title)
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                        if let badge, !badge.isEmpty {
                            Text(badge)
                                .font(.caption2.weight(.medium))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .lineLimit(1)
                                .padding(.horizontal, 8)
                                .padding(.vertical, 2)
                                .background(palette.recessedTray.color, in: Capsule())
                        }
                        Spacer(minLength: 0)
                        if !timestampLabel.isEmpty {
                            Text(timestampLabel)
                                .font(ThreadRNFeedStyle.footerTimestampFont)
                                .monospacedDigit()
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                        Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(palette.iconMuted.color)
                            .accessibilityHidden(true)
                    }
                    if !isExpanded, !presentation.summary.isEmpty {
                        Text(presentation.summary)
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(2)
                            .multilineTextAlignment(.leading)
                    }
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 10)
                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if isExpanded {
                VStack(alignment: .leading, spacing: 8) {
                    if !presentation.body.isEmpty {
                        ThreadMarkdownRendererView(
                            markdown: presentation.body,
                            isMutedProse: false,
                            insideBorderedSurface: true
                        )
                        .threadMessageAttachments(
                            attachments,
                            threadRef: threadRef,
                            inlineAttachmentIDs: inlineAttachmentIDs
                        )
                        .environment(\.genUiHost, GenUiHostActions(openFile: openFeedFile))
                    }
                }
                .padding(.horizontal, 14)
                .padding(.bottom, 12)
                .padding(.top, 2)
            }
        }
        .background(palette.card.color, in: shape)
        .overlay(
            shape.strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
