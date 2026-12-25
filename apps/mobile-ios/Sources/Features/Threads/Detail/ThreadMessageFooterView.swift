import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

private struct ThreadMessageForkActionKey: EnvironmentKey {
    static let defaultValue: (@MainActor @Sendable () -> Void)? = nil
}

private struct ThreadMessageForkBusyKey: EnvironmentKey {
    static let defaultValue: Bool = false
}

private struct ThreadMessageEditQueuedActionKey: EnvironmentKey {
    static let defaultValue: (@MainActor @Sendable () -> Void)? = nil
}

private struct ThreadMessageCancelQueuedActionKey: EnvironmentKey {
    static let defaultValue: (@MainActor @Sendable () -> Void)? = nil
}

private struct ThreadMessagePromoteQueuedActionKey: EnvironmentKey {
    static let defaultValue: (@MainActor @Sendable () -> Void)? = nil
}

private struct ThreadMessageMoveQueuedUpActionKey: EnvironmentKey {
    static let defaultValue: (@MainActor @Sendable () -> Void)? = nil
}

private struct ThreadMessageMoveQueuedDownActionKey: EnvironmentKey {
    static let defaultValue: (@MainActor @Sendable () -> Void)? = nil
}

extension EnvironmentValues {
    var threadMessageForkAction: (@MainActor @Sendable () -> Void)? {
        get { self[ThreadMessageForkActionKey.self] }
        set { self[ThreadMessageForkActionKey.self] = newValue }
    }

    var threadMessageForkBusy: Bool {
        get { self[ThreadMessageForkBusyKey.self] }
        set { self[ThreadMessageForkBusyKey.self] = newValue }
    }

    var threadMessageEditQueuedAction: (@MainActor @Sendable () -> Void)? {
        get { self[ThreadMessageEditQueuedActionKey.self] }
        set { self[ThreadMessageEditQueuedActionKey.self] = newValue }
    }

    var threadMessageCancelQueuedAction: (@MainActor @Sendable () -> Void)? {
        get { self[ThreadMessageCancelQueuedActionKey.self] }
        set { self[ThreadMessageCancelQueuedActionKey.self] = newValue }
    }

    var threadMessagePromoteQueuedAction: (@MainActor @Sendable () -> Void)? {
        get { self[ThreadMessagePromoteQueuedActionKey.self] }
        set { self[ThreadMessagePromoteQueuedActionKey.self] = newValue }
    }

    var threadMessageMoveQueuedUpAction: (@MainActor @Sendable () -> Void)? {
        get { self[ThreadMessageMoveQueuedUpActionKey.self] }
        set { self[ThreadMessageMoveQueuedUpActionKey.self] = newValue }
    }

    var threadMessageMoveQueuedDownAction: (@MainActor @Sendable () -> Void)? {
        get { self[ThreadMessageMoveQueuedDownActionKey.self] }
        set { self[ThreadMessageMoveQueuedDownActionKey.self] = newValue }
    }
}

