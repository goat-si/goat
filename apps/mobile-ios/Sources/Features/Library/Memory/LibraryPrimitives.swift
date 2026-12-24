import SwiftUI

// Small building blocks shared by the Library segments, the memory browser and the artifacts browser.
// They follow the RN classes they cite and keep the Recessed Precision tokens.

/// RN card `rounded-[20px] border border-border bg-card p-5` with a 15pt semibold title and muted body.
struct LibraryMessageCard<Actions: View>: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    let message: String?
    let spacing: CGFloat
    @ViewBuilder let actions: () -> Actions

    init(
        title: String,
        message: String? = nil,
        spacing: CGFloat = 12,
        @ViewBuilder actions: @escaping () -> Actions = { EmptyView() }
    ) {
        self.title = title
        self.message = message
        self.spacing = spacing
        self.actions = actions
    }

    var body: some View {
        VStack(alignment: .leading, spacing: spacing) {
            Text(title)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
                .fixedSize(horizontal: false, vertical: true)
            if let message {
                Text(message)
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            actions()
        }
        .padding(20)
        .frame(maxWidth: .infinity, alignment: .leading)
        .librarySurface(palette, radius: 20)
    }
}

/// RN loading card: spinner and a muted line inside the 20pt card.
struct LibraryLoadingCard: View {
    @Environment(\.goatPalette) private var palette
    let label: String

    var body: some View {
        HStack(spacing: 12) {
            ProgressView()
                .controlSize(.small)
            Text(label)
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
            Spacer(minLength: 0)
        }
        .padding(20)
        .librarySurface(palette, radius: 20)
        .accessibilityElement(children: .combine)
    }
}

extension View {
    /// Opaque `bg-card` surface with a hairline border (lists and cards stay opaque per the charter).
    func librarySurface(_ palette: GoatColorPalette, radius: CGFloat) -> some View {
        self
            .background(palette.card.color)
            .clipShape(RoundedRectangle(cornerRadius: radius, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: radius, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
    }
}

/// RN capsule buttons inside cards: primary (`bg-primary`) or quiet (`border bg-grouped-card`), 44pt tall.
struct LibraryCapsuleButton: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    let accessibilityLabel: String
    let isPrimary: Bool
    let systemImage: String?
    let isFullWidth: Bool
    let action: () -> Void

    init(
        _ title: String,
        accessibilityLabel: String? = nil,
        isPrimary: Bool = false,
        systemImage: String? = nil,
        isFullWidth: Bool = false,
        action: @escaping () -> Void
    ) {
        self.title = title
        self.accessibilityLabel = accessibilityLabel ?? title
        self.isPrimary = isPrimary
        self.systemImage = systemImage
        self.isFullWidth = isFullWidth
        self.action = action
    }

    var body: some View {
        Button(action: action) {
            HStack(spacing: 8) {
                if let systemImage {
                    Image(systemName: systemImage)
                        .font(.system(size: 16, weight: .medium))
                        .accessibilityHidden(true)
                }
                Text(title)
                    .font(isPrimary ? .subheadline.weight(.semibold) : .subheadline.weight(.medium))
            }
            .foregroundStyle(isPrimary ? palette.primaryForeground.color : palette.foreground.color)
            .padding(.horizontal, 16)
            .frame(maxWidth: isFullWidth ? .infinity : nil)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .background(isPrimary ? palette.primary.color : palette.groupedCard.color)
            .clipShape(Capsule())
            .overlay(
                Capsule().strokeBorder(isPrimary ? Color.clear : palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(accessibilityLabel)
    }
}

/// RN list row (`min-h-[54px] gap-3.5 py-2.5`): 18pt icon, 16pt medium title, 12pt muted lines, chevron.
struct LibraryListRow: View {
    @Environment(\.goatPalette) private var palette
    let symbol: String
    let title: String
    let lines: [String]
    var showsDisclosure = true

    var body: some View {
        HStack(spacing: 14) {
            Image(systemName: symbol)
                .font(.system(size: 18))
                .foregroundStyle(palette.icon.color)
                .frame(width: 22)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(title)
                    .font(.body.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                ForEach(Array(lines.enumerated()), id: \.offset) { _, line in
                    Text(line)
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .monospacedDigit()
                        .lineLimit(1)
                }
            }
            Spacer(minLength: 8)
            if showsDisclosure {
                Image(systemName: "chevron.right")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
        }
        .padding(.vertical, 10)
        .frame(minHeight: 54)
        .contentShape(Rectangle())
    }
}

/// RN pinned back header (`border-y border-border bg-screen px-4 py-1`, chevron + label).
struct LibraryPinnedBackHeader<Trailing: View>: View {
    @Environment(\.goatPalette) private var palette
    let label: String
    let accessibilityLabel: String
    let action: () -> Void
    @ViewBuilder let trailing: () -> Trailing

    init(
        label: String,
        accessibilityLabel: String,
        action: @escaping () -> Void,
        @ViewBuilder trailing: @escaping () -> Trailing = { EmptyView() }
    ) {
        self.label = label
        self.accessibilityLabel = accessibilityLabel
        self.action = action
        self.trailing = trailing
    }

    var body: some View {
        HStack(spacing: 8) {
            Button(action: action) {
                HStack(spacing: 6) {
                    Image(systemName: "chevron.left")
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(palette.icon.color)
                    Text(label)
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                }
                .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(accessibilityLabel)
            Spacer(minLength: 0)
            trailing()
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 4)
        .background(palette.screen.color)
        .overlay(alignment: .top) { Rectangle().fill(palette.border.color).frame(height: GoatTokens.Layout.hairlineWidth) }
        .overlay(alignment: .bottom) { Rectangle().fill(palette.border.color).frame(height: GoatTokens.Layout.hairlineWidth) }
    }
}

/// RN Library inline search (`LibraryTabScreen.tsx:335-374`): magnifier, field, clear button.
struct LibrarySearchField: View {
    @Environment(\.goatPalette) private var palette
    let placeholder: String
    let accessibilityLabel: String
    @Binding var text: String

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 15, weight: .medium))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
            TextField(placeholder, text: $text)
                .font(.subheadline)
                .foregroundStyle(palette.foreground.color)
                .textFieldStyle(.plain)
                .accessibilityLabel(accessibilityLabel)
                #if os(iOS)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                #endif
            if !text.isEmpty {
                Button {
                    text = ""
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: 16))
                        .foregroundStyle(palette.iconMuted.color)
                        .frame(width: 32, height: 32)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(GoatL10n.sourceText("Clear search"))
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.bottom, 12)
    }
}
