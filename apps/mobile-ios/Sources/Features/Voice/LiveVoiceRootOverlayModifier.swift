import SwiftUI

public extension EnvironmentValues {
    /// The window's root voice overlay. Nil when `liveVoiceOverlayMount` is not installed above this view; composers then
    /// keep calls and dictation to themselves, because nothing else would show that the microphone is open.
    @Entry var liveVoiceRootHostID: UUID?
}

/// App-root host of the running call and dictation (RN `GlobalVoiceInputControl.tsx`). On iOS both live in their own window
/// above the app's (RN `FullWindowOverlay`), so sheets and full-screen covers never hide a control of the open microphone.
public struct LiveVoiceRootOverlayModifier: ViewModifier {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.scenePhase) private var scenePhase
    #if os(iOS)
    @Environment(\.colorScheme) private var colorScheme
    @State private var regions = VoiceOverlayRegions()
    #endif
    private let store: ThreadLiveVoiceSessionStore
    private let dictation: GlobalVoiceInputStore
    private let navigator: GoatNavigator?
    @State private var hostID = UUID()
    @State private var isDictationPillExpanded = false

    public init(store: ThreadLiveVoiceSessionStore, dictation: GlobalVoiceInputStore, navigator: GoatNavigator?) {
        self.store = store
        self.dictation = dictation
        self.navigator = navigator
    }

    public func body(content: Content) -> some View {
        mount(
            content
                .environment(\.liveVoiceRootHostID, hostID)
                .accessibilityHidden(store.isPresentingCall(from: hostID))
        )
            // A tap anywhere else closes the opened dictation pill and still reaches what was tapped.
            .simultaneousGesture(
                TapGesture().onEnded { isDictationPillExpanded = false },
                including: isDictationPillExpanded ? .all : .subviews
            )
            .onChange(of: openedThread) { _, thread in
                if let thread, store.presenterID == hostID { store.followOpenedThread(thread) }
            }
            // The window that shows the controls is going away, also when another window of the app stays open.
            .onChange(of: scenePhase) { _, next in
                if next == .active, store.presenterID == hostID { Task { await store.handleForegroundTransition() } }
                guard next == .background else { return }
                if store.presenterID == hostID { Task { await store.handleBackgroundTransition() } }
                if let session = dictation.session, session.hostID == hostID {
                    Task { await session.voice.handleBackgroundTransition() }
                }
            }
    }

    /// The thread on screen under any sheet, or nil on other pages: only opening a thread moves a call.
    private var openedThread: GoatThreadRef? {
        guard case let .thread(.existing(thread))? = navigator?.path.last else { return nil }
        return thread
    }

    private func mount(_ content: some View) -> some View {
        let overlay = LiveVoiceRootOverlay(
            store: store,
            dictation: dictation,
            hostID: hostID,
            onOpenThread: navigator.map { navigator in { navigator.openThreadFromLiveCall($0) } },
            isDictationPillExpanded: $isDictationPillExpanded
        )
        #if os(iOS)
        return content.background(
            VoiceOverlayWindowHost(
                overlay: AnyView(
                    overlay
                        .environment(\.goatPalette, palette)
                        .environment(\.locale, locale)
                        .environment(\.dynamicTypeSize, dynamicTypeSize)
                        .environment(\.voiceOverlayRegions, regions)
                ),
                regions: regions,
                colorScheme: colorScheme,
                isPresentingCall: store.isPresentingCall(from: hostID),
                hasContent: (store.presenterID == hostID && store.hasContent)
                    || dictation.floatingSession(hostID: hostID) != nil
            )
            .allowsHitTesting(false)
            .accessibilityHidden(true)
        )
        #else
        return content.overlay { overlay }
        #endif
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

extension GoatNavigator {
    /// Shows a thread picked during a call. The call can lie over open sheets; those close so the thread is visible.
    func openThreadFromLiveCall(_ ref: GoatThreadRef) {
        if presentations.isEmpty {
            openLinkedThread(ref)
        } else {
            aboveLocalSheets { $0.selectDetail(.thread(.existing(ref))) }
        }
    }
}

/// The two pills and the full-screen call.
struct LiveVoiceRootOverlay: View {
    /// RN keeps the pill clear of the navigation header above and the composer below.
    static let headerClearance: CGFloat = 52
    static let composerClearance: CGFloat = 76

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let store: ThreadLiveVoiceSessionStore
    let dictation: GlobalVoiceInputStore
    let hostID: UUID
    let onOpenThread: ((GoatThreadRef) -> Void)?
    @Binding var isDictationPillExpanded: Bool
    @State private var callPillRestsAtBottom = false
    @GestureState private var callPillDrag: CGFloat = 0

    var body: some View {
        Color.clear
            .allowsHitTesting(false)
            .overlay { callPill }
            .overlay(alignment: .bottomTrailing) {
                if dictation.floatingSession(hostID: hostID) != nil {
                    EdgeDictationPillView(store: dictation, hostID: hostID, isExpanded: $isDictationPillExpanded)
                        .voiceOverlayRegion("dictation")
                        .padding(.bottom, Self.composerClearance)
                }
            }
            .modifier(
                ThreadLiveVoicePresentationModifier(store: store, presenterID: hostID, ownsLifecycle: false, onOpenThread: onOpenThread)
            )
    }

    @ViewBuilder
    private var callPill: some View {
        if store.presenterID == hostID, store.showsMinimizedPill {
            GeometryReader { proxy in
                let travel = max(0, proxy.size.height - Self.headerClearance - Self.composerClearance - LiveCallPillView.height)
                let rest = callPillRestsAtBottom ? travel : 0
                LiveCallPillView(store: store)
                    .voiceOverlayRegion("call")
                    .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                    .frame(maxWidth: .infinity)
                    .offset(y: Self.headerClearance + min(travel, max(0, rest + callPillDrag)))
                    .animation(reduceMotion ? nil : .snappy(duration: 0.22), value: callPillRestsAtBottom)
                    // Before the buttons: a drag that starts on End must never hang up.
                    .highPriorityGesture(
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
