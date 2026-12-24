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

    /// "work · b•••@gmail.com"
    var menuLabel: String { [name, signInLabel].compactMap { $0 }.joined(separator: " · ") }

    /// The same for every account of one provider. Registry agents share a driver without being accounts of it.
    var groupID: String {
        guard let driver, driver != ProviderAccountIdentity.registryDriver else { return "account:\(id)" }
        return "driver:\(driver)"
    }

    /// What the provider's tab says: "Codex" for its account "work" too. An agent, an account without a driver and a driver
    /// this app has no name for keep their own.
    var dockName: String {
        guard driver != ProviderAccountIdentity.registryDriver else { return name }
        if let brand = ProviderAccountIdentity.driverName(driver), brand != driver { return brand }
        return driver != nil && isExtra && kind != .generic ? kind.displayName : name
    }

    /// Two accounts of one provider.
    func isSibling(of other: ComposerProviderAccount) -> Bool { groupID == other.groupID }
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
