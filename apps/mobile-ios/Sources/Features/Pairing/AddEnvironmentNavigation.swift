import Foundation

extension GoatNavigator {
    /// RN leaveSettingsPage (settings-navigation.ts:125-136): a Settings page that finished its job. With columns
    /// and the page first beside the Settings list, the fallback page replaces it so the detail column is not left
    /// empty; otherwise it goes back.
    public func leaveSettingsPage(fallback: GoatRouteName) {
        if usesColumns, isSettingsOpen, presentations.isEmpty, path.count == 1,
           let page = GoatRoute.settingsPageRoute(fallback), canOpen(fallback) {
            openSettings(page)
        } else {
            goBack()
        }
    }
}
