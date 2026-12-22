import Foundation

/// The parts of a thread's menus that change while the thread is open.
struct ThreadChromeMenus: Sendable, Equatable {
    var projectScripts: [ThreadProjectScript] = []
    var terminalSessions: [ThreadTerminalSessionSummary] = []
}

extension LiveGoatCoreClient {
    /// The project's saved scripts and the thread's terminals, from what the host already sent. Nil when the thread's
    /// computer is unknown. A thread this phone holds no card for has the project it was loaded with.
    func threadChromeMenus(threadID: String, knownProjectID: String? = nil) -> ThreadChromeMenus? {
        guard let route = try? resolveDevSurfaceThreadRoute(scopedOrRawThreadID: threadID) else { return nil }
        let projectID = frames.threadCardMetadata(
            environmentID: route.transportEnvID, rawThreadID: route.rawThreadID, remoteMachineNodeID: route.remoteMachine?.nodeID
        )?.projectID ?? knownProjectID
        return threadChromeMenus(route: route, projectID: projectID)
    }

    func threadChromeMenus(route: DevSurfaceThreadRoute, projectID: String?) -> ThreadChromeMenus {
        ThreadChromeMenus(
            projectScripts: projectScripts(route: route, projectID: projectID),
            terminalSessions: terminalSummaries(route: route)
        )
    }

    private func projectScripts(route: DevSurfaceThreadRoute, projectID: String?) -> [ThreadProjectScript] {
        guard let projectID, !projectID.isEmpty else { return [] }
        // A peer's projects are kept under its own environment once this phone is also paired with it.
        let owner = frames.catalog.transportEnvironmentID(forLocalNodeID: route.logicalEnvID) ?? route.logicalEnvID
        let store = frames.botSettings.runtimeStore
        return [owner, route.logicalEnvID].lazy
            .map { store.projectScripts(environmentID: $0, projectID: projectID) }
            .first { !$0.isEmpty }?
            .map { ThreadProjectScript(id: $0.id, label: $0.name, command: $0.command) } ?? []
    }

    /// The thread's open terminals by name. The host keeps an exited one until it is closed, so it stays listed.
    private func terminalSummaries(route: DevSurfaceThreadRoute) -> [ThreadTerminalSessionSummary] {
        frames.botSettings.terminalSessions.allEntries()
            .filter {
                $0.transportEnvironmentID == route.transportEnvID && $0.remoteMachine?.nodeID == route.remoteMachine?.nodeID
                    && $0.wireThreadID == route.rawThreadID && $0.item.status != .closed
            }
            .sorted { $0.rawTerminalID.localizedStandardCompare($1.rawTerminalID) == .orderedAscending }
            .map { entry in
                let title = entry.item.metadata.title.trimmingCharacters(in: .whitespacesAndNewlines)
                let folder = entry.item.cwd.split(separator: "/").last.map(String.init)
                return ThreadTerminalSessionSummary(
                    id: entry.item.sessionID, displayLabel: title.isEmpty ? entry.rawTerminalID : title,
                    subtitle: [entry.item.status.label, folder].compactMap { $0 }.joined(separator: " · "),
                    isLive: entry.item.status == .running || entry.item.status == .starting
                )
            }
    }

    /// Where "Open parent thread" leads (Web `ThreadHeaderBreadcrumb.tsx`): the parent, else the thread it was forked from,
    /// else the one that launched it. Only a launch can come from another computer.
    func threadParentLink(of summary: ThreadSummary, on environmentID: String) -> ThreadParentLink? {
        func clean(_ value: String?) -> String? {
            let trimmed = value?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            return trimmed.isEmpty ? nil : trimmed
        }
        guard clean(summary.sideChatOfThreadID) == nil else { return nil }
        let isLocalEdge = ["fork", "subagent"].contains(summary.lineageRelationship?.lowercased() ?? "")
        let parent: String, launcher: String?
        if let direct = clean(summary.parentThreadID) ?? (isLocalEdge ? clean(summary.lineageParentThreadID) : nil) {
            (parent, launcher) = (direct, nil)
        } else if let origin = summary.launchOrigin, let launched = clean(origin.threadID) {
            (parent, launcher) = (launched, clean(origin.environmentID))
        } else if let launched = clean(summary.lineageParentThreadID) {
            (parent, launcher) = (launched, clean(summary.launchedByEnvironmentID))
        } else {
            return nil
        }
        let named = HostScopedThreadID.environmentID(from: parent) ?? launcher ?? environmentID
        let owner = frames.catalog.transportEnvironmentID(forLocalNodeID: named) ?? named
        let scoped = HostScopedThreadID.format(environmentID: owner, threadID: HostScopedThreadID.rawThreadID(from: parent))
        guard scoped != summary.id else { return nil }
        return ThreadParentLink(
            threadID: scoped, environmentID: owner, title: clean(frames.liveThreads().first { $0.id == scoped }?.title)
        )
    }
}