/// Quiet 1:1 RN `FeedMessageFooter` (`height: 30pt`): `13pt` icon-only actions (Copy, Fork, Read / Edit queued) +
/// `12pt` medium `tabular-nums` timestamp in secondary ink, trailing for user and leading for assistant.
struct ThreadMessageFooterView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatHaptics) private var haptics
    @Environment(\.threadMessageForkAction) private var forkAction
    @Environment(\.threadMessageForkBusy) private var isForkBusy
    @Environment(\.threadMessageEditQueuedAction) private var editQueuedAction
    @Environment(\.threadMessageCancelQueuedAction) private var cancelQueuedAction
    @Environment(\.threadMessagePromoteQueuedAction) private var promoteQueuedAction
    @Environment(\.threadMessageMoveQueuedUpAction) private var moveQueuedUpAction
    @Environment(\.threadMessageMoveQueuedDownAction) private var moveQueuedDownAction
    let alignment: HorizontalAlignment
    let copyText: String
    let timestampLabel: String
    /// The reply a Read button opens in the reader; nil hides the button (RN `canReadResponse`).
    var readText: String? = nil
    var steer: ThreadMessageSteer? = nil
    /// The ellipsis menu of a reply, between Read and the time.
    var more: AnyView? = nil
    @Environment(\.locale) private var locale
    @State private var didCopy: Bool = false
    @State private var isReading = false

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private func localized(_ english: GoatL10nSourceText) -> String { GoatL10n.sourceText(english, locale: effectiveLocale) }

    private var hasCopyableText: Bool {
        !copyText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private var hasTimestamp: Bool {
        !timestampLabel.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var body: some View {
        if hasCopyableText || hasTimestamp || steer != nil || more != nil || (alignment == .trailing && editQueuedAction != nil) || (alignment == .leading && forkAction != nil) {
            let iconColor = ThreadRNFeedStyle.footerIconSubtle(for: palette).color
            let metaColor = ThreadRNFeedStyle.footerSecondaryInk(for: palette).color

            HStack(spacing: 4) {
                if alignment == .trailing {
                    Spacer(minLength: 0)
                }

                if alignment == .trailing, let steer { ThreadSteerBadgeView(steer: steer) }

                // RN user row reads time, edit (when queued), then copy (`thread-feed/renderMessageEntry.tsx:527-583`).
                if alignment == .trailing, hasTimestamp {
                    timestamp(metaColor)
                }

                if alignment == .trailing, let editQueuedAction {
                    Button {
                        haptics?.selectionTick()
                        editQueuedAction()
                    } label: {
                        Image(systemName: "pencil")
                            .font(.system(size: ThreadRNFeedStyle.messageFooterIconSize, weight: .regular))
                            .foregroundStyle(iconColor)
                            .frame(width: 28, height: ThreadRNFeedStyle.messageFooterHeight)
                            .contentShape(Rectangle().inset(by: -7))
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(localized("Edit pending message"))
                    .contextMenu {
                        if let promoteQueuedAction {
                            Button(localized("Steer now"), systemImage: "arrow.turn.left.up") {
                                haptics?.selectionTick()
                                promoteQueuedAction()
                            }
                        }
                        if let moveQueuedUpAction {
                            Button(localized("Move up"), systemImage: "chevron.up") {
                                haptics?.selectionTick()
                                moveQueuedUpAction()
                            }
                        }
                        if let moveQueuedDownAction {
                            Button(localized("Move down"), systemImage: "chevron.down") {
                                haptics?.selectionTick()
                                moveQueuedDownAction()
                            }
                        }
                        if let cancelQueuedAction {
                            Button(localized("Cancel queued message"), systemImage: "trash", role: .destructive) {
                                haptics?.selectionTick()
                                cancelQueuedAction()
                            }
                        }
                    }
                }

                if hasCopyableText {
                    Button {
                        copyToClipboard(copyText)
                        // RN copies with a selection haptic (`CopyTextButton.tsx:6`, U3-38).
                        haptics?.selectionTick()
                        didCopy = true
                    } label: {
                        Image(systemName: didCopy ? "checkmark" : "doc.on.doc")
                            .font(.system(size: ThreadRNFeedStyle.messageFooterIconSize, weight: .regular))
                            .foregroundStyle(iconColor)
                            .frame(width: 28, height: ThreadRNFeedStyle.messageFooterHeight)
                            .contentShape(Rectangle().inset(by: -7))
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(didCopy ? localized("Copied message") : localized("Copy message"))
                    // A user prompt's copy button also offers "Copy prompt link" on long-press when the prompt fits
                    // (RN UserMessageCopyButton.tsx:30-45); tap still copies the text.
                    .contextMenu {
                        if alignment == .trailing, let link = ThreadPromptLink.link(forMessage: copyText) {
                            Button(localized("Copy prompt link"), systemImage: "link") {
                                copyToClipboard(link)
                                haptics?.selectionTick()
                            }
                        }
                        if alignment == .trailing, let cancelQueuedAction {
                            Button(localized("Cancel queued message"), systemImage: "trash", role: .destructive) {
                                haptics?.selectionTick()
                                cancelQueuedAction()
                            }
                        }
                    }
                }

                // RN order: copy, fork, read, time (`renderMessageEntry.tsx:650-681`).
                if alignment == .leading, let forkAction {
                    Button {
                        haptics?.selectionTick()
                        forkAction()
                    } label: {
                        Group {
                            if isForkBusy {
                                ProgressView()
                                    .controlSize(.mini)
                            } else {
                                Image(systemName: "arrow.triangle.branch")
                                    .font(.system(size: ThreadRNFeedStyle.messageFooterIconSize, weight: .regular))
                                    .foregroundStyle(iconColor)
                            }
                        }
                        .frame(width: 28, height: ThreadRNFeedStyle.messageFooterHeight)
                        .contentShape(Rectangle().inset(by: -7))
                    }
                    .buttonStyle(.plain)
                    .disabled(isForkBusy)
                    .accessibilityLabel(localized("Fork from this response"))
                }

                if let readText {
                    Button { isReading = true } label: {
                        Image(systemName: "book")
                            .font(.system(size: ThreadRNFeedStyle.messageFooterIconSize, weight: .regular))
                            .foregroundStyle(iconColor)
                            .frame(width: 28, height: ThreadRNFeedStyle.messageFooterHeight)
                            .contentShape(Rectangle().inset(by: -7))
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(localized("Read"))
                    .accessibilityHint(localized("Opens the response in a reader"))
                    .threadResponseReader(isPresented: $isReading, text: readText)
                }

                if let more { more }

                if alignment == .leading, hasTimestamp {
                    timestamp(metaColor)
                }

                if alignment == .leading {
                    Spacer(minLength: 0)
                }
            }
            .frame(maxWidth: .infinity)
            .frame(height: ThreadRNFeedStyle.messageFooterHeight)
            .task(id: didCopy) {
                guard didCopy else { return }
                try? await Task.sleep(for: .seconds(1.2))
                if !Task.isCancelled {
                    didCopy = false
                }
            }
        }
    }

    private func timestamp(_ color: Color) -> some View {
        Text(timestampLabel)
            .font(ThreadRNFeedStyle.footerTimestampFont)
            .foregroundStyle(color)
            .goatTabularDigits()
            .lineLimit(1)
    }

    private func copyToClipboard(_ value: String) {
        ThreadMessageClipboard.copy(value)
    }
}

/// Shared pasteboard helper for thread message footers and message menus.
enum ThreadMessageClipboard {
    static func copy(_ source: String) {
        let value = InlineMarkScanner.strip(source)
        #if canImport(UIKit)
        UIPasteboard.general.string = value
        #elseif canImport(AppKit)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(value, forType: .string)
        #endif
    }
}

/// The footer's time (RN `thread-feed/renderMessageEntry.tsx:80`, `messageTimestamp.ts:63-75`): a user message shows when it
/// was created and a reply when it was last updated; today's messages show the time only, earlier ones this year lead with the
/// month and day, older ones with the year too. A message the phone made itself shows its state ("Sending…", "Now"). A host's
/// worded time is never shown: with no date the footer shows none.
enum ThreadMessageTimestamp {
    static func label(
        for message: ThreadMessageItem, now: Date = Date(), calendar: Calendar = .current, locale: Locale = .current
    ) -> String {
        if let local = message.localTime { return local.label }
        let date = message.role == .user ? (message.createdAt ?? message.updatedAt) : (message.updatedAt ?? message.createdAt)
        guard let date else { return "" }
        return format(date, now: now, calendar: calendar, locale: locale)
    }

    static func format(_ date: Date, now: Date, calendar: Calendar, locale: Locale) -> String {
        let time = date.formatted(Date.FormatStyle(date: .omitted, time: .shortened, locale: locale, calendar: calendar, timeZone: calendar.timeZone))
        if calendar.isDate(date, inSameDayAs: now) { return time }
        var day = Date.FormatStyle(locale: locale, calendar: calendar, timeZone: calendar.timeZone).month(.defaultDigits).day(.defaultDigits)
        if calendar.component(.year, from: date) != calendar.component(.year, from: now) { day = day.year(.defaultDigits) }
        return "\(date.formatted(day)) \(time)"
    }
}
