import SwiftUI

// MARK: - Remote Report & Cross-Thread Target Resolution (RN `RemoteReportCard.tsx` parity)

public struct ThreadDeliveryResolvedTarget: Sendable, Equatable {
    /// Held thread title when known, else `nil` (callers fall back to `shortThreadIDLabel`).
    public let title: String?
    /// Canonical thread reference string passed to `goatOpenThreadReference` (`env::raw`, `goat2-remote:...`, or raw ID).
    public let openTargetID: String
    /// Resolved machine display name when available.
    public let machineName: String?

    public init(title: String?, openTargetID: String, machineName: String? = nil) {
        self.title = title
        self.openTargetID = openTargetID
        self.machineName = machineName
    }
}

public struct ThreadDeliveryContext: @unchecked Sendable {
    public let resolveThread: (@MainActor @Sendable (_ threadID: String, _ machine: String?) -> ThreadDeliveryResolvedTarget?)?
    public let boardID: String?
    public let openBoard: (() -> Void)?

    public init(
        resolveThread: (@MainActor @Sendable (_ threadID: String, _ machine: String?) -> ThreadDeliveryResolvedTarget?)? = nil,
        boardID: String? = nil,
        openBoard: (() -> Void)? = nil
    ) {
        self.resolveThread = resolveThread
        self.boardID = boardID
        self.openBoard = openBoard
    }
}

private struct ThreadDeliveryContextKey: EnvironmentKey {
    static let defaultValue: ThreadDeliveryContext? = nil
}

extension EnvironmentValues {
    var threadDeliveryContext: ThreadDeliveryContext? {
        get { self[ThreadDeliveryContextKey.self] }
        set { self[ThreadDeliveryContextKey.self] = newValue }
    }
}

