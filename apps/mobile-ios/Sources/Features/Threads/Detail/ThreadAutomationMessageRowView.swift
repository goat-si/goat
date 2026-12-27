import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

// MARK: - Automation & Plain-Agent Delivery Classifier (RN `ThreadAutomationMessageRow.tsx` & `renderMessageEntry.tsx`)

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
    private static let gateScriptTagRegex = try? NSRegularExpression(
        pattern: #"</?gate-script-output-[A-Za-z0-9_-]+>"#,
        options: [.caseInsensitive]
    )
    private static let gateScriptUntrustedLineRegex = try? NSRegularExpression(
        pattern: #"(?im)^[ \t]*\[Untrusted output from gate_script pre-check[^\r\n]*\][ \t]*$"#
    )
    private static let legacyHourlyWatchdogPrefix = "[hourly watchdog tick"
    private static let gateScriptWokePrefix = "[0-token gate woke]"
    private static let gateScriptUntrustedMarker = "[untrusted output from gate_script pre-check"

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

    /// True when raw text matches a legacy/replayed automation prompt envelope or a 0-token
    /// `gate_script` scheduled task wake (`[Triggered by schedule task: ...]`, `[Hourly Watchdog Tick ...]`,
    /// `[0-token gate woke]`, `[Untrusted output from gate_script pre-check`, `<gate-script-output-...>`).
    public static func matchesLegacyAutomationText(_ rawText: String) -> Bool {
        let trimmed = stripLeadingRuntimeNotes(rawText.trimmingCharacters(in: .whitespacesAndNewlines))
        guard !trimmed.isEmpty else { return false }
        if ThreadInternalDeliveryClassifier.hasHostEnvelopePrefix(trimmed) {
            return false
        }
        if let regex = legacyPrefixRegex,
           regex.firstMatch(in: trimmed, range: NSRange(trimmed.startIndex..., in: trimmed)) != nil {
            return true
        }
        let lower = trimmed.lowercased()
        if lower.hasPrefix(legacyHourlyWatchdogPrefix)
            || lower.hasPrefix(gateScriptWokePrefix)
            || lower.contains(gateScriptUntrustedMarker) {
            return true
        }
        if let tagRegex = gateScriptTagRegex,
           tagRegex.firstMatch(in: trimmed, range: NSRange(trimmed.startIndex..., in: trimmed)) != nil {
            return true
        }
        return false
    }

    /// Resolves a scheduled task's human-readable title from the cached Rust settings suite store
    /// without blocking on network I/O (matching RN `tasks.data?.tasks.find((t) => t.id === scheduledTaskId)?.title`).
    public static func cachedScheduledTaskTitle(
        taskID: String?,
        environmentID: String?,
        store: RustSettingsSuiteStore = .shared
    ) -> String? {
        guard let taskID = taskID?.trimmingCharacters(in: .whitespacesAndNewlines), !taskID.isEmpty,
              let envID = environmentID?.trimmingCharacters(in: .whitespacesAndNewlines), !envID.isEmpty,
              let envelope = try? store.snapshotSectionJSON(environmentID: envID, section: .scheduledTasks) else {
            return nil
        }
        return scheduledTaskTitle(taskID: taskID, in: envelope.payloadJSON)
    }

    /// The Rust core keeps the tasks by their ID (`ScheduledTasksDomainState`), the host sends them as a list.
    static func scheduledTaskTitle(taskID: String, in payloadJSON: String) -> String? {
        guard let root = try? JSONSerialization.jsonObject(with: Data(payloadJSON.utf8)) as? [String: Any] else { return nil }
        let payload = (root["data"] as? [String: Any]) ?? root
        if let row = (payload["tasks"] as? [String: Any])?[taskID] as? [String: Any] {
            return (row["title"] as? String)?.trimmedNonEmpty
        }
        let rows = (payload["scheduledTasks"] as? [[String: Any]])
            ?? (payload["tasks"] as? [[String: Any]])
            ?? (root["scheduledTasks"] as? [[String: Any]])
            ?? (root["tasks"] as? [[String: Any]])
            ?? []
        for row in rows {
            let rowID = ((row["scheduledTaskId"] as? String) ?? (row["id"] as? String) ?? "")
                .trimmingCharacters(in: .whitespacesAndNewlines)
            guard rowID == taskID else { continue }
            if let title = (row["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !title.isEmpty {
                return title
            }
        }
        return nil
    }

    /// Classifies an automation-originated message for RN-parity `ThreadAutomationMessageRow` rendering.
    public static func classifyAutomation(
        message: ThreadMessageItem,
        taskTitle: String? = nil
    ) -> ThreadFoldedPromptPresentation? {
        guard message.role == .user || message.role == .system else { return nil }
        guard ThreadRemoteReportsParser.parse(message.body) == nil else {
            return nil
        }
        // Only defer PR watch / Board wake on `.system` messages where `ThreadMessageCardView` routes them
        // to dedicated cards; an explicit `.user` automation prompt must never fall through to an unfolded bubble.
        if message.role == .system,
           (ThreadPrWatchParser.parse(message.body) != nil || ThreadBoardWakeParser.isBoardWakeText(message.body)) {
            return nil
        }

        let explicitTaskID = message.scheduledTaskId?.trimmingCharacters(in: .whitespacesAndNewlines)
        let resolvedTaskID = (explicitTaskID?.isEmpty == false ? explicitTaskID : nil)
            ?? legacyScheduledTaskId(from: message.id)
        let isAutomation = message.inputAttribution == .automation
            || resolvedTaskID != nil
            || (message.role == .system && message.inputAttribution != .agent && matchesLegacyAutomationText(message.body))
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
            let cleanedForSummary = cleanGateScriptTagsForSummary(effectiveBody)
            let candidate = cleanedForSummary.isEmpty ? effectiveBody : cleanedForSummary
            summary = firstSummaryLine(of: candidate)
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
    /// and `[GOAT: ...]` internal delivery envelopes which keep their dedicated classifiers) into a left-aligned
    /// neutral recessed `ThreadInternalDeliveryPresentation` matching RN `renderMessageEntry.tsx:236-273`
    /// (`InternalSystemMessageRow` with `kind: "cross_thread"` — NEVER a right-aligned user bubble).
    public static func classifyAgentDelivery(message: ThreadMessageItem, senderBot: CrossThreadBot? = nil) -> ThreadInternalDeliveryPresentation? {
        guard message.inputAttribution == .agent,
              message.role == .system || message.role == .user else {
            return nil
        }
        let baseDelivery = ThreadInternalDeliveryClassifier.classify(rawText: message.body, isSystemRole: true)
        guard ThreadRemoteReportsParser.parse(message.body) == nil,
              ThreadPrWatchParser.parse(message.body) == nil,
              !ThreadBoardWakeParser.isBoardWakeText(message.body),
              baseDelivery == nil || baseDelivery?.kind == .systemNotice else {
            return nil
        }

        let strippedNotes = stripLeadingRuntimeNotes(message.body.trimmingCharacters(in: .whitespacesAndNewlines))
        let candidate = strippedNotes.isEmpty ? message.body : strippedNotes
        let cleanBody = ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(candidate)
        let effectiveBody = cleanBody.isEmpty ? candidate : cleanBody
        let summary = firstSummaryLine(of: effectiveBody)
        return ThreadInternalDeliveryPresentation(
            kind: .crossThread,
            summary: summary,
            body: effectiveBody
        ).recorded(sender: message.senderThreadID, bot: senderBot)
    }

    /// Returns the lifted `ThreadFeedState.disclosure.expandedWorkRowIDs` key matching RN
    /// (`"automation:<id>"` or `"internal:<id>"`), or `nil` for non-folded messages and dedicated
    /// `<remote_reports>` / `PR watch` / `Board wake` cards.
    public static func foldedRowKey(for message: ThreadMessageItem) -> String? {
        if (message.role == .system || message.role == .user),
           ThreadRemoteReportsParser.parse(message.body) != nil {
            return nil
        }
        if message.role == .system,
           (ThreadPrWatchParser.parse(message.body) != nil || ThreadBoardWakeParser.isBoardWakeText(message.body)) {
            return nil
        }
        if classifyAutomation(message: message) != nil {
            return "automation:\(message.id)"
        }
        if ThreadInternalDeliveryClassifier.classify(message: message) != nil
            || classifyAgentDelivery(message: message) != nil {
            return "internal:\(message.id)"
        }
        return nil
    }

    /// Strips raw `<gate-script-output-<nonce>>` / `</gate-script-output-<nonce>>` wrapper tags and
    /// `[Untrusted output from gate_script pre-check...]` boilerplate lines for collapsed 1-line previews
    /// while leaving the full expanded body intact.
    public static func cleanGateScriptTagsForSummary(_ text: String) -> String {
        let normalized = text
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
        var cleaned = normalized
        if let untrustedRegex = gateScriptUntrustedLineRegex {
            cleaned = untrustedRegex.stringByReplacingMatches(
                in: cleaned,
                range: NSRange(cleaned.startIndex..., in: cleaned),
                withTemplate: ""
            )
        }
        if let tagRegex = gateScriptTagRegex {
            cleaned = tagRegex.stringByReplacingMatches(
                in: cleaned,
                range: NSRange(cleaned.startIndex..., in: cleaned),
                withTemplate: ""
            )
        }
        return cleaned.trimmingCharacters(in: .whitespacesAndNewlines)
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
        let withoutRuntimeNotes = stripLeadingRuntimeNotes(trimmed)
        let candidate = withoutRuntimeNotes.isEmpty ? trimmed : withoutRuntimeNotes
        guard let regex = legacyPrefixRegex,
              let match = regex.firstMatch(in: candidate, range: NSRange(candidate.startIndex..., in: candidate)),
              let fullRange = Range(match.range, in: candidate) else {
            return (candidate.isEmpty ? text : candidate, nil)
        }
        let title: String?
        if match.numberOfRanges > 1, let titleRange = Range(match.range(at: 1), in: candidate) {
            let extracted = String(candidate[titleRange]).trimmingCharacters(in: .whitespacesAndNewlines)
            title = extracted.isEmpty ? nil : extracted
        } else {
            title = nil
        }
        let remainder = String(candidate[fullRange.upperBound...])
        return (remainder.isEmpty ? candidate : remainder, title)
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

// MARK: - RN-Parity Collapsible Automation Bubble (`ThreadAutomationMessageRow.tsx`)

public struct ThreadAutomationMessageRowView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.goatHaptics) private var haptics
    @Environment(\.goatActiveThreadRef) private var activeThreadRef
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    #if os(iOS)
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    #endif
    @ScaledMetric(relativeTo: .subheadline) private var iconSize: CGFloat = 14
    @ScaledMetric(relativeTo: .caption) private var chevronSize: CGFloat = 11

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
        switch kind {
        case .automation:
            return GoatL10n.sourceText("Automation", locale: locale)
        case .agent:
            return GoatL10n.sourceText("Message from another thread", locale: locale)
        }
    }

    public nonisolated static func localizedOpenAutomationLabel(locale: Locale) -> String {
        GoatL10n.sourceText("Open automation", locale: locale)
    }

    public var body: some View {
        let kindLabel = Self.localizedBadgeLabel(kind: presentation.kind, locale: effectiveLocale)
        let visibleAttachments = SentMediaPresentation.visible(attachments, inline: inlineAttachmentIDs)
        let trimmedBody = presentation.body.trimmingCharacters(in: .whitespacesAndNewlines)
        let hasBody = !trimmedBody.isEmpty
        let hasAttachments = !visibleAttachments.isEmpty
        let attachmentFallbackSummary: String = {
            guard hasAttachments else { return "" }
            return visibleAttachments.count == 1
                ? GoatL10n.sourceText("1 attachment", locale: effectiveLocale)
                : GoatL10n.sourceText("\(visibleAttachments.count) attachments", locale: effectiveLocale)
        }()
        let summaryText = presentation.summary.isEmpty ? attachmentFallbackSummary : presentation.summary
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
                            Image(systemName: "calendar.badge.clock")
                                .font(.system(size: iconSize, weight: .medium))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .accessibilityHidden(true)

                            Text(kindLabel)
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .lineLimit(1)
                                .fixedSize(horizontal: true, vertical: false)

                            if !summaryText.isEmpty {
                                Text(summaryText)
                                    .font(.subheadline)
                                    .foregroundStyle(palette.foreground.color)
                                    .lineLimit(1)
                                    .truncationMode(.tail)
                                    .layoutPriority(-1)
                            }

                            if isExpanded {
                                Spacer(minLength: 4)
                            }

                            Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                                .font(.system(size: chevronSize, weight: .semibold))
                                .foregroundStyle(subtleIconColor)
                                .accessibilityHidden(true)
                        }
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .padding(.horizontal, 14)
                        .padding(.vertical, 6)
                        .contentShape(Rectangle().inset(by: -4))
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(summaryText.isEmpty ? kindLabel : "\(kindLabel): \(summaryText)")
                    .accessibilityValue(
                        isExpanded
                            ? GoatL10n.sourceText("Expanded", locale: effectiveLocale)
                            : GoatL10n.sourceText("Collapsed", locale: effectiveLocale)
                    )
                    .accessibilityHint(
                        isExpanded
                            ? GoatL10n.sourceText("Double tap to hide the prompt.", locale: effectiveLocale)
                            : GoatL10n.sourceText("Double tap to show the prompt.", locale: effectiveLocale)
                    )

                    if isExpanded, hasBody || hasAttachments {
                        VStack(alignment: .leading, spacing: 8) {
                            if hasAttachments {
                                ThreadMessageAttachmentsView(
                                    attachments: attachments,
                                    threadRef: activeThreadRef,
                                    inlineAttachmentIDs: inlineAttachmentIDs
                                )
                            }
                            if hasBody {
                                ThreadMarkdownRendererView(
                                    markdown: presentation.body,
                                    isMutedProse: false,
                                    insideBorderedSurface: true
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
                expandedFooter(metaColor: metaColor, iconColor: subtleIconColor)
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
    private func expandedFooter(metaColor: Color, iconColor: Color) -> some View {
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
                        copyToClipboard(InlineMarkScanner.strip(presentation.body))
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
                            ? GoatL10n.sourceText("Copied message", locale: effectiveLocale)
                            : GoatL10n.sourceText("Copy message", locale: effectiveLocale)
                    )
                    .contextMenu {
                        if let link = ThreadPromptLink.link(forMessage: presentation.body) {
                            Button(GoatL10n.sourceText("Copy prompt link", locale: effectiveLocale), systemImage: "link") {
                                copyToClipboard(link)
                                (haptics ?? GoatHaptics.shared).selectionTick()
                            }
                        }
                    }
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
