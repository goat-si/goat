import SwiftUI

/// Owns one terminal model per pushed ThreadTerminal route (ThreadTerminalRouteScreen.tsx:99-107).
struct TerminalRouteScreen: View {
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    @State private var viewModel: TerminalViewModel
    private let ref: GoatThreadRef

    init(ref: GoatThreadRef, target: GoatTerminalTarget, client: any GoatCoreClientProtocol) {
        self.ref = ref
        _viewModel = State(initialValue: TerminalViewModel(threadID: ref.threadId, client: client,
                                                         environmentID: ref.environmentId, target: target))
    }

    var body: some View {
        // Attach output (RN TerminalOverlayControls.tsx:245-251, TerminalContextSheet.tsx): the lines picked from the
        // surface's visible output go to the thread's draft and the terminal returns to the thread.
        TerminalView(viewModel: viewModel, attachOutput: viewModel.activeSession == nil ? nil : { attachOutput($0) })
    }

    private func attachOutput(_ selection: TerminalContextSelection) {
        guard let session = viewModel.activeSession else { return }
        do {
            try TerminalAttachOutput.attach(
                sessionID: session.sessionID,
                label: session.metadata.title,
                selection: selection,
                thread: ref
            )
            navigator?.goBack()
        } catch {
            viewModel.showOutputError(error.localizedDescription)
        }
    }
}
