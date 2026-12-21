import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

// MARK: - Automation & Agent Fold Classifier (RN `ThreadAutomationMessageRow.tsx` & `AgentMessageFold.tsx`)

public enum ThreadFoldedPromptKind: String, Sendable, Equatable, Hashable {
    case automation
    case agent
}

public struct ThreadFoldedPromptPresentation: Sendable, Equatable, Hashable {
    public let kind: ThreadFoldedPromptKind
    public let summary: String
    public let body: String
    public let scheduledTaskId: String?
    public let extractedTaskTitle: String?

    public init(
        kind: ThreadFoldedPromptKind,
        summary: String,
        body: String,
        scheduledTaskId: String? = nil,
        extractedTaskTitle: String? = nil
    ) {
        self.kind = kind
        self.summary = summary
        self.body = body
        self.scheduledTaskId = scheduledTaskId
        self.extractedTaskTitle = extractedTaskTitle
    }
}

public enum ThreadAutomationMessageClassifier {
    private static let legacyPrefixRegex = try? NSRegularExpression(
        pattern: #"^\[Triggered by schedule task: ([^\r\n]+)\]\r?\n\r?\n"#
    )
    private static let legacyMessageIDRegex = try? NSRegularExpression(
        pattern: #"^scheduled-task-message:(.+):\d+:(?:scheduled|manual)$"#
    )
    private static let leadingRuntimeNoteRegex = try? NSRegularExpression(
        pattern: #"^\[GOAT runtime note:\s*([\s\S]*?)\](?:\s|$)"#
    )
    private static let legacyHourlyWatchdogPrefix = "[hourly watchdog tick"

    /// Extracts legacy scheduled task ID from `scheduled-task-message:<taskId>:<ts>:<scheduled|manual>`.
    public static func legacyScheduledTaskId(from rawID: String?) -> String? {
        guard let trimmed = rawID?.trimmingCharacters(in: .whitespacesAndNewlines),
              !trimmed.isEmpty,
              let regex = legacyMessageIDRegex,
              let match = regex.firstMatch(in: trimmed, range: NSRange(trimmed.startIndex..., in: trimmed)),
              match.numberOfRanges > 1,
              let range = Range(match.range(at: 1), in: trimmed) else {
            return nil
        }
        let extracted = String(trimmed[range]).trimmingCharacters(in: .whitespacesAndNewlines)
        return extracted.isEmpty ? nil : extracted
    }

    /// True when raw text begins with a legacy/replayed automation prompt envelope
    /// (`[Triggered by schedule task: ...]` or `[Hourly Watchdog Tick ...`).
    public static func matchesLegacyAutomationText(_ rawText: String) -> Bool {
        let trimmed = stripLeadingRuntimeNotes(rawText.trimmingCharacters(in: .whitespacesAndNewlines))
        guard !trimmed.isEmpty else { return false }
        if trimmed.hasPrefix("<remote_reports>")
            || ThreadPrWatchParser.parse(trimmed) != nil
            || ThreadBoardWakeParser.isBoardWakeText(trimmed) {
            return false
        }
        if let regex = legacyPrefixRegex,
           regex.firstMatch(in: trimmed, range: NSRange(trimmed.startIndex..., in: trimmed)) != nil {
            return true
        }
        if trimmed.lowercased().hasPrefix(legacyHourlyWatchdogPrefix) {
            return true
        }
        return false
    }

