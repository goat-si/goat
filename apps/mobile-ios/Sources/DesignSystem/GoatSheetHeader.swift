import SwiftUI

/// The header of every sheet that has no navigation bar (MOB-CRAFT-06): a centered title, close on the leading side and at most one action
/// on the trailing side, as a navigation bar with `GoatSheetCloseItem` draws them.
struct GoatSheetHeader: View {
    /// List rows below this header start at the edge of the close button.
    static let rowInsets = EdgeInsets(top: 0, leading: GoatTokens.Layout.screenHorizontalPadding, bottom: 0, trailing: 6)

    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.isEnabled) private var isEnabled
    let title: String
    var subtitle: String?
    var subtitleLineLimit = 1
    /// Nil reads "Close".
    var closeLabel: String?
    let onClose: (() -> Void)?
    var action: Action?

    struct Action {
        let label: String
        let systemImage: String
        let isEnabled: Bool
        /// Filled, for the action that completes the sheet.
        var isPrimary = false
        let run: () -> Void
    }

    var body: some View {
        ZStack {
            VStack(spacing: 2) {
                Text(title)
                    .font(.headline)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .accessibilityAddTraits(.isHeader)
                if let subtitle, !subtitle.isEmpty {
                    Text(subtitle)
                        .font(.footnote.monospacedDigit())
                        .foregroundStyle(palette.foregroundMuted.color)
                        .multilineTextAlignment(.center)
                        .lineLimit(subtitleLineLimit)
                }
            }
            .padding(.horizontal, GoatTokens.Layout.minTouchTarget + 8)
            HStack {
                if let onClose {
                    button("xmark", label: closeLabel ?? GoatL10n.string(.actionClose, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), run: onClose)
                        .opacity(isEnabled ? 1 : 0.5)
                }
                Spacer()
                if let action {
                    button(action.systemImage, label: action.label, isPrimary: action.isPrimary, run: action.run)
                        .disabled(!action.isEnabled)
                        .opacity(action.isEnabled ? 1 : 0.5)
                }
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding - 2)
        .padding(.top, 14)
        .padding(.bottom, 10)
    }

    private func button(_ systemImage: String, label: String, isPrimary: Bool = false, run: @escaping () -> Void) -> some View {
        Button(action: run) {
            Image(systemName: systemImage)
                .font(.system(size: 16, weight: .medium))
                .foregroundStyle(isPrimary ? palette.primaryForeground.color : palette.foreground.color)
                .frame(width: 40, height: 40)
                .background(isPrimary ? palette.primary.color : palette.card.color, in: Circle())
                .overlay(Circle().strokeBorder(isPrimary ? .clear : palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
                .goatMinTouchTarget()
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .accessibilityLabel(label)
    }
}

/// The close button of a sheet with a navigation bar.
struct GoatSheetCloseItem: ToolbarContent {
    /// Nil reads "Close".
    var label: String?
    var isEnabled = true
    let action: () -> Void

    var body: some ToolbarContent {
        ToolbarItem(placement: .cancellationAction) {
            GoatSheetCloseButton(label: label, action: action).disabled(!isEnabled).opacity(isEnabled ? 1 : 0.5)
        }
    }
}

private struct GoatSheetCloseButton: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let label: String?
    let action: () -> Void

    var body: some View {
        Button(action: action) { Image(systemName: "xmark").foregroundStyle(palette.icon.color) }
            .accessibilityLabel(label ?? GoatL10n.string(.actionClose, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
    }
}
