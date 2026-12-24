import SwiftUI

/// The account whose models are listed. Opens a menu of the provider's accounts, like the picker on the PC. Shown only when
/// the provider has several.
struct ComposerAccountMenu: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let account: ComposerProviderAccount
    let siblings: [ComposerProviderAccount]
    let onSwitch: (ComposerProviderAccount) -> Void

    /// One line of the menu.
    struct Item: Equatable, Identifiable {
        let id: String
        let title: String
        /// The masked sign-in. Accounts that would read the same are told apart by their id.
        let detail: String?
        let isActive: Bool
    }

    static func items(account: ComposerProviderAccount, siblings: [ComposerProviderAccount]) -> [Item] {
        siblings.map { sibling in
            let isDouble = siblings.count { $0.menuLabel == sibling.menuLabel } > 1
            let detail = [sibling.signInLabel, isDouble ? sibling.instanceID : nil].compactMap { $0 }.joined(separator: " · ")
            return Item(id: sibling.id, title: sibling.name, detail: detail.isEmpty ? nil : detail, isActive: sibling.id == account.id)
        }
    }

    var body: some View {
        Menu {
            ForEach(Self.items(account: account, siblings: siblings)) { item in
                Toggle(isOn: Binding(
                    get: { item.isActive },
                    set: { _ in
                        if !item.isActive, let sibling = siblings.first(where: { $0.id == item.id }) { onSwitch(sibling) }
                    }
                )) {
                    Text(item.title)
                    if let detail = item.detail { Text(detail) }
                }
            }
        } label: {
            HStack(spacing: 10) {
                ComposerProviderMark(account: account, size: 16, surface: palette.groupedCard.color)
                Text(account.menuLabel)
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Spacer(minLength: 0)
                Image(systemName: "chevron.down")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
            }
            .padding(.horizontal, 12)
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
            .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(palette.groupedCard.color))
            .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        }
        .menuOrder(.fixed)
        .buttonStyle(.plain)
        .accessibilityLabel(ComposerPickerL10n.account(account.fullLabel, GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
        .padding(.horizontal, 8)
        .padding(.top, 8)
    }
}
