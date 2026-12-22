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