    /// Classifies an automation-originated message for RN-parity `ThreadAutomationMessageRow` rendering.
    public static func classifyAutomation(
        message: ThreadMessageItem,
        taskTitle: String? = nil
    ) -> ThreadFoldedPromptPresentation? {
        guard message.role == .user || message.role == .system else { return nil }
        guard ThreadRemoteReportsParser.parse(message.body) == nil,
              ThreadPrWatchParser.parse(message.body) == nil,
              !ThreadBoardWakeParser.isBoardWakeText(message.body) else {
            return nil
        }

        let explicitTaskID = message.scheduledTaskId?.trimmingCharacters(in: .whitespacesAndNewlines)
        let resolvedTaskID = (explicitTaskID?.isEmpty == false ? explicitTaskID : nil)
            ?? legacyScheduledTaskId(from: message.id)
        let isAutomation = message.inputAttribution == .automation
            || resolvedTaskID != nil
            || (message.role == .system && matchesLegacyAutomationText(message.body))
        guard isAutomation else { return nil }

        let (strippedBody, extractedTitle) = stripLegacyAutomationPrefix(from: message.body)
        let cleanBody = ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(strippedBody)
        let effectiveBody = cleanBody.isEmpty ? strippedBody : cleanBody
        let trimmedTaskTitle = taskTitle?.trimmingCharacters(in: .whitespacesAndNewlines)
        let summary: String
        if let trimmedTaskTitle, !trimmedTaskTitle.isEmpty {
            summary = trimmedTaskTitle
        } else if let extractedTitle, !extractedTitle.isEmpty {
            summary = extractedTitle
        } else {
            summary = firstSummaryLine(of: effectiveBody)
        }

        return ThreadFoldedPromptPresentation(
            kind: .automation,
            summary: summary,
            body: effectiveBody,
            scheduledTaskId: resolvedTaskID,
            extractedTaskTitle: extractedTitle
        )
    }

    /// Classifies a plain agent-originated prompt (excluding `<remote_reports>`, `PR watch`, `Board wake`,
    /// and `[GOAT: ...]` internal delivery envelopes which keep their dedicated cards).
    public static func classifyAgentFold(message: ThreadMessageItem) -> ThreadFoldedPromptPresentation? {
        guard message.inputAttribution == .agent,
              message.role == .system || message.role == .user else {
            return nil
        }
        guard ThreadRemoteReportsParser.parse(message.body) == nil,
              ThreadPrWatchParser.parse(message.body) == nil,
              !ThreadBoardWakeParser.isBoardWakeText(message.body),
              ThreadInternalDeliveryClassifier.classify(rawText: message.body, isSystemRole: true) == nil else {
            return nil
        }

        let cleanBody = ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(message.body)
        let effectiveBody = cleanBody.isEmpty ? message.body : cleanBody
        let summary = firstSummaryLine(of: effectiveBody)
        return ThreadFoldedPromptPresentation(
            kind: .agent,
            summary: summary,
            body: effectiveBody,
            scheduledTaskId: nil,
            extractedTaskTitle: nil
        )
    }

