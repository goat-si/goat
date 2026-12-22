import Foundation

/// What the list reads from Settings on this device. Both are read while the tab draws, so a change applies at once.
extension ThreadsViewModel {
    /// The project catalog under Settings > Project grouping.
    public var projectRepositoryCatalog: ThreadProjectRepositoryCatalog {
        let mode = appPreferences.document.resolvedProjectGroupingMode
        let loaded = loadedProjectRepositoryCatalog
        if groupedProjectRepositoryCatalog.groupingMode != mode {
            groupedProjectRepositoryCatalog = loaded.grouped(by: mode)
        }
        return groupedProjectRepositoryCatalog
    }

    /// The shelves, with Working section from Settings > Thread behavior. A value an older build kept with the list's
    /// own preferences holds until the person sets it in Settings.
    public var shelves: ThreadListShelfPreferences {
        var shelves = preferences.shelves
        if let enabled = appPreferences.document.workingShelfEnabled { shelves.workingShelfEnabled = enabled }
        return shelves
    }
}

/// What the list reads from host answers (`LiveThreadListFacts`).
extension ThreadsViewModel {
    static func withProgramStates(_ sessions: [TerminalSessionItem], client: any GoatCoreClientProtocol) -> [TerminalSessionItem] {
        guard let facts = (client as? any ThreadListRoutingClient)?.listFacts else { return sessions }
        return sessions.map { session in
            // The last report of a program that ended says nothing about the terminal now.
            guard session.status != .exited, session.status != .error, session.status != .closed,
                  let state = facts.programState(of: session) else { return session }
            var copy = session
            copy.programState = state
            return copy
        }
    }

    /// Opens a row's thread. Its unread mark goes, and a thread found by a message opens at that message
    /// (RN `HomeScreen.tsx:552`).
    func openThread(_ thread: ThreadSummary, in workspace: WorkspaceViewModel, jump: ThreadHistoryJump = .shared) {
        if let facts = (workspace.client as? any ThreadListRoutingClient)?.listFacts {
            if facts.manualUnread.clear([thread.id]) { liveLifecycleToken &+= 1 }
            let query = isSearchPresented ? searchQuery.trimmingCharacters(in: .whitespacesAndNewlines) : ""
            if !query.isEmpty, let messageID = facts.searchMatch(threadID: thread.id, query: query) {
                jump.request(threadID: thread.id, messageID: messageID, query: query)
            }
        }
        workspace.openThread(id: thread.id, machineID: thread.machineID)
    }
}
