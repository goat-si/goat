import SwiftUI

/// RN `ThreadListV2Section`: a small label and a hairline, with a chevron when it toggles a shelf.
struct ThreadListSectionLabel: View {
    @Environment(\.goatPalette) private var palette
    let label: String
    var snoozedTone = false
    var expanded: Bool?

    var body: some View {
        HStack(spacing: 10) {
            Text(label)
                .font(.caption.weight(.medium))
                .foregroundStyle(snoozedTone ? palette.foreground.color.opacity(0.8) : palette.iconMuted.color)
                .lineLimit(1)
            Rectangle()
                .fill(snoozedTone ? palette.primary.color.opacity(0.2) : palette.border.color)
                .frame(height: GoatTokens.Layout.borderWidth)
            if let expanded {
                Image(systemName: "chevron.down")
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(snoozedTone ? palette.iconMuted.color : palette.foregroundMuted.color)
                    .rotationEffect(.degrees(expanded ? 180 : 0))
                    .accessibilityHidden(true)
            }
        }
        .padding(.horizontal, 20)
        .padding(.top, expanded == nil ? 16 : 4)
        .padding(.bottom, expanded == nil ? 6 : 0)
        .frame(minHeight: expanded == nil ? nil : GoatTokens.Layout.minTouchTarget)
    }
}

/// RN's Priority menu (`thread-list-v2-priority-header.tsx:75-88`): both actions always listed, each disabled while
/// it cannot run.
enum ThreadListPriorityMenu {
    struct Entry: Equatable {
        let id: String
        let title: String
        let systemImage: String
        let disabled: Bool
    }

    /// "Mark all as read" in Korean is Web's (`ux.sidebar.markAllRead`). Web and RN have "Clear read threads" in English only.
    static func entries(canMarkAllRead: Bool, canClearRead: Bool, locale: Locale = GoatL10n.activeLocale) -> [Entry] {
        return [
            Entry(id: "mark-all-read", title: GoatL10n.sourceText("Mark all as read", ko: "모두 읽음으로 표시", locale: locale), systemImage: "envelope.open", disabled: !canMarkAllRead),
            Entry(id: "clear-read", title: GoatL10n.sourceText("Clear read threads", ko: "읽은 스레드 치우기", locale: locale), systemImage: "checkmark", disabled: !canClearRead),
        ]
    }
}

/// RN `ThreadListV2PriorityHeader`: "Priority (n)" with Mark all as read and Clear read threads.
struct ThreadListPriorityHeader: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let count: Int
    let canMarkAllRead: Bool
    let canClearRead: Bool
    let onMarkAllRead: () -> Void
    let onClearRead: () -> Void
    var sort: Binding<ThreadListSort>?, byProject: Binding<Bool>?

    static func localizedHeaderTitle(count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        let base = MobileFeatureL10n.string(.threadsPriority, locale: locale)
        return "\(base) (\(count))"
    }

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let priorityTitle = MobileFeatureL10n.string(.threadsPriority, locale: effectiveLocale)
        HStack(spacing: 6) {
            ThreadListSectionLabel(label: Self.localizedHeaderTitle(count: count, locale: effectiveLocale))
                .padding(.trailing, -20)
            Menu {
                // RN titles the menu "Priority" (`thread-list-v2-priority-header.tsx:95-99`).
                Section(priorityTitle) {
                    ForEach(ThreadListPriorityMenu.entries(canMarkAllRead: canMarkAllRead, canClearRead: canClearRead, locale: effectiveLocale),
                            id: \.id) { entry in
                        Button(entry.title, systemImage: entry.systemImage) {
                            entry.id == "mark-all-read" ? onMarkAllRead() : onClearRead()
                        }
                        .disabled(entry.disabled)
                    }
                }
                if let sort { ThreadListOrganizeChoices(locale: effectiveLocale, sort: sort, byProject: byProject) }
            } label: {
                Image(systemName: "ellipsis")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(palette.foregroundMuted.color)
                    // The label's line is 5pt under the middle of this header (16pt above it, 6pt below).
                    .offset(y: 5)
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
            }
            // In a List row a default-styled control takes taps on the whole row; RN opens the menu only from the
            // ellipsis (`thread-list-v2-priority-header.tsx:100-114`).
            .menuStyle(.button)
            .buttonStyle(.borderless)
            .accessibilityLabel(GoatL10n.sourceText("Priority actions", ko: "우선순위 작업", locale: effectiveLocale))
            .padding(.trailing, 8)
        }
    }
}

