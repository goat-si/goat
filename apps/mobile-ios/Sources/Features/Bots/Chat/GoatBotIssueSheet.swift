import SwiftUI

extension View {
    /// Links in a bot's message open in the app first (`GoatBotFullViewModel.openChatLink`).
    func goatBotChatLinks(_ viewModel: GoatBotFullViewModel) -> some View {
        environment(\.openURL, OpenURLAction { viewModel.openChatLink($0) ? .handled : .discarded })
    }
}

/// An issue a message links to, over the chat.
struct GoatBotIssueSheet: View {
    @Environment(\.locale) private var locale
    let destination: GoatBotIssueDestination
    let client: any ForgeIssuesClientProtocol
    let onClose: () -> Void

    var body: some View {
        NavigationStack {
            ForgeIssueDetailView(
                environmentID: destination.project.environmentId,
                cwd: destination.project.workspaceRoot,
                issueRef: destination.issue,
                client: client
            )
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(GoatL10n.string(.actionClose, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), action: onClose)
                }
            }
        }
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
    }
}
