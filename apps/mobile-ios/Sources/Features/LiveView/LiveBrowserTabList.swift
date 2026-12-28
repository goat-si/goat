import Foundation

/// The browser tabs one thread has open, from the list the host sends on a subscription and the changes after it.
///
/// The host sends every tab and then an end marker (goat2-host-ws thread_feed.rs send_owners), both when the thread is
/// subscribed and again after it dropped changes. A tab that a complete list does not name is gone, even if its close was lost.
struct LiveBrowserTabList {
    private struct Entry {
        let owner: RemoteBrowserTabOwner
        let sequence: UInt64
        var title, url: String?
    }

    private var entries: [String: Entry] = [:]
    /// The tabs named since the last end marker, per subscription.
    private var named: [String: Set<String>] = [:]
    /// Tabs closed on this phone that the host still lists. A computer whose app restarted can keep such a record.
    private var closedHere: Set<String> = []

    var tabs: [RemoteBrowserTab] {
        RemoteBrowserTabs.sorted(entries.compactMap { id, entry in
            closedHere.contains(id) ? nil : RemoteBrowserTab(id: id, owner: entry.owner, title: entry.title, url: entry.url)
        })
    }

    /// False when a newer change of this tab is already known.
    mutating func apply(
        tabID: String, owner: RemoteBrowserTabOwner, sequence: UInt64, closed: Bool, subID: String, title: String? = nil, url: String? = nil
    ) -> Bool {
        if closed { named[subID]?.remove(tabID) } else { named[subID, default: []].insert(tabID) }
        if let existing = entries[tabID], sequence < existing.sequence { return false }
        if closed {
            entries[tabID] = nil
            closedHere.remove(tabID)
        } else {
            let isAgents = owner == .agent
            entries[tabID] = Entry(owner: owner, sequence: sequence, title: isAgents ? title : nil, url: isAgents ? url : nil)
        }
        return true
    }

    /// The host starts over, so names from before say nothing about what is open now.
    mutating func restartRefresh(subID: String) { named[subID] = [] }

    /// `isComplete` is the host's `tabsComplete`. Without it the list can leave open tabs out (goat2-host-screen tab_list.rs),
    /// so it removes nothing.
    mutating func finishRefresh(subID: String, isComplete: Bool) {
        let listed = named.removeValue(forKey: subID) ?? []
        guard isComplete else { return }
        entries = entries.filter { listed.contains($0.key) }
        closedHere.formIntersection(listed)
    }

    mutating func closeHere(_ tabID: String) {
        if entries[tabID] != nil { closedHere.insert(tabID) }
    }

    /// Keeps the last known tabs while the computer is away. Its next list counts its changes from the start.
    mutating func disconnect() {
        named = [:]
        entries = entries.mapValues { Entry(owner: $0.owner, sequence: 0, title: $0.title, url: $0.url) }
    }
}