/// RN shelf header (`thread-list-v2-shelf-header.tsx:48-67`): "X" expanded, "X (n)" collapsed.
struct ThreadListShelfHeader: View {
    @Environment(\.locale) private var locale
    let shelf: ThreadListShelf
    let count: Int
    /// More threads may belong here than the phone holds yet.
    var isAtLeast = false
    let expanded: Bool
    let onToggle: () -> Void

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let title = shelf.localizedTitle(locale: effectiveLocale)
        Button(action: onToggle) {
            // Web shows this shelf's number open and closed.
            ThreadListSectionLabel(label: shelf == .settled ? "\(title) \(count)\(isAtLeast ? "+" : "")" : expanded ? title : "\(title) (\(count))",
                                   snoozedTone: shelf == .snoozed, expanded: expanded)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(shelf.countLabel(count, isAtLeast: isAtLeast, locale: effectiveLocale))
        .accessibilityHint(shelf.toggleHint(expanded: expanded, locale: effectiveLocale))
        .accessibilityAddTraits(.isButton)
    }
}

/// RN `ThreadListV2ShowMoreRow` (`thread-list-v2-group-rows.tsx:120-147`): dashed "Show more ({count})", "Loading" or
/// "Load failed · Retry", then "Show less".
struct ThreadListPagingRow: View {
    @Environment(\.goatPalette) private var palette
    let paging: ThreadListPaging
    let onMore: () -> Void
    let onLess: () -> Void

    var body: some View {
        VStack(spacing: 8) {
            if let label = paging.label {
                button(label, trailing: paging.remainingLabel, busy: paging.loading, action: onMore)
                    .accessibilityHint(
                        paging.loading || paging.failed ? ""
                            : (paging.hidden > 0
                                ? GoatL10n.sourceText("Show \(min(paging.hidden, ThreadListPartition.pageCount)) more")
                                : GoatL10n.sourceText("Show more"))
                    )
            }
            if paging.canShowLess { button(GoatL10n.sourceText("Show less"), trailing: nil, busy: false, action: onLess) }
        }
        .padding(.horizontal, 16)
        .padding(.top, 8)
    }

    private func button(_ title: String, trailing: String?, busy: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 12) {
                Text(title)
                if let trailing {
                    Spacer(minLength: 0)
                    Text(trailing).monospacedDigit()
                }
            }
                .font(.caption.weight(.medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .padding(.horizontal, trailing == nil ? 0 : 14)
                .frame(maxWidth: .infinity, minHeight: 48)
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .strokeBorder(palette.border.color, style: StrokeStyle(lineWidth: 1, dash: [4, 3]))
                )
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(busy)
        .opacity(busy ? 0.6 : 1)
    }
}

/// RN `EmptyState` variant plain: title, detail and an optional action.
struct ThreadsMessageView: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    let detail: String
    var actionTitle: String?
    var actionSymbol: String?
    var onAction: (() -> Void)?

    var body: some View {
        VStack(spacing: 8) {
            Text(title)
                .font(.headline)
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.center)
            Text(detail)
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
            if let actionTitle, let onAction {
                GoatPrimaryButton(actionTitle, systemImage: actionSymbol, action: onAction)
                    .padding(.top, 8)
            }
        }
        .frame(maxWidth: 430)
        .padding(.horizontal, 32)
        .padding(.vertical, 24)
        .frame(maxWidth: .infinity)
    }
}

/// RN `ThreadUndoNotice` toast: "<Action> thread" with Undo, floating glass, swipe down to dismiss.
struct ThreadsUndoToast: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let message: String
    let onUndo: () -> Void
    let onDismiss: () -> Void

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        HStack(spacing: 12) {
            Text(message)
                .font(.subheadline.weight(.medium))
                .foregroundStyle(palette.foreground.color)
            Spacer(minLength: 8)
            Button(GoatL10n.string(.actionUndo, locale: effectiveLocale), action: onUndo)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        }
        .padding(.horizontal, 16)
        .workspaceFloatingGlass(palette, in: Capsule(), interactive: true)
        .padding(.horizontal, 24)
        .padding(.bottom, 8)
        .gesture(DragGesture(minimumDistance: 12).onEnded { value in
            if value.translation.height > 12 { onDismiss() }
        })
        .accessibilityElement(children: .contain)
    }
}
