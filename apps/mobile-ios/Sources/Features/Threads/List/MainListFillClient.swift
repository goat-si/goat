import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// A client that fills the main list in the background.
protocol MainListFillClient: Sendable {
    /// How much of the main list is here, for one machine or for all.
    func mainListFill(machineID: String?) -> MainListFill
    func retryMainListFill()
    /// Beyond the limit of the background fill a person asks for the next threads.
    func loadMoreOfMainList(machineID: String?)
    func showBotThreadsInMainList(_ shows: Bool)
    /// For the list by project: the groups of the main list, the projects of every computer, and the next threads of some groups.
    func mainListGroupFills() -> MainListGroupFills
    func projectSectionFacts() -> ProjectSectionFacts
    func loadMoreOfMainList(groups: [FfiFillGroupId])
}

extension LiveGoatCoreClient: MainListFillClient {}

extension ThreadsViewModel {
    /// Runs when the workspace or the chosen machine changed.
    func syncMainListFill(client: any GoatCoreClientProtocol) {
        let filling = ReadyClient.find(client, as: (any MainListFillClient).self)
        filling?.showBotThreadsInMainList(appPreferences.document.resolvedShowGoatBotThreads)
        let fill = filling?.mainListFill(machineID: selectedMachineID) ?? MainListFill()
        if fill != mainListFill { mainListFill = fill }
        syncProjects(client: filling)
    }

    /// Show more, or Retry at the end of the list.
    func showMore(client: any GoatCoreClientProtocol) {
        guard !isSearchPresented || searchQuery.isEmpty, let filling = ReadyClient.find(client, as: (any MainListFillClient).self) else { return showMore() }
        if mainListFill.hasFailed { filling.retryMainListFill() }
        else if mainListFill.canLoadMore { filling.loadMoreOfMainList(machineID: selectedMachineID) }
        syncMainListFill(client: client)
        showMore()
    }
}
