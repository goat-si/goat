import SwiftUI

/// Owns one terminal model per pushed ThreadTerminal route (ThreadTerminalRouteScreen.tsx:99-107).
struct TerminalRouteScreen: View {
    @State private var viewModel: TerminalViewModel
    init(ref: GoatThreadRef, target: GoatTerminalTarget, client: any GoatCoreClientProtocol) {
        _viewModel = State(initialValue: TerminalViewModel(threadID: ref.threadId, client: client,
                                                         environmentID: ref.environmentId, target: target))
    }
    var body: some View { TerminalView(viewModel: viewModel) }
}
