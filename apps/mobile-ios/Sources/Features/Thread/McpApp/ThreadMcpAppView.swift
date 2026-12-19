import SwiftUI

#if canImport(WebKit)
struct ThreadMcpAppView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var scheme
    @Environment(\.threadMcpAppFeed) private var feed
    @StateObject private var runtime: ThreadMcpAppRuntime
    let reference: GoatMcpAppReference

    init(client: any GoatCoreMcpAppClient, viewModel: ThreadDetailViewModel, machine: GoatMcpAppMachine?,
         reference: GoatMcpAppReference, itemID: String, openURL: @escaping @MainActor (URL) async -> Bool) {
        self.reference = reference
        _runtime = StateObject(wrappedValue: ThreadMcpAppRuntime(client: client, viewModel: viewModel, machine: machine,
            reference: reference, slotID: "mcp:\(itemID):\(reference.attachmentID)", openURL: openURL))
    }

    var body: some View {
        GeometryReader { geometry in
            Group {
                switch runtime.status {
                case .loading:
                    ThreadMcpAppPlaceholder(message: "Loading app…", reload: nil)
                case .ready:
                    if let coordinator = runtime.coordinator { ThreadMcpAppWebView(coordinator: coordinator) }
                case .navigated:
                    ThreadMcpAppPlaceholder(message: "This app navigated away.", reload: { Task { await runtime.reload() } })
                case .failed(let message):
                    ThreadMcpAppPlaceholder(message: message, reload: { Task { await runtime.reload() } })
                }
            }
            .onAppear { runtime.updateContext(palette: palette, dark: scheme == .dark, width: geometry.size.width) }
            .onChange(of: geometry.size.width) { _, width in runtime.updateContext(palette: palette, dark: scheme == .dark, width: width) }
            .onChange(of: palette) { _, palette in runtime.updateContext(palette: palette, dark: scheme == .dark, width: geometry.size.width) }
            .onChange(of: scheme) { _, scheme in runtime.updateContext(palette: palette, dark: scheme == .dark, width: geometry.size.width) }
        }
        .frame(height: runtime.height)
        .task { await runtime.start() }
        .onChange(of: reference) { _, next in Task { await runtime.refresh(reference: next) } }
        .onChange(of: feed) { _, _ in Task { await runtime.refresh(reference: reference) } }
        .onDisappear { runtime.stop() }
        .sheet(item: $runtime.confirmation, onDismiss: { runtime.decline() }) { confirmation in
            ThreadMcpAppConfirmationView(confirmation: confirmation, answer: runtime.answer)
        }
    }
}

struct ThreadMcpAppPlaceholder: View {
    @Environment(\.goatPalette) private var palette
    let message: String
    let reload: (() -> Void)?
    var body: some View {
        VStack(spacing: 8) {
            Text(message).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
            if let reload { Button("Reload", action: reload) }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.card.color)
    }
}

struct ThreadMcpAppConfirmationView: View {
    @Environment(\.dismiss) private var dismiss
    let confirmation: ThreadMcpAppConfirmation
    let answer: (Bool) -> Void
    var body: some View {
        NavigationStack {
            ScrollView {
                Text(confirmation.detail).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading).padding()
            }
            .navigationTitle(confirmation.title)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { answer(false); dismiss() } }
                ToolbarItem(placement: .confirmationAction) { Button(confirmation.action) { answer(true); dismiss() } }
            }
        }
    }
}
#endif
