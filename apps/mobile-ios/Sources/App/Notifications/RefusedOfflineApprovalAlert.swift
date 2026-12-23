import SwiftUI

extension View {
    /// Tells the person about an answer that a machine did not take after it came back, and offers its thread.
    func refusedOfflineApprovalAlert(
        store: RefusedOfflineApprovalStore = .shared, openThread: @escaping (GoatThreadRef) -> Void
    ) -> some View {
        modifier(RefusedOfflineApprovalAlertModifier(store: store, openThread: openThread))
    }
}

private struct RefusedOfflineApprovalAlertModifier: ViewModifier {
    let store: RefusedOfflineApprovalStore
    let openThread: (GoatThreadRef) -> Void
    @State private var shown: RefusedOfflineApproval?

    private var korean: Bool { GoatL10n.isKoreanLocale(GoatL10n.activeLocale) }

    func body(content: Content) -> some View {
        content
            .onAppear(perform: showNext)
            .onReceive(NotificationCenter.default.publisher(for: .goatOfflineApprovalRefused).receive(on: DispatchQueue.main)) { _ in
                showNext()
            }
            .alert(
                shown?.title(korean: korean) ?? "",
                isPresented: Binding(get: { shown != nil }, set: { if !$0 { finish() } }),
                presenting: shown
            ) { approval in
                Button(korean ? "스레드 열기" : "Open thread") {
                    finish()
                    openThread(approval.threadRef)
                }
                Button(korean ? "확인" : "OK", role: .cancel) { finish() }
            } message: { approval in
                Text(approval.message(korean: korean))
            }
    }

    private func showNext() {
        if shown == nil { shown = store.pending.first }
    }

    private func finish() {
        guard let approval = shown else { return }
        shown = nil
        store.acknowledge(approval.id)
        // The next one after this alert has closed: SwiftUI drops an alert presented while another is closing.
        Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(600))
            showNext()
        }
    }
}
