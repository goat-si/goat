import SwiftUI

/// An issue whose link was tapped in a terminal.
struct TerminalOpenedIssue: Identifiable {
    var id: String { ref.storageKey }
    let ref: ForgeIssueRef
    let environmentID: String
    let cwd: String
    let client: any ForgeIssuesClientProtocol
}

/// The app's own issue screen over the terminal. Issues have no route of their own, so it is a sheet.
struct TerminalIssueSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.locale) private var locale
    let opened: TerminalOpenedIssue
    let threadID: String?

    var body: some View {
        NavigationStack {
            ForgeIssueDetailView(
                environmentID: opened.environmentID, cwd: opened.cwd, issueRef: opened.ref, threadID: threadID, client: opened.client
            )
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(GoatL10n.string(.actionDone, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))) { dismiss() }
                }
            }
        }
    }
}
