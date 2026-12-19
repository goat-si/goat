import SwiftUI

public struct ComposerTriggerMenuView: View {
    @Environment(\.goatPalette) private var palette
    private let kind: ComposerTriggerKind?
    private let rows: [ComposerTriggerRow]
    private let emptyMessage: String
    private let onSelect: (ComposerTriggerRow) -> Void
    private let onDismiss: () -> Void
    /// RN ComposerCommandPopover "Retry" (accessibility "Retry search", ComposerCommandPopover.tsx:403-418, 474-483),
    /// shown under a search error; nil hides it.
    private let onRetry: (() -> Void)?

    public init(
        kind: ComposerTriggerKind?,
        rows: [ComposerTriggerRow],
        emptyMessage: String,
        onSelect: @escaping (ComposerTriggerRow) -> Void,
        onDismiss: @escaping () -> Void,
        onRetry: (() -> Void)? = nil
    ) {
        self.kind = kind
        self.rows = rows
        self.emptyMessage = emptyMessage
        self.onSelect = onSelect
        self.onDismiss = onDismiss
        self.onRetry = onRetry
    }

    public var body: some View {
        AgentFloatingChrome(shape: RoundedRectangle(cornerRadius: 16, style: .continuous)) {
            Group {
                if rows.isEmpty {
                    emptyRow
                } else {
                    rowViewport
                }
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(menuLabel)
    }

    private var fallbackSection: String? {
        switch kind {
        case .slashCommand: "Commands"
        case .skill: "Skills"
        case .path: "Mentions"
        case .pullRequest: "Pull requests"
        case nil: nil
        }
    }

    private var menuLabel: String {
        switch kind {
        case .slashCommand: "Commands"
        case .skill: "Skills"
        case .path: "Mentions"
        case .pullRequest: "Pull requests"
        case nil: "Suggestions"
        }
    }


    private var rowStack: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(sections.enumerated()), id: \.offset) { sectionIndex, section in
                sectionHeader(section.title ?? fallbackSection, showsDismiss: sectionIndex == 0)
                ForEach(Array(section.rows.enumerated()), id: \.offset) { rowIndex, row in
                    let last = sectionIndex == sections.count - 1 && rowIndex == section.rows.count - 1
                    menuRow(row, isLast: last)
                }
            }
        }
    }

    /// RN caps the menu at 220 and scrolls. ImageRenderer does not paint ScrollView
    /// contents, so the headless proof clips the same stack. iOS keeps the scroller.
    @ViewBuilder
    private var rowViewport: some View {
        #if os(iOS)
        ScrollView { rowStack }
            .frame(maxHeight: 220)
        #else
        rowStack
        #endif
    }
    private struct Section {
        var title: String?
        var rows: [ComposerTriggerRow]
    }

    private var sections: [Section] {
        var grouped: [Section] = []
        for row in rows {
            if let index = grouped.indices.last, grouped[index].title == row.section {
                grouped[index].rows.append(row)
            } else {
                grouped.append(Section(title: row.section, rows: [row]))
            }
        }
        return grouped
    }

    private var dismissButton: some View {
        Button(action: onDismiss) {
            Image(systemName: "xmark")
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(palette.iconMuted.color)
                .frame(width: 44, height: 44)
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Dismiss suggestions")
    }

    private var emptyRow: some View {
        VStack(alignment: .leading, spacing: 0) {
            sectionHeader(fallbackSection, showsDismiss: true)
            Text(emptyMessage)
                .agentText(size: 12, relativeTo: .caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 14)
                .padding(.bottom, onRetry == nil ? 12 : 0)
            if let onRetry {
                retryButton(action: onRetry)
            }
        }
    }

    func retryButton(action: @escaping () -> Void) -> some View {
        RetryButton(action: action)
    }

    private struct RetryButton: View {
        @Environment(\.goatPalette) private var palette
        let action: () -> Void

        var body: some View {
            Button(action: action) {
                Text("Retry")
                    .agentText(size: 12, weight: .medium, relativeTo: .caption)
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 14)
                    .frame(minWidth: 44, minHeight: 44, alignment: .leading)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Retry search")
        }
    }

    @ViewBuilder
    private func sectionHeader(_ title: String?, showsDismiss: Bool) -> some View {
        if title != nil || showsDismiss {
            HStack(spacing: 0) {
                if let title {
                    Text(title)
                        .agentText(size: 12, weight: .semibold, relativeTo: .caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .textCase(.uppercase)
                        .lineLimit(1)
                }
                Spacer(minLength: 0)
                if showsDismiss {
                    dismissButton
                }
            }
            .padding(.leading, 14)
        }
    }

    private func menuRow(_ row: ComposerTriggerRow, isLast: Bool) -> some View {
        Button {
            onSelect(row)
        } label: {
            HStack(spacing: 10) {
                Group {
                    if row.symbol.isEmpty {
                        Color.clear
                    } else {
                        Image(systemName: row.symbol)
                            .font(.system(size: 16, weight: .regular))
                            .foregroundStyle(palette.iconMuted.color)
                    }
                }
                .frame(width: 16, height: 16)
                Text(row.title)
                    .agentText(size: 16, weight: .medium, relativeTo: .callout)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                if let subtitle = row.subtitle, !subtitle.isEmpty {
                    Text(subtitle)
                        .agentText(size: 12, relativeTo: .caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                }
                Spacer(minLength: 0)
                if let prefix = trailingPrefix(row) {
                    Text(prefix)
                        .agentText(size: 12, relativeTo: .caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            .overlay(alignment: .bottom) {
                if !isLast {
                    Rectangle().fill(palette.hairlineColor).frame(height: 0.5)
                }
            }
        }
        .buttonStyle(.plain)
    }

    private func trailingPrefix(_ row: ComposerTriggerRow) -> String? {
        if case .insertPrefix(let value) = row.action { return value }
        return nil
    }
}
