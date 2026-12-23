import SwiftUI

/// Machine card row inside the New Terminal launcher (`NewTerminalSheet.tsx:270-335`).
public struct NewTerminalMachineRow: View {
    @Environment(\.goatPalette) private var palette
    public let row: NewTerminalSheetViewModel.MachineRowPresentation
    public let onSelect: () -> Void

    public init(
        row: NewTerminalSheetViewModel.MachineRowPresentation,
        onSelect: @escaping () -> Void
    ) {
        self.row = row
        self.onSelect = onSelect
    }

    public var body: some View {
        Button(action: onSelect) {
            HStack(spacing: 12) {
                Image(systemName: row.isDirect ? "laptopcomputer" : "server.rack")
                    .font(.title3)
                    .foregroundStyle(palette.foreground.color)
                    .frame(width: 24, alignment: .center)
                    .accessibilityHidden(true)

                VStack(alignment: .leading, spacing: 2) {
                    Text(row.label)
                        .font(.callout.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)

                    HStack(spacing: 6) {
                        Circle()
                            .fill(row.isOnline ? palette.statusOnline.color : palette.iconMuted.color)
                            .frame(width: 8, height: 8)
                            .accessibilityHidden(true)

                        Text(row.statusText)
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)

                if row.isDefault {
                    Text(TerminalL10n.string(.defaultMachine))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                }

                if row.isSelected {
                    Image(systemName: "checkmark")
                        .font(.callout.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                        .accessibilityHidden(true)
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .frame(minHeight: 56)
            .background(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .fill(palette.card.color)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .strokeBorder(
                        row.isSelected ? palette.foreground.color : palette.border.color,
                        lineWidth: GoatTokens.Layout.borderWidth
                    )
            )
            .contentShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
            .opacity(row.isDisabled ? 0.45 : 1.0)
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .disabled(row.isDisabled)
        .accessibilityLabel(row.accessibilityLabel)
        .accessibilityAddTraits(row.isSelected ? .isSelected : [])
    }
}

/// Inline text action button matching RN `MachineAction` (`MachinePicker.tsx:31-42`).
public struct NewTerminalMachineActionButton: View {
    @Environment(\.goatPalette) private var palette
    public let title: String
    public let isDisabled: Bool
    public let action: () -> Void

    public init(
        title: String,
        isDisabled: Bool = false,
        action: @escaping () -> Void
    ) {
        self.title = title
        self.isDisabled = isDisabled
        self.action = action
    }

    public var body: some View {
        Button(action: action) {
            Text(title)
                .font(.subheadline.weight(.medium))
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.leading)
                .padding(.vertical, 8)
                .frame(
                    minWidth: GoatTokens.Layout.minTouchTarget,
                    minHeight: GoatTokens.Layout.minTouchTarget,
                    alignment: .leading
                )
                .contentShape(Rectangle())
                .opacity(isDisabled ? 0.45 : 1.0)
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .disabled(isDisabled)
    }
}

/// Execution-machine availability notice matching RN `MachineNotice` (`MachinePicker.tsx:125-161`).
public struct NewTerminalMachineNoticeView: View {
    @Environment(\.goatPalette) private var palette
    public let message: String
    public let primaryEnvironmentId: String?
    public let options: [NewTerminalSheetViewModel.NoticeMachineOption]
    public let canRetry: Bool
    @Binding public var isChoosing: Bool
    public let onPick: (String) -> Void
    public let onRetry: () -> Void

    public init(
        message: String,
        primaryEnvironmentId: String?,
        options: [NewTerminalSheetViewModel.NoticeMachineOption],
        canRetry: Bool,
        isChoosing: Binding<Bool>,
        onPick: @escaping (String) -> Void,
        onRetry: @escaping () -> Void
    ) {
        self.message = message
        self.primaryEnvironmentId = primaryEnvironmentId
        self.options = options
        self.canRetry = canRetry
        self._isChoosing = isChoosing
        self.onPick = onPick
        self.onRetry = onRetry
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(message)
                .font(.subheadline)
                .foregroundStyle(palette.foreground.color)
                .fixedSize(horizontal: false, vertical: true)

            NewTerminalFolderChipsLayout(horizontalSpacing: 16, verticalSpacing: 4) {
                if let primaryEnvironmentId {
                    NewTerminalMachineActionButton(title: TerminalL10n.string(.useThisMachine)) {
                        onPick(primaryEnvironmentId)
                    }
                }
                NewTerminalMachineActionButton(title: TerminalL10n.string(.chooseMachine)) {
                    isChoosing.toggle()
                }
                if canRetry {
                    NewTerminalMachineActionButton(title: GoatL10n.string(.actionRetry), action: onRetry)
                }
            }

            if isChoosing {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(options) { option in
                        NewTerminalMachineActionButton(
                            title: option.available ? option.name : "\(option.name) · Offline",
                            isDisabled: !option.available
                        ) {
                            onPick(option.environmentId)
                        }
                    }
                }
            }
        }
        .padding(.vertical, 8)
    }
}

/// Wrapping horizontal flow layout for folder chips and notice actions.
public struct NewTerminalFolderChipsLayout: Layout {
    public var horizontalSpacing: CGFloat
    public var verticalSpacing: CGFloat

    public init(spacing: CGFloat = 8) {
        self.horizontalSpacing = spacing
        self.verticalSpacing = spacing
    }

    public init(horizontalSpacing: CGFloat = 8, verticalSpacing: CGFloat = 8) {
        self.horizontalSpacing = horizontalSpacing
        self.verticalSpacing = verticalSpacing
    }

    public func sizeThatFits(
        proposal: ProposedViewSize,
        subviews: Subviews,
        cache: inout ()
    ) -> CGSize {
        let maxWidth = proposal.width ?? .infinity
        let rows = computeRows(maxWidth: maxWidth, subviews: subviews)
        guard !rows.isEmpty else { return .zero }

        var totalHeight: CGFloat = 0
        var widestRow: CGFloat = 0
        for (index, row) in rows.enumerated() {
            totalHeight += row.height
            if index > 0 {
                totalHeight += verticalSpacing
            }
            widestRow = max(widestRow, row.width)
        }
        let resolvedWidth = maxWidth.isFinite ? maxWidth : widestRow
        return CGSize(width: resolvedWidth, height: totalHeight)
    }

    public func placeSubviews(
        in bounds: CGRect,
        proposal: ProposedViewSize,
        subviews: Subviews,
        cache: inout ()
    ) {
        let rows = computeRows(maxWidth: bounds.width, subviews: subviews)
        var y = bounds.minY
        for row in rows {
            var x = bounds.minX
            for item in row.items {
                let itemSize = item.size
                let yOffset = (row.height - itemSize.height) / 2
                subviews[item.index].place(
                    at: CGPoint(x: x, y: y + yOffset),
                    anchor: .topLeading,
                    proposal: ProposedViewSize(width: itemSize.width, height: itemSize.height)
                )
                x += itemSize.width + horizontalSpacing
            }
            y += row.height + verticalSpacing
        }
    }

    private struct RowItem {
        let index: Int
        let size: CGSize
    }

    private struct Row {
        var items: [RowItem] = []
        var width: CGFloat = 0
        var height: CGFloat = 0
    }

    private func computeRows(maxWidth: CGFloat, subviews: Subviews) -> [Row] {
        var rows: [Row] = []
        var current = Row()
        let childProposal = ProposedViewSize(
            width: maxWidth.isFinite ? maxWidth : nil,
            height: nil
        )

        for index in subviews.indices {
            let measured = subviews[index].sizeThatFits(childProposal)
            let rawWidth = ceil(measured.width)
            let clampedWidth = maxWidth.isFinite ? min(rawWidth, maxWidth) : rawWidth
            let size = CGSize(width: clampedWidth, height: ceil(measured.height))
            let candidateWidth = current.items.isEmpty ? size.width : current.width + horizontalSpacing + size.width
            if !current.items.isEmpty && candidateWidth > maxWidth {
                rows.append(current)
                current = Row(items: [RowItem(index: index, size: size)], width: size.width, height: size.height)
            } else {
                current.items.append(RowItem(index: index, size: size))
                current.width = candidateWidth
                current.height = max(current.height, size.height)
            }
        }
        if !current.items.isEmpty {
            rows.append(current)
        }
        return rows
    }
}

/// Selectable recent-folder capsule chip (`NewTerminalSheet.tsx:337-358`).
public struct NewTerminalFolderChip: View {
    @Environment(\.goatPalette) private var palette
    public let label: String
    public let isSelected: Bool
    public let onSelect: () -> Void

    public init(
        label: String,
        isSelected: Bool,
        onSelect: @escaping () -> Void
    ) {
        self.label = label
        self.isSelected = isSelected
        self.onSelect = onSelect
    }

    public var body: some View {
        Button(action: onSelect) {
            Text(label)
                .font(.subheadline)
                .lineLimit(1)
                .fixedSize(horizontal: true, vertical: false)
                .foregroundStyle(isSelected ? palette.primaryForeground.color : palette.foreground.color)
                .padding(.horizontal, 14)
                .padding(.vertical, 8)
                .frame(minWidth: 36, minHeight: 36)
                .background(
                    Capsule()
                        .fill(isSelected ? palette.primary.color : palette.card.color)
                )
                .overlay(
                    Capsule()
                        .strokeBorder(
                            isSelected ? palette.primary.color : palette.border.color,
                            lineWidth: GoatTokens.Layout.borderWidth
                        )
                )
                .frame(
                    minWidth: GoatTokens.Layout.minTouchTarget,
                    minHeight: GoatTokens.Layout.minTouchTarget
                )
                .contentShape(Rectangle())
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }
}

/// Custom folder path input field (`NewTerminalSheet.tsx:445-464`).
public struct NewTerminalCustomFolderField: View {
    @Environment(\.goatPalette) private var palette
    @FocusState private var isFocused: Bool
    @Binding public var text: String

    public init(text: Binding<String>) {
        self._text = text
    }

    public var body: some View {
        let placeholder = TerminalL10n.string(.folderPlaceholder)
        TextField(
            placeholder,
            text: $text,
            prompt: Text(placeholder)
                .foregroundStyle(palette.foregroundMuted.color)
        )
        .font(.callout)
        .foregroundStyle(palette.foreground.color)
        .textFieldStyle(.plain)
        .autocorrectionDisabled()
        #if os(iOS)
        .textInputAutocapitalization(.never)
        #endif
        .tint(palette.focus.color)
        .focused($isFocused)
        .padding(.horizontal, 12)
        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(palette.card.color)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .onTapGesture {
            isFocused = true
        }
        .accessibilityLabel(TerminalL10n.string(.folderPath))
    }
}

/// Standard unattached notice matching `GoatUnattachedStateView` (no Retry button).
public struct NewTerminalUnattachedView: View {
    @Environment(\.goatPalette) private var palette

    public init() {}

    public var body: some View {
        VStack(spacing: 12) {
            Image(systemName: "terminal")
                .font(.system(size: 28, weight: .regular))
                .foregroundStyle(palette.foregroundMuted.color)
                .accessibilityHidden(true)

            Text(TerminalL10n.string(.newUnavailableTitle))
                .font(.headline)
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.center)

            Text(TerminalL10n.string(.newUnavailableMessage))
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
        }
        .padding(.horizontal, 32)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.sheet.color.ignoresSafeArea())
        .accessibilityElement(children: .combine)
    }
}

/// Sticky thumb-zone footer bar with summary/status line and primary CTA (`NewTerminalSheet.tsx:468-495`).
public struct NewTerminalFooterBar: View {
    @Environment(\.goatPalette) private var palette
    public let message: String?
    public let summary: String?
    public let openButtonTitle: String
    public let isCreating: Bool
    public let isDisabled: Bool
    public let columnMaxWidth: CGFloat?
    public let onOpen: () -> Void

    public init(
        message: String?,
        summary: String?,
        openButtonTitle: String,
        isCreating: Bool,
        isDisabled: Bool,
        columnMaxWidth: CGFloat? = nil,
        onOpen: @escaping () -> Void
    ) {
        self.message = message
        self.summary = summary
        self.openButtonTitle = openButtonTitle
        self.isCreating = isCreating
        self.isDisabled = isDisabled
        self.columnMaxWidth = columnMaxWidth
        self.onOpen = onOpen
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Rectangle()
                .fill(palette.border.color)
                .frame(height: GoatTokens.Layout.hairlineWidth)

            VStack(alignment: .leading, spacing: 8) {
                if let message {
                    Text(message)
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                } else if let summary {
                    Text(summary)
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }

                let buttonStyle = GoatChromeStyleResolver.primaryButton(
                    palette: palette,
                    isEnabled: !isDisabled
                )
                Button(action: onOpen) {
                    HStack(spacing: 8) {
                        if isCreating {
                            ProgressView()
                                .controlSize(.small)
                                .tint(buttonStyle.foreground.color)
                                .accessibilityHidden(true)
                        }
                        Text(openButtonTitle)
                            .font(GoatTokens.Typography.pill)
                            .lineLimit(1)
                            .minimumScaleFactor(GoatChromeMetrics.pillMinimumScaleFactor)
                            .allowsTightening(true)
                    }
                    .foregroundStyle(buttonStyle.foreground.color)
                    .padding(.horizontal, 16)
                    .frame(
                        minWidth: GoatChromeMetrics.minimumTouchTarget,
                        maxWidth: .infinity,
                        minHeight: GoatChromeMetrics.minimumTouchTarget
                    )
                    .background(
                        Capsule()
                            .fill(buttonStyle.background.color)
                    )
                    .overlay(
                        Capsule()
                            .strokeBorder(
                                buttonStyle.border?.color ?? Color.clear,
                                lineWidth: buttonStyle.border == nil ? 0 : GoatTokens.Layout.borderWidth
                            )
                    )
                    .contentShape(Capsule())
                }
                .buttonStyle(GoatPlainChromeButtonStyle())
                .disabled(isDisabled)
            }
            .padding(.horizontal, 16)
            .padding(.top, 12)
            .padding(.bottom, 12)
            .frame(maxWidth: columnMaxWidth ?? .infinity, alignment: .leading)
            .frame(maxWidth: .infinity, alignment: .center)
        }
        .background(palette.sheet.color)
    }
}
