import SwiftUI

/// RN `handleBack` (`ThreadTerminalRouteScreen.tsx:660-672`) and `useTerminalExitNavigation` (`:16-37`): leave the
/// terminal for the screen under it, or, when nothing is under it (the iPad split view's detail root), put the
/// terminal's thread in its place.
@MainActor
func leaveTerminal(navigator: GoatNavigator, thread: GoatThreadRef) {
    let underneath = !navigator.presentations.isEmpty || navigator.path.count > 1 || !navigator.usesColumns
    if underneath {
        navigator.goBack()
    } else {
        navigator.selectDetail(.thread(.existing(thread)))
    }
}

/// RN shows "Back to chat" in place of the system back in split view (`TerminalHeader.tsx:58-61`,
/// `AppBar.tsx:78-81,133-140`). Renders and tests can set the layout; the app reads the shell's columns.
@MainActor
func terminalShowsBackToChat(navigator: GoatNavigator?, headerLayout: ThreadHeaderLayout?) -> Bool {
    if let headerLayout { return headerLayout.usesSplitView }
    return navigator?.usesColumns ?? false
}
