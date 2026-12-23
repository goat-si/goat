import SwiftUI

/// The Threads tab's alerts, its rename and delete questions, and the custom snooze sheet.
struct ThreadsDialogs: ViewModifier {
    @Bindable var viewModel: ThreadsViewModel
    let client: any GoatCoreClientProtocol
    let refresh: @MainActor () async -> Void
    @Environment(\.goatPalette) private var palette

    func body(content: Content) -> some View {
        content
            .alert(viewModel.alert?.title ?? "", isPresented: Binding(
                get: { viewModel.alert != nil }, set: { if !$0 { viewModel.alert = nil } }
            )) {
                Button("OK", role: .cancel) {}
            } message: {
                Text(viewModel.alert?.message ?? "")
            }
            .alert("Rename thread", isPresented: Binding(
                get: { viewModel.renameTarget != nil }, set: { if !$0 { viewModel.renameTarget = nil } }
            ), presenting: viewModel.renameTarget) { thread in
                TextField("Rename thread", text: $viewModel.renameText)
                Button("Cancel", role: .cancel) {}
                Button("Rename") {
                    let title = viewModel.renameText
                    Task { await viewModel.commitRename(thread, title: title, client: client, refresh: refresh) }
                }
            }
            .confirmationDialog("Delete thread?", isPresented: Binding(
                get: { viewModel.deleteTarget != nil }, set: { if !$0 { viewModel.deleteTarget = nil } }
            ), titleVisibility: .visible, presenting: viewModel.deleteTarget) { thread in
                Button("Delete", role: .destructive) {
                    Task { await viewModel.confirmDelete(thread, client: client, refresh: refresh) }
                }
                Button("Cancel", role: .cancel) {}
            } message: { thread in
                Text(viewModel.deletionMessage(for: thread))
            }
            .sheet(item: $viewModel.customSnoozeTarget) { thread in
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
