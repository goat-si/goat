import SwiftUI

/// One provider account as the model picker, the effort sheet and the composer rail name it.
public struct ComposerProviderAccount: Sendable, Equatable, Hashable, Identifiable {
    /// The account's instance id, or its label when an old host sends no id (`ComposerModelOption.providerKey`).
    public let id: String
    public let name: String
    public let instanceID: String?
    public let driver: String?
    public let accentColor: String?
    public let signInLabel: String?

    public init(model: ComposerModelOption) {
        id = model.providerKey
        name = model.providerLabel
        instanceID = model.providerInstanceID
        driver = model.providerDriver
        accentColor = model.providerAccentColor
        signInLabel = model.providerAccountLabel
    }

    /// For a caller that knows only the thread's settings: the brand and the added account are read from the id, and the colour
    /// is the one its id starts from.
    init?(providerInstanceID: String?, label: String?) {
        guard let label = ProviderAccountIdentity.trimmed(label) else { return nil }
        let isExtra = ProviderAccountIdentity.isExtraAccount(instanceID: providerInstanceID, driver: nil)
        id = providerInstanceID ?? label
        name = label
        instanceID = providerInstanceID
        driver = nil
        accentColor = isExtra ? providerInstanceID.map { ProviderAccentPalette.swatches[ProviderAccentPalette.startIndex(for: $0)].hexString } : nil
        signInLabel = nil
    }

    var kind: GoatProviderKind { ProviderAccountIdentity.kind(driver: driver, instanceID: instanceID, label: name) }
    var isExtra: Bool { ProviderAccountIdentity.isExtraAccount(instanceID: instanceID, driver: driver) }

    /// "Codex", or nil when the account already carries the provider's own name.
    var driverName: String? {
        let name = ProviderAccountIdentity.driverName(driver) ?? (kind == .generic ? nil : kind.displayName)
        return name?.caseInsensitiveCompare(self.name) == .orderedSame ? nil : name
    }

    /// "Codex · work · b•••@gmail.com"
    var fullLabel: String { [driverName, name, signInLabel].compactMap { $0 }.joined(separator: " · ") }

    /// Two accounts of one provider. Registry agents share a driver without being accounts of it.
    func isSibling(of other: ComposerProviderAccount) -> Bool {
        guard let driver, driver == other.driver else { return id == other.id }
        return driver != ProviderAccountIdentity.registryDriver || id == other.id
    }
}

/// Monochrome provider mark of a model or an account, with the account's corner dot (`PHIL-03`, `ICON-PROVIDER-01`).
struct ComposerProviderMark: View {
    let providerLabel: String?
    var driver: String?
    var instanceID: String?
    var accentColor: String?
    var size: CGFloat = 16
    var surface: Color?

    init(providerLabel: String?, size: CGFloat = 16) {
        self.providerLabel = providerLabel
        self.size = size
    }

    init(account: ComposerProviderAccount?, size: CGFloat = 16, surface: Color? = nil) {
        providerLabel = account?.name
        driver = account?.driver
        instanceID = account?.instanceID
        accentColor = account?.accentColor
        self.size = size
        self.surface = surface
    }

    var resolvedProvider: GoatProviderKind {
        ProviderAccountIdentity.kind(driver: driver, instanceID: instanceID, label: providerLabel)
    }

    var body: some View {
        ProviderAccountMark(kind: resolvedProvider, accentColor: accentColor, size: size, surface: surface)
    }
}

/// The account whose models are open, above the search line, with one pill per account of the provider when there are several.
struct ComposerAccountHeader: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let account: ComposerProviderAccount
    let siblings: [ComposerProviderAccount]
    let onSwitch: (ComposerProviderAccount) -> Void

    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                ComposerProviderMark(account: account, size: 15, surface: palette.card.color)
                Text(account.fullLabel)
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 14)
            .accessibilityElement(children: .combine)
            if siblings.count > 1 {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 2) {
                        ForEach(siblings) { sibling in pill(sibling) }
                    }
                    .padding(2)
                    .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(palette.groupedCard.color))
                    .padding(.horizontal, 12)
                }
                .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
            }
        }
        .padding(.top, 14)
        .padding(.bottom, siblings.count > 1 ? 6 : 2)
    }

    private func pill(_ sibling: ComposerProviderAccount) -> some View {
        let active = sibling.id == account.id
        return Button { onSwitch(sibling) } label: {
            HStack(spacing: 6) {
                ProviderAccentDot(accentColor: sibling.accentColor)
                Text(sibling.name)
                    .font(.system(size: 13, weight: active ? .semibold : .medium))
                    .foregroundStyle(active ? palette.foreground.color : palette.foregroundMuted.color)
                    .lineLimit(1)
            }
            .padding(.horizontal, 12)
            .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
            .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(active ? palette.card.color : Color.clear))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(ProviderAccountL10n.text("Use account \(sibling.fullLabel)", "\(sibling.fullLabel) 계정 사용", locale: copyLocale))
        .accessibilityAddTraits(active ? [.isSelected, .isButton] : .isButton)
    }
}

/// The account a favourite or a search result runs on.
struct ComposerAccountPill: View {
    @Environment(\.goatPalette) private var palette
    let account: ComposerProviderAccount
    var onSelectedRow = false

    var body: some View {
        Text(account.name)
            .font(.system(size: 11, weight: .medium))
            .foregroundStyle(palette.foregroundMuted.color)
            .lineLimit(1)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill((onSelectedRow ? palette.card : palette.groupedCard).color))
    }
}
