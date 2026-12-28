import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The list by project.
extension ThreadsViewModel {
    /// Nil hides the choice, because without the core there is no rule for the projects.
    var byProject: Bool? {
        get { projectSectionsRule == nil ? nil : preferences.byProject }
        set { if let newValue { preferences.byProject = newValue } }
    }

    /// Nil for the view with Priority and the Threads shelf. Search is always one flat list.
    var projectView: ThreadProjectView? {
        guard byProject == true, !isSearchPresented || searchQuery.isEmpty else { return nil }
        return ThreadProjectView(
            facts: projectFacts, fill: projectFills, closedKeys: preferences.closedProjects, limits: projectLimits,
            hasUnloadedPages: pager.scope == pagerScope && (pager.unloadedCount > 0 || pager.hasUnknownMore)
        )
    }

    func syncProjects(client: (any MainListFillClient)?) {
        guard byProject == true, let client else { return }
        let facts = client.projectSectionFacts(), fills = client.mainListGroupFills()
        if facts != projectFacts { projectFacts = facts }
        if fills != projectFills { projectFills = fills }
    }

    /// The projects that a long list closed at first stay closed while threads come in and projects change places.
    func noteClosedProjects(_ keys: Set<String>?) {
        if let keys, !keys.isEmpty, preferences.closedProjects == nil { preferences.closedProjects = keys }
    }

    /// A closed project starts short again when it is opened (web ThreadSidebarProjectsView.tsx).
    func toggleProject(_ header: ThreadProjectHeaderModel, closedKeys: Set<String>, client: any GoatCoreClientProtocol) {
        projectLimits[header.key] = nil
        preferences.closedProjects = header.isExpanded ? closedKeys.union([header.key]) : closedKeys.subtracting([header.key])
        guard !header.isExpanded, header.isAtLeast, !header.groupIDs.isEmpty else { return }
        ReadyClient.find(client, as: (any MainListFillClient).self)?.loadMoreOfMainList(groups: header.groupIDs)
        syncMainListFill(client: client)
    }

    /// Show more, or Retry at the end of a project.
    func showMore(of more: ThreadProjectMoreModel, client: any GoatCoreClientProtocol) {
        let filling = ReadyClient.find(client, as: (any MainListFillClient).self)
        if more.paging.failed {
            filling?.retryMainListFill()
        } else {
            projectLimits[more.key] = (projectLimits[more.key] ?? ThreadListPartition.previewCount) + ThreadListPartition.pageCount
            if more.canFill, more.paging.hidden < ThreadListPartition.pageCount { filling?.loadMoreOfMainList(groups: more.groupIDs) }
        }
        syncMainListFill(client: client)
    }

    func showLess(of more: ThreadProjectMoreModel) { projectLimits[more.key] = nil }

    /// The last row of the whole list: a failure or threads that no project shows.
    func pagingBelowProjects(_ projects: ThreadProjectsState, unloaded: Int, hasUnknownMore: Bool, isLoading: Bool, hasFailed: Bool) -> ThreadListPaging? {
        let waits = !mainListFill.isLoading && ((mainListFill.hasFailed && !projects.showsFailure) || projects.hasMoreOutside)
        guard unloaded > 0 || hasUnknownMore || hasFailed || waits else { return nil }
        return ThreadListPaging(
            hidden: unloaded, loading: isLoading, failed: hasFailed || (waits && mainListFill.hasFailed), canShowLess: false, offersMore: true,
            hasUnknownMore: true
        )
    }
}
