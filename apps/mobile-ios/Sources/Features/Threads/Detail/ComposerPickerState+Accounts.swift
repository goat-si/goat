import Foundation

/// The provider accounts behind the picker's tabs, account menu and row pills.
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

    /// Favorites, then one tab per provider. A provider with several accounts is shown by the one in use.
    public var dockTabs: [ComposerProviderTab] {
        let accounts = accounts
        var seen = Set<String>()
        return [.favorites] + accounts.filter { seen.insert($0.groupID).inserted }.compactMap { first in
            activeAccount(of: first.groupID, in: accounts).map { .provider($0.id) }
        }
    }

    /// The account a provider's tab stands for: the open one, else the last one used, the selected model's, the built-in one.
    private func activeAccount(of groupID: String, in accounts: [ComposerProviderAccount]) -> ComposerProviderAccount? {
        let group = accounts.filter { $0.groupID == groupID }
        let open: String? = if case .provider(let id) = activeTab { id } else { nil }
        for wanted in [open, openedAccountIDs[groupID], selectedModel?.providerKey] {
            if let wanted, let account = group.first(where: { $0.id == wanted }) { return account }
        }
        return group.first { !$0.isExtra } ?? group.first
    }

    /// What a tab is known by while its account changes.
    func dockID(of tab: ComposerProviderTab) -> String {
        switch tab {
        case .favorites: "favorites"
        case .provider(let key): account(for: tab)?.groupID ?? key
        }
    }

    mutating func rememberSelectedAccount() {
        if let account = selectedAccount { openedAccountIDs[account.groupID] = account.id }
    }

    /// Takes over which accounts were open before the catalog or the thread changed. An open account that is gone gives way to
    /// another one of its provider, and a provider that is gone to the selected model's.
    mutating func keepAccounts(of old: ComposerPickerState) {
        openedAccountIDs = old.openedAccountIDs
        chosenProviderSourceIDs = old.chosenProviderSourceIDs
        if selectedAccount?.id != old.selectedAccount?.id { rememberSelectedAccount() }
        chosenTab = nil
        guard case .provider(let key)? = old.chosenTab else {
            chosenTab = old.chosenTab
            return
        }
        if providers.contains(key) {
            chosenTab = old.chosenTab
        } else if let groupID = old.account(for: .provider(key))?.groupID, let other = activeAccount(of: groupID, in: accounts) {
            selectTabKeepingSearch(.provider(other.id))
        }
    }

    private mutating func selectTabKeepingSearch(_ tab: ComposerProviderTab) {
        let query = searchQuery
        selectTab(tab)
        searchQuery = query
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

    /// The open tab's account when its provider has another one to switch to. Then the account menu shows above the models.
    public var headerAccount: ComposerProviderAccount? {
        account(for: activeTab).flatMap { siblings(of: $0).count > 1 ? $0 : nil }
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
