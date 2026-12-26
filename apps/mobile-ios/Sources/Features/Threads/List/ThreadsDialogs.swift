import SwiftUI

/// The Threads tab's alerts, its rename and delete questions, and the custom snooze sheet.
struct ThreadsDialogs: ViewModifier {
    @Bindable var viewModel: ThreadsViewModel
    let client: any GoatCoreClientProtocol
    let refresh: @MainActor () async -> Void
    /// False for the list under an open sheet, which shows them itself.
    var isOnTop = true
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private func localized(_ english: GoatL10nSourceText) -> String { GoatL10n.sourceText(english, locale: effectiveLocale) }

    func body(content: Content) -> some View {
        content
            .alert(viewModel.alert?.title ?? "", isPresented: Binding(
                get: { isOnTop && viewModel.alert != nil }, set: { if !$0 { viewModel.alert = nil } }
            )) {
                Button(localized("OK"), role: .cancel) {}
            } message: {
                Text(viewModel.alert?.message ?? "")
            }
            .alert(localized("Rename thread"), isPresented: Binding(
                get: { isOnTop && viewModel.renameTarget != nil }, set: { if !$0 { viewModel.renameTarget = nil } }
            ), presenting: viewModel.renameTarget) { thread in
                TextField(localized("Rename thread"), text: $viewModel.renameText)
                Button(localized("Cancel"), role: .cancel) {}
                Button(localized("Rename")) {
                    let title = viewModel.renameText
                    Task { await viewModel.commitRename(thread, title: title, client: client, refresh: refresh) }
                }
            }
            .confirmationDialog(localized("Delete thread?"), isPresented: Binding(
                get: { isOnTop && viewModel.deleteTarget != nil }, set: { if !$0 { viewModel.deleteTarget = nil } }
            ), titleVisibility: .visible, presenting: viewModel.deleteTarget) { thread in
                Button(localized("Delete"), role: .destructive) {
                    Task { await viewModel.confirmDelete(thread, client: client, refresh: refresh) }
                }
                Button(localized("Cancel"), role: .cancel) {}
            } message: { thread in
                Text(viewModel.deletionMessage(for: thread))
            }
            .confirmationDialog(localized("Stop \(GoatThreadTitle.display(viewModel.stopTarget?.title ?? ""))?"), isPresented: Binding(
                get: { isOnTop && viewModel.stopTarget != nil }, set: { if !$0 { viewModel.stopTarget = nil } }
            ), titleVisibility: .visible, presenting: viewModel.stopTarget) { thread in
                Button(localized("Stop"), role: .destructive) {
                    Task { await viewModel.confirmStop(thread, client: client, refresh: refresh) }
                }
                Button(localized("Cancel"), role: .cancel) {}
            } message: { _ in
                Text(localized("Its current run stops now. The thread and its messages stay."))
            }
            .sheet(item: Binding(get: { isOnTop ? viewModel.customSnoozeTarget : nil }, set: { viewModel.customSnoozeTarget = $0 })) { thread in
                ThreadsCustomSnoozeSheet(
                    onClose: { viewModel.customSnoozeTarget = nil },
                    onSnooze: { until in
                        viewModel.customSnoozeTarget = nil
                        Task { await viewModel.snooze(thread, until: until, client: client, refresh: refresh) }
                    }
                )
                .environment(\.goatPalette, palette)
            }
    }
}
