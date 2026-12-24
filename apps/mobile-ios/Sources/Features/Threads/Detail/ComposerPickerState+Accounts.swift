import Foundation

/// The provider accounts behind the picker's tabs, header and row pills.
extension ComposerPickerState {
    /// Every account with models, in the person's order (`ProviderCatalogPresentation`), else first seen. A paused account is
    /// left out unless it is the selected one.
    public var accounts: [ComposerProviderAccount] {
        var seen = Set<String>(), listed: [(account: ComposerProviderAccount, sort: Int, index: Int)] = []
        let selectedKey = selectedModel?.providerKey
        for model in models where !model.isProviderPaused || model.providerKey == selectedKey {
            guard seen.insert(model.providerKey).inserted else { continue }
            listed.append((ComposerProviderAccount(model: model), model.providerSortIndex ?? Int.max, listed.count))
        }
        return listed.sorted { ($0.sort, $0.index) < ($1.sort, $1.index) }.map(\.account)
    }

    public func account(for tab: ComposerProviderTab) -> ComposerProviderAccount? {
        guard case .provider(let key) = tab else { return nil }
        return accounts.first { $0.id == key }
    }

    /// The accounts of the same provider, this one included.
    public func siblings(of account: ComposerProviderAccount) -> [ComposerProviderAccount] {
        accounts.filter { $0.isSibling(of: account) }
    }

    /// The account needs its name shown: the provider has several, or this one was added next to the built-in account.
    public func namesAccount(_ account: ComposerProviderAccount) -> Bool {
        account.isExtra || siblings(of: account).count > 1
    }

    /// The open tab's account when the header above the models has something to say.
    public var headerAccount: ComposerProviderAccount? {
        account(for: activeTab).flatMap { namesAccount($0) ? $0 : nil }
    }

    /// The account of a row in a list that mixes providers; nil while one account of the provider is all there is.
    public func rowAccount(for model: ComposerModelOption) -> ComposerProviderAccount? {
        guard activeTab == .favorites else { return nil }
        let account = ComposerProviderAccount(model: model)
        return namesAccount(account) ? account : nil
    }

    public var selectedAccount: ComposerProviderAccount? { selectedModel.map(ComposerProviderAccount.init(model:)) }

    /// Opens another account's models. When a model of the same provider is selected and that account can run it too, it runs
    /// there from now on. The model is matched exactly: a near match could be a third account.
    public mutating func switchAccount(to account: ComposerProviderAccount) {
        selectTab(.provider(account.id))
        guard let current = selectedModel, current.providerKey != account.id,
              ComposerProviderAccount(model: current).isSibling(of: account), let instanceID = account.instanceID,
              let same = models.first(where: { $0.id == current.id && $0.providerInstanceID == instanceID }), !isInert(same) else { return }
        selectModel(id: same.id, providerInstanceID: instanceID)
    }
}
