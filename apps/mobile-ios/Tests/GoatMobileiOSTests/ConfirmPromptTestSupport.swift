@testable import GoatMobileiOSCore

/// Confirms the question a model is asking right now, for tests with no dialog in the way. The app has no such shortcut:
/// a dialog clears the question before its button's task runs, so a view has to pass what it showed.
extension SettingsMachineDetailViewModel {
    func confirmRemove() async {
        guard let removePrompt else { return }
        await confirmRemove(removePrompt)
    }
}

extension ThreadsViewModel {
    func commitRename(client: any GoatCoreClientProtocol, refresh: @escaping @MainActor () async -> Void) async {
        guard let renameTarget else { return }
        await commitRename(renameTarget, title: renameText, client: client, refresh: refresh)
    }

    func confirmDelete(client: any GoatCoreClientProtocol, refresh: @escaping @MainActor () async -> Void) async {
        guard let deleteTarget else { return }
        await confirmDelete(deleteTarget, client: client, refresh: refresh)
    }
}

extension PullRequestDetailViewModel {
    func confirmPendingAction() async {
        guard let pendingConfirmation else { return }
        await confirmPendingAction(pendingConfirmation)
    }
}

extension PullRequestsViewModel {
    func confirmPendingAction() async {
        guard let pendingConfirmation else { return }
        await confirmPendingAction(pendingConfirmation)
    }
}

extension SettingsAccountViewModel {
    func confirmSignOut() async {
        guard let signOutPrompt else { return }
        await confirmSignOut(signOutPrompt)
    }
}

extension LibraryArchivedThreadsModel {
    func confirmDelete(connected: Bool) async {
        guard let pendingDelete else { return }
        await confirmDelete(pendingDelete, connected: connected)
    }
}

extension SettingsMemoryBatchViewModel {
    func confirmForget() async {
        guard showingConfirmation else { return }
        await confirmForget(Array(selected.values))
    }
}

extension SettingsClientStorageViewModel {
    func acceptAlert() async {
        guard let alert else { return }
        await acceptAlert(alert)
    }
}

extension SettingsNotificationsViewModel {
    func acceptAlert() async {
        guard let alert else { return }
        await acceptAlert(alert)
    }
}