    /// Extracts the first non-empty line for collapsed 1-line preview matching RN `text.trim().split(/\r?\n/, 1)[0]`.
    public static func firstSummaryLine(of text: String) -> String {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "" }
        let normalized = trimmed
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
        return normalized
            .split(separator: "\n", maxSplits: 1, omittingEmptySubsequences: false)
            .first
            .map { $0.trimmingCharacters(in: .whitespaces) } ?? ""
    }

    private static func stripLegacyAutomationPrefix(from text: String) -> (body: String, title: String?) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let regex = legacyPrefixRegex,
              let match = regex.firstMatch(in: trimmed, range: NSRange(trimmed.startIndex..., in: trimmed)),
              let fullRange = Range(match.range, in: trimmed) else {
            return (text, nil)
        }
        let title: String?
        if match.numberOfRanges > 1, let titleRange = Range(match.range(at: 1), in: trimmed) {
            let candidate = String(trimmed[titleRange]).trimmingCharacters(in: .whitespacesAndNewlines)
            title = candidate.isEmpty ? nil : candidate
        } else {
            title = nil
        }
        let remainder = String(trimmed[fullRange.upperBound...])
        return (remainder.isEmpty ? trimmed : remainder, title)
    }

    private static func stripLeadingRuntimeNotes(_ text: String) -> String {
        var rest = text
        for _ in 0..<6 {
            guard let regex = leadingRuntimeNoteRegex,
                  let match = regex.firstMatch(in: rest, range: NSRange(rest.startIndex..., in: rest)),
                  let range = Range(match.range, in: rest) else {
                break
            }
            rest = String(rest[range.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        return rest
    }
}

// MARK: - RN-Parity Collapsible Automation / Agent Bubble (`ThreadAutomationMessageRow.tsx`)

public struct ThreadAutomationMessageRowView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.goatHaptics) private var haptics
    @Environment(\.goatActiveThreadRef) private var activeThreadRef
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    #if os(iOS)
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    #endif

    public let presentation: ThreadFoldedPromptPresentation
    public let timestampLabel: String
    public let attachments: [ThreadMessageAttachment]
    public let inlineAttachmentIDs: Set<String>
    private let externalExpanded: Binding<Bool>?
    private let onOpenAutomation: (() -> Void)?

    @State private var localExpanded = false
    @State private var didCopy = false

    public init(
        presentation: ThreadFoldedPromptPresentation,
        timestampLabel: String,
        attachments: [ThreadMessageAttachment] = [],
        inlineAttachmentIDs: Set<String> = [],
        expanded: Binding<Bool>? = nil,
        onOpenAutomation: (() -> Void)? = nil
    ) {
        self.presentation = presentation
        self.timestampLabel = timestampLabel
        self.attachments = attachments
        self.inlineAttachmentIDs = inlineAttachmentIDs
        self.externalExpanded = expanded
        self.onOpenAutomation = onOpenAutomation
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var isExpanded: Bool {
        externalExpanded?.wrappedValue ?? localExpanded
    }

    private var bubbleMaxWidthFraction: CGFloat {
        #if os(iOS)
        if horizontalSizeClass == .regular { return 0.85 }
        #endif
        return ThreadRNFeedStyle.userBubbleMaxWidthFraction
    }

    private var iconName: String {
        switch presentation.kind {
        case .automation: return "calendar.badge.clock"
        case .agent: return "bubble.left.and.bubble.right"
        }
    }

    private var openAutomationAction: (() -> Void)? {
        guard presentation.kind == .automation,
              let taskID = presentation.scheduledTaskId,
              !taskID.isEmpty else {
            return nil
        }
        if let onOpenAutomation { return onOpenAutomation }
        guard let navigator,
              navigator.canOpen(.settingsScheduledTasks),
              let page = GoatRoute.settingsPageRoute(.settingsScheduledTasks) else {
            return nil
        }
        return {
            _ = navigator.openSettings(page, returnToOriginTab: true)
        }
    }

    public nonisolated static func localizedBadgeLabel(kind: ThreadFoldedPromptKind, locale: Locale) -> String {
        let isKo = GoatSupportedLocale.resolve(from: locale) == .ko
        switch kind {
        case .automation:
            return isKo ? "자동화" : "Automation"
        case .agent:
            return isKo ? "다른 스레드 메시지" : "Message from another thread"
        }
    }

    public nonisolated static func localizedOpenAutomationLabel(locale: Locale) -> String {
        GoatSupportedLocale.resolve(from: locale) == .ko ? "자동화 열기" : "Open automation"
    }

    public var body: some View {
        let isKo = GoatSupportedLocale.resolve(from: effectiveLocale) == .ko
        let kindLabel = Self.localizedBadgeLabel(kind: presentation.kind, locale: effectiveLocale)
        let displayedSummary = presentation.summary.isEmpty ? kindLabel : presentation.summary
        let subtleIconColor = ThreadRNFeedStyle.footerIconSubtle(for: palette).color
        let metaColor = ThreadRNFeedStyle.footerSecondaryInk(for: palette).color

        VStack(alignment: .trailing, spacing: 4) {
            UserBubbleShrinkWrapLayout(
                maxWidthFraction: bubbleMaxWidthFraction,
                fallbackMaxWidth: ThreadRNFeedStyle.userBubbleFallbackMaxWidth
            ) {
                VStack(alignment: .leading, spacing: 0) {
                    Button(action: toggleExpansion) {
                        HStack(spacing: 6) {
                            Image(systemName: iconName)
                                .font(.system(size: 14, weight: .medium))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .accessibilityHidden(true)

                            if presentation.kind == .automation {
                                Text(kindLabel)
                                    .font(.system(size: 14, weight: .medium))
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .lineLimit(1)
                                    .fixedSize(horizontal: true, vertical: false)
                            }

                            Text(displayedSummary)
                                .font(.system(size: 14, weight: .regular))
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)
                                .truncationMode(.tail)
                                .layoutPriority(-1)

                            if isExpanded {
                                Spacer(minLength: 4)
                            }

                            Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                                .font(.system(size: 11, weight: .semibold))
                                .foregroundStyle(subtleIconColor)
                                .accessibilityHidden(true)
                        }
                        .frame(minHeight: 40)
                        .padding(.horizontal, 14)
                        .padding(.vertical, 8)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(
                        presentation.kind == .automation
                            ? "\(kindLabel): \(displayedSummary)"
                            : displayedSummary
                    )
                    .accessibilityHint(
                        isExpanded
                            ? (isKo ? "프롬프트를 숨기려면 이중 탭하세요." : "Double tap to hide the prompt.")
                            : (isKo ? "프롬프트를 보려면 이중 탭하세요." : "Double tap to show the prompt.")
                    )

                    if isExpanded {
                        VStack(alignment: .leading, spacing: 8) {
                            if !presentation.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                                ThreadMarkdownRendererView(
                                    markdown: presentation.body,
                                    isMutedProse: false,
                                    insideBorderedSurface: true
                                )
                                .threadMessageAttachments(
                                    attachments,
                                    threadRef: activeThreadRef,
                                    inlineAttachmentIDs: inlineAttachmentIDs
                                )
                                .environment(
                                    \.threadMessageImageGroup,
                                    presentation.body.contains("![") ? ThreadMarkdownImage.all(in: presentation.body) : []
                                )
                                .environment(\.genUiHost, nil)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 14)
                        .padding(.bottom, 10)
                    }
                }
                .background(ThreadRNFeedStyle.userBubble(for: palette).color)
                .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
            }

            if isExpanded {
                expandedFooter(metaColor: metaColor, iconColor: subtleIconColor, isKo: isKo)
            }
        }
        .frame(maxWidth: .infinity, alignment: .trailing)
        .task(id: didCopy) {
            guard didCopy else { return }
            try? await Task.sleep(for: .seconds(1.2))
            if !Task.isCancelled {
                didCopy = false
            }
        }
    }

    @ViewBuilder
    private func expandedFooter(metaColor: Color, iconColor: Color, isKo: Bool) -> some View {
        let openAction = openAutomationAction
        let hasTimestamp = !timestampLabel.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let hasCopyableText = !presentation.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty

        if openAction != nil || hasTimestamp || hasCopyableText {
            HStack(spacing: 8) {
                Spacer(minLength: 0)

                if let openAction {
                    Button {
                        (haptics ?? GoatHaptics.shared).selectionTick()
                        openAction()
                    } label: {
                        Text(Self.localizedOpenAutomationLabel(locale: effectiveLocale))
                            .font(ThreadRNFeedStyle.footerTimestampFont)
                            .foregroundStyle(metaColor)
                            .frame(minHeight: ThreadRNFeedStyle.messageFooterHeight)
                            .contentShape(Rectangle().inset(by: -6))
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(.isLink)
                }

                if hasTimestamp {
                    Text(timestampLabel)
                        .font(ThreadRNFeedStyle.footerTimestampFont)
                        .foregroundStyle(metaColor)
                        .goatTabularDigits()
                        .lineLimit(1)
                }

                if hasCopyableText {
                    Button {
                        copyToClipboard(presentation.body)
                        (haptics ?? GoatHaptics.shared).selectionTick()
                        didCopy = true
                    } label: {
                        Image(systemName: didCopy ? "checkmark" : "doc.on.doc")
                            .font(.system(size: ThreadRNFeedStyle.messageFooterIconSize, weight: .regular))
                            .foregroundStyle(iconColor)
                            .frame(width: 28, height: ThreadRNFeedStyle.messageFooterHeight)
                            .contentShape(Rectangle().inset(by: -7))
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(
                        didCopy
                            ? (isKo ? "메시지 복사됨" : "Copied message")
                            : (isKo ? "메시지 복사" : "Copy message")
                    )
                }
            }
            .padding(.trailing, 2)
            .frame(maxWidth: .infinity)
            .frame(minHeight: ThreadRNFeedStyle.messageFooterHeight)
        }
    }

    private func toggleExpansion() {
        (haptics ?? GoatHaptics.shared).selectionTick()
        withAnimation(.snappy(duration: 0.18)) {
            if let externalExpanded {
                externalExpanded.wrappedValue.toggle()
            } else {
                localExpanded.toggle()
            }
        }
    }

    private func copyToClipboard(_ value: String) {
        #if canImport(UIKit)
        UIPasteboard.general.string = value
        #elseif canImport(AppKit)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(value, forType: .string)
        #endif
    }
}
