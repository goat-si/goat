import SwiftUI

public extension EnvironmentValues {
    /// The window's root voice overlay. Nil when `liveVoiceOverlayMount` is not installed above this view; composers then
    /// keep calls and dictation to themselves, because nothing else would show that the microphone is open.
    @Entry var liveVoiceRootHostID: UUID?
}

/// Which view presents an expanded call. UIKit cannot present from the root while a sheet covers it, so a composer
/// inside a presented layer presents the call itself.
enum LiveVoicePresenter {
    static func resolve(rootHostID: UUID?, composerID: UUID, isInsidePresentedLayer: Bool) -> UUID {
        guard let rootHostID, !isInsidePresentedLayer else { return composerID }
        return rootHostID
    }
}

/// App-root host of the running call and dictation (RN `GlobalVoiceInputControl.tsx`): the call pill, the full-screen
/// call and the dictation pill, over every tab and pushed page.
public struct LiveVoiceRootOverlayModifier: ViewModifier {
    /// RN keeps the pill clear of the navigation header above and the composer below.
    private static let headerClearance: CGFloat = 52
    private static let composerClearance: CGFloat = 76

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    private let store: ThreadLiveVoiceSessionStore
    private let dictation: GlobalVoiceInputStore
    private let navigator: GoatNavigator?
    @State private var hostID = UUID()
    @State private var isDictationPillExpanded = false
    @State private var callPillRestsAtBottom = false
    @GestureState private var callPillDrag: CGFloat = 0

    public init(store: ThreadLiveVoiceSessionStore, dictation: GlobalVoiceInputStore, navigator: GoatNavigator?) {
        self.store = store
        self.dictation = dictation
        self.navigator = navigator
    }

    public func body(content: Content) -> some View {
        content
            .environment(\.liveVoiceRootHostID, hostID)
            // A tap anywhere else closes the opened dictation pill and still reaches what was tapped.
            .simultaneousGesture(
                TapGesture().onEnded { isDictationPillExpanded = false },
                including: isDictationPillExpanded ? .all : .subviews
            )
            .overlay { callPill }
            .overlay(alignment: .bottomTrailing) {
                EdgeDictationPillView(store: dictation, hostID: hostID, isExpanded: $isDictationPillExpanded)
                    .padding(.bottom, Self.composerClearance)
            }
            .modifier(
                ThreadLiveVoicePresentationModifier(
                    store: store,
                    presenterID: hostID,
                    ownsLifecycle: true,
                    onOpenThread: navigator.map { navigator in
                        { ref in _ = navigator.openLinkedThread(ref) }
                    }
                )
            )
            .onChange(of: navigator?.presentations.isEmpty ?? true) { _, isEmpty in
                if isEmpty { store.presentedLayersDidClose(hostID: hostID) }
            }
    }

    @ViewBuilder
    private var callPill: some View {
        if store.hostID == hostID, store.showsMinimizedPill {
            GeometryReader { proxy in
                let travel = max(0, proxy.size.height - Self.headerClearance - Self.composerClearance - LiveCallPillView.height)
                let rest = callPillRestsAtBottom ? travel : 0
                LiveCallPillView(store: store, presenterID: hostID)
                    .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                    .frame(maxWidth: .infinity)
                    .offset(y: Self.headerClearance + min(travel, max(0, rest + callPillDrag)))
                    .animation(reduceMotion ? nil : .snappy(duration: 0.22), value: callPillRestsAtBottom)
                    .simultaneousGesture(
                        DragGesture(minimumDistance: 8, coordinateSpace: .global)
                            .updating($callPillDrag) { value, drag, _ in drag = value.translation.height }
                            .onEnded { value in
                                callPillRestsAtBottom = rest + value.translation.height > travel / 2
                            }
                    )
            }
        }
    }
}

public extension View {
    /// Keeps Live Voice calls and dictation running across the app. Attach once per window, directly on
    /// `WorkspaceShellView` and inside its palette environment:
    /// `.liveVoiceOverlayMount(store: .shared, navigator: workspaceViewModel.navigator)`
    func liveVoiceOverlayMount(
        store: ThreadLiveVoiceSessionStore,
        dictation: GlobalVoiceInputStore = .shared,
        navigator: GoatNavigator? = nil
    ) -> some View {
        modifier(LiveVoiceRootOverlayModifier(store: store, dictation: dictation, navigator: navigator))
    }
}