/// Pure RN `remoteReportTarget` / `findRemoteReportSource` / `decodeRemoteMachineThreadId` parity resolver:
/// matches held threads across direct and relayed remote-machine IDs (`goat2-remote:<node>:<raw>`),
/// returning the real thread title and an unambiguous open target.
@MainActor
public enum ThreadDeliveryTargetResolver {
    public static func resolve(
        threadID rawThreadID: String?,
        machine rawMachine: String?,
        threads: [ThreadSummary],
        machines: [MachineSummary],
        currentEnvironmentID: String? = nil
    ) -> ThreadDeliveryResolvedTarget? {
        guard let rawThreadID else { return nil }
        let trimmedID = rawThreadID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedID.isEmpty else { return nil }
        let trimmedMachine = rawMachine?.trimmingCharacters(in: .whitespacesAndNewlines)
        let normalizedMachine = (trimmedMachine?.isEmpty == false) ? trimmedMachine : nil

        let matchedMachineID: String? = normalizedMachine.flatMap { hint in
            machines.first(where: { $0.id == hint || $0.name.caseInsensitiveCompare(hint) == .orderedSame })?.id
        }

        func matchesThreadID(_ thread: ThreadSummary) -> Bool {
            if thread.id == trimmedID { return true }
            let stripped = HostScopedThreadID.rawThreadID(from: thread.id)
            if stripped == trimmedID { return true }
            if let remote = WorkspaceViewModel.parseRemoteThreadComponents(stripped),
               remote.rawThreadID == trimmedID {
                return true
            }
            if let parsedInput = HostScopedThreadID.parse(trimmedID),
               stripped == parsedInput.threadID {
                return true
            }
            return false
        }

        func matchesMachine(_ thread: ThreadSummary, hint: String) -> Bool {
            if let matchedMachineID, thread.machineID == matchedMachineID { return true }
            if thread.machineID.caseInsensitiveCompare(hint) == .orderedSame { return true }
            if thread.machineName.caseInsensitiveCompare(hint) == .orderedSame { return true }
            let stripped = HostScopedThreadID.rawThreadID(from: thread.id)
            if let remote = WorkspaceViewModel.parseRemoteThreadComponents(stripped),
               remote.nodeID.caseInsensitiveCompare(hint) == .orderedSame {
                return true
            }
            // Handle formatted `"macbookpro2 (uuid)"` linked environment labels.
            let machineNameLower = thread.machineName.lowercased()
            let hintLower = hint.lowercased()
            if !machineNameLower.isEmpty && (hintLower.hasPrefix("\(machineNameLower) (") || hintLower.contains(thread.machineID.lowercased())) {
                return true
            }
            return false
        }

        let candidates = threads.filter(matchesThreadID)
        let chosen: ThreadSummary?
        if let hint = normalizedMachine {
            chosen = candidates.first(where: { matchesMachine($0, hint: hint) })
                ?? (candidates.count == 1 ? candidates.first : nil)
        } else if let currentEnv = currentEnvironmentID, !currentEnv.isEmpty {
            chosen = candidates.first(where: { $0.machineID == currentEnv })
                ?? (candidates.count == 1 ? candidates.first : nil)
        } else {
            chosen = candidates.count == 1 ? candidates.first : candidates.first
        }

        if let chosen {
            let cleanTitle = chosen.title.trimmingCharacters(in: .whitespacesAndNewlines)
            let resolvedMachineName = chosen.machineName.trimmingCharacters(in: .whitespacesAndNewlines)
            let openID: String
            if HostScopedThreadID.parse(chosen.id) != nil || chosen.machineID.isEmpty {
                openID = chosen.id
            } else {
                openID = HostScopedThreadID.format(environmentID: chosen.machineID, threadID: chosen.id)
            }
            return ThreadDeliveryResolvedTarget(
                title: cleanTitle.isEmpty ? nil : cleanTitle,
                openTargetID: openID,
                machineName: resolvedMachineName.isEmpty ? normalizedMachine : resolvedMachineName
            )
        }

        // Not currently held in workspace list: still allow direct open via resolved machine scope or raw thread ID.
        if let matchedMachineID {
            let scoped = HostScopedThreadID.parse(trimmedID) != nil
                ? trimmedID
                : HostScopedThreadID.format(environmentID: matchedMachineID, threadID: trimmedID)
            return ThreadDeliveryResolvedTarget(title: nil, openTargetID: scoped, machineName: normalizedMachine)
        }
        return ThreadDeliveryResolvedTarget(title: nil, openTargetID: trimmedID, machineName: normalizedMachine)
    }
}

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
    @Environment(\.goatOpenThreadReference) private var openThreadReference
    @Environment(\.threadDeliveryContext) private var deliveryContext
    let report: ThreadRemoteReport
    @State private var isExpanded = false

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var isKo: Bool {
        GoatSupportedLocale.resolve(from: effectiveLocale) == .ko
    }

    private var resolvedTarget: ThreadDeliveryResolvedTarget? {
        guard let threadID = report.threadID, !threadID.isEmpty else { return nil }
        if let resolved = deliveryContext?.resolveThread?(threadID, report.machine) {
            return resolved
        }
        return ThreadDeliveryResolvedTarget(title: nil, openTargetID: threadID, machineName: report.machine)
    }

    private var title: String {
        if let resolvedTitle = resolvedTarget?.title, !resolvedTitle.isEmpty {
            return resolvedTitle
        }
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

    private var canOpenSourceThread: Bool {
        openThreadReference != nil && resolvedTarget != nil
    }

    private func openSourceThread() {
        guard let target = resolvedTarget, let openThreadReference else { return }
        openThreadReference(target.openTargetID)
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 18, style: .continuous)
        let machineLabel = report.machine ?? resolvedTarget?.machineName

        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Circle()
                    .fill(statusColor)
                    .frame(width: 8, height: 8)
                    .accessibilityHidden(true)

                if canOpenSourceThread {
                    Button(action: openSourceThread) {
                        HStack(spacing: 4) {
                            Text(title)
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)
                            Image(systemName: "arrow.up.right")
                                .font(.system(size: 10, weight: .semibold))
                                .foregroundStyle(palette.iconMuted.color)
                                .accessibilityHidden(true)
                        }
                        .frame(minHeight: 32)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(isKo ? "\(title) 열기" : "Open \(title)")
                } else {
                    Text(title)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                }

                if let machine = machineLabel, !machine.isEmpty, machine != title {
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

                Spacer(minLength: 4)

                Button {
                    withAnimation(.snappy(duration: 0.18)) { isExpanded.toggle() }
                } label: {
                    Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                        .frame(width: 32, height: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(isExpanded ? (isKo ? "리포트 접기" : "Hide report") : (isKo ? "리포트 펼치기" : "Show report"))
            }
            .padding(.leading, 14)
            .padding(.trailing, 8)
            .padding(.top, 4)

            if !isExpanded, !report.preview.isEmpty {
                Button {
                    withAnimation(.snappy(duration: 0.18)) { isExpanded.toggle() }
                } label: {
                    Text(report.preview)
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(2)
                        .multilineTextAlignment(.leading)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 14)
                        .padding(.bottom, 10)
                        .padding(.top, 2)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            } else if !isExpanded {
                Spacer().frame(height: 6)
            }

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
                    HStack(spacing: 12) {
                        if report.observedByGoat {
                            Text(MobileFeatureL10n.string(.remoteReportObservedByGoat, locale: effectiveLocale))
                                .font(.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                        if canOpenSourceThread {
                            Button(action: openSourceThread) {
                                HStack(spacing: 4) {
                                    Text(isKo ? "스레드 열기" : "Open thread")
                                        .font(.caption.weight(.medium))
                                        .foregroundStyle(palette.foreground.color)
                                    Image(systemName: "arrow.up.right")
                                        .font(.system(size: 10, weight: .medium))
                                        .foregroundStyle(palette.iconMuted.color)
                                        .accessibilityHidden(true)
                                }
                                .frame(minHeight: 32)
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }
                .padding(.horizontal, 14)
                .padding(.bottom, 12)
                .padding(.top, 4)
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
    @Environment(\.goatOpenThreadReference) private var openThreadReference
    @Environment(\.threadDeliveryContext) private var deliveryContext
    let presentation: ThreadInternalDeliveryPresentation
    let timestampLabel: String
    let attachments: [ThreadMessageAttachment]
    let inlineAttachmentIDs: Set<String>
    let threadRef: GoatThreadRef?
    private let externalExpanded: Binding<Bool>?
    @State private var localExpanded = false

    init(
        presentation: ThreadInternalDeliveryPresentation,
        timestampLabel: String,
        attachments: [ThreadMessageAttachment],
        inlineAttachmentIDs: Set<String>,
        threadRef: GoatThreadRef?,
        expanded: Binding<Bool>? = nil
    ) {
        self.presentation = presentation
        self.timestampLabel = timestampLabel
        self.attachments = attachments
        self.inlineAttachmentIDs = inlineAttachmentIDs
        self.threadRef = threadRef
        self.externalExpanded = expanded
    }

    private var isExpanded: Bool {
        externalExpanded?.wrappedValue ?? localExpanded
    }

    private func toggleExpanded() {
        withAnimation(.snappy(duration: 0.18)) {
            if let externalExpanded {
                externalExpanded.wrappedValue.toggle()
            } else {
                localExpanded.toggle()
            }
        }
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var isKo: Bool {
        GoatSupportedLocale.resolve(from: effectiveLocale) == .ko
    }

    private var resolvedSourceTarget: ThreadDeliveryResolvedTarget? {
        guard let threadID = presentation.senderThreadID, !threadID.isEmpty else { return nil }
        if let resolved = deliveryContext?.resolveThread?(threadID, presentation.senderMachine) {
            return resolved
        }
        return ThreadDeliveryResolvedTarget(title: nil, openTargetID: threadID, machineName: presentation.senderMachine)
    }

    private var canOpenSourceThread: Bool {
        openThreadReference != nil && resolvedSourceTarget != nil
    }

    private func openSourceThread() {
        guard let target = resolvedSourceTarget, let openThreadReference else { return }
        openThreadReference(target.openTargetID)
    }

    private var iconName: String {
        switch presentation.kind {
        case .crossThread: return "bubble.left.and.bubble.right"
        case .watchdog: return "exclamationmark.triangle"
        case .runtimeNote: return "arrow.clockwise"
        case .prWatch: return "arrow.triangle.pull"
        case .boardWake: return "square.grid.2x2"
        case .remoteReports, .decision, .systemNotice: return "info.circle"
        }
    }

    static func localizedTitle(
        for presentation: ThreadInternalDeliveryPresentation,
        resolvedTitle: String? = nil,
        locale: Locale
    ) -> String {
        let isKo = GoatSupportedLocale.resolve(from: locale) == .ko
        switch presentation.kind {
        case .crossThread:
            if let resolvedTitle, !resolvedTitle.isEmpty {
                return MobileFeatureL10n.formatString(.threadDeliverySentBy, locale: locale, resolvedTitle)
            }
            if let sender = presentation.senderLabel, !sender.isEmpty {
                return MobileFeatureL10n.formatString(.threadDeliverySentBy, locale: locale, sender)
            }
            return MobileFeatureL10n.string(.threadDeliveryCrossThread, locale: locale)
        case .watchdog: return MobileFeatureL10n.string(.threadDeliveryWatchdog, locale: locale)
        case .runtimeNote: return MobileFeatureL10n.string(.threadDeliveryRuntimeNote, locale: locale)
        case .prWatch: return isKo ? "PR 업데이트" : "PR update"
        case .boardWake: return isKo ? "보드 업데이트" : "Board update"
        case .remoteReports: return MobileFeatureL10n.string(.threadDeliveryReport, locale: locale)
        case .decision: return MobileFeatureL10n.string(.threadDeliveryDecision, locale: locale)
        case .systemNotice: return MobileFeatureL10n.string(.threadDeliverySystem, locale: locale)
        }
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 18, style: .continuous)
        let title = Self.localizedTitle(
            for: presentation,
            resolvedTitle: resolvedSourceTarget?.title,
            locale: effectiveLocale
        )
        let badge = presentation.watchdogCode?.replacingOccurrences(of: "_", with: " ")

        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: iconName)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)

                if canOpenSourceThread {
                    Button(action: openSourceThread) {
                        HStack(spacing: 4) {
                            Text(title)
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)
                            Image(systemName: "arrow.up.right")
                                .font(.system(size: 10, weight: .semibold))
                                .foregroundStyle(palette.iconMuted.color)
                                .accessibilityHidden(true)
                        }
                        .frame(minHeight: 32)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(isKo ? "\(title) 열기" : "Open \(title)")
                } else {
                    Text(title)
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                }

                if let badge, !badge.isEmpty {
                    Text(badge)
                        .font(.caption2.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 2)
                        .background(palette.recessedTray.color, in: Capsule())
                }
                Spacer(minLength: 4)
                if !timestampLabel.isEmpty {
                    Text(timestampLabel)
                        .font(ThreadRNFeedStyle.footerTimestampFont)
                        .monospacedDigit()
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                Button {
                    toggleExpanded()
                } label: {
                    Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                        .frame(width: 32, height: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
            .padding(.leading, 14)
            .padding(.trailing, 8)
            .padding(.top, 4)

            if !isExpanded, !presentation.summary.isEmpty {
                Button {
                    toggleExpanded()
                } label: {
                    Text(presentation.summary)
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(2)
                        .multilineTextAlignment(.leading)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 14)
                        .padding(.bottom, 10)
                        .padding(.top, 2)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            } else if !isExpanded {
                Spacer().frame(height: 6)
            }

            if isExpanded {
                let hasVisibleAttachments = !SentMediaPresentation.visible(attachments, inline: inlineAttachmentIDs).isEmpty
                VStack(alignment: .leading, spacing: 8) {
                    if hasVisibleAttachments {
                        ThreadMessageAttachmentsView(
                            attachments: attachments,
                            threadRef: threadRef,
                            inlineAttachmentIDs: inlineAttachmentIDs
                        )
                    }
                    if !presentation.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                        ThreadMarkdownRendererView(
                            markdown: presentation.body,
                            isMutedProse: false,
                            insideBorderedSurface: true
                        )
                        .environment(\.genUiHost, GenUiHostActions(openFile: openFeedFile))
                    }
                    if canOpenSourceThread {
                        Button(action: openSourceThread) {
                            HStack(spacing: 4) {
                                Text(isKo ? "스레드 열기" : "Open thread")
                                    .font(.caption.weight(.medium))
                                    .foregroundStyle(palette.foreground.color)
                                Image(systemName: "arrow.up.right")
                                    .font(.system(size: 10, weight: .medium))
                                    .foregroundStyle(palette.iconMuted.color)
                                    .accessibilityHidden(true)
                            }
                            .frame(minHeight: 32)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(.horizontal, 14)
                .padding(.bottom, 12)
                .padding(.top, 4)
            }
        }
        .background(palette.card.color, in: shape)
        .overlay(
            shape.strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
