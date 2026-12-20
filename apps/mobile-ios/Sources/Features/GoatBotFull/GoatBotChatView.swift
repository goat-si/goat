import SwiftUI

/// The native GOAT Bot chat (RN GoatBotScreen.tsx): header, chat tabs, proactive briefing, feed, live status,
/// approvals above the composer, and the composer.
public struct GoatBotChatView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: GoatBotFullViewModel
    /// Non-scrolling, non-interactive composition for headless renders.
    let staticLayout: Bool
    @State private var feedWidth: CGFloat = 390
    /// The briefing's and the approvals' own heights, measured; each caps its scroll so it never takes more than it needs.
    @State private var briefingHeight: CGFloat = 0
    @State private var approvalsHeight: CGFloat = 0
    @State private var isFindOpen = false
    @State private var findViewModel = ConversationFindViewModel()

    public init(viewModel: GoatBotFullViewModel) {
        self.init(viewModel: viewModel, staticLayout: false)
    }

    init(viewModel: GoatBotFullViewModel, staticLayout: Bool) {
        self.viewModel = viewModel
        self.staticLayout = staticLayout
    }

    public var body: some View {
        Group {
            if staticLayout {
                staticColumn
            } else {
                liveColumn
            }
        }
        .background(ThreadRNFeedStyle.threadCanvas(for: palette).color.ignoresSafeArea())
        .task {
            guard !staticLayout else { return }
            await viewModel.start()
        }
        .onChange(of: viewModel.rows) { _, rows in
            guard isFindOpen else { return }
            syncFindEntries(rows)
        }
        .confirmationDialog(
            GoatBotChatCopy.closeTitle,
            // Dismissal runs the cancel-role button; the setter stays empty so Confirm still finds the pending chat.
            isPresented: Binding(get: { viewModel.pendingCloseChatID != nil }, set: { _ in }),
            titleVisibility: .visible
        ) {
            Button(GoatBotChatCopy.closeConfirm, role: .destructive) { Task { await viewModel.confirmCloseChat() } }
            Button(GoatBotChatCopy.cancel, role: .cancel) { viewModel.cancelCloseChat() }
        } message: {
            Text(GoatBotChatCopy.closeMessage)
        }
        .alert(
            GoatBotChatCopy.resetMemoryTitle(viewModel.bot?.name ?? ""),
            isPresented: Binding(get: { viewModel.pendingMemoryReset }, set: { _ in })
        ) {
            Button(GoatBotChatCopy.cancel, role: .cancel) { viewModel.cancelResetBotMemory() }
            Button(GoatBotChatCopy.resetBotMemory, role: .destructive) { Task { await viewModel.confirmResetBotMemory() } }
        } message: {
            Text(GoatBotChatCopy.resetMemoryMessage(viewModel.bot?.name ?? ""))
        }
        .alert(item: Binding(get: { viewModel.alert }, set: { if $0 == nil { viewModel.dismissAlert() } })) { alert in
            Alert(title: Text(alert.title), message: Text(alert.message))
        }
        .alert(
            item: Binding(get: { viewModel.attachmentAlert }, set: { if $0 == nil { viewModel.dismissAttachmentAlert() } })
        ) { alert in
            Alert(title: Text(alert.title), message: Text(alert.message))
        }
    }

    /// The live screen keeps the composer, and the / and @ menu inside it, above the keyboard. RN lifts the whole column
    /// with KeyboardAvoidingView (GoatBotScreen.tsx:282-289, 949-954), pins the briefing above the feed at its own
    /// height (up to three items until Show all, MobileProactiveBriefingCard.tsx:98), shows approvals in the feed, and
    /// lets the feed (`flex: 1`) shrink to nothing. Here only the header, chat tabs and composer keep their height;
    /// the feed gives way first, then the briefing and the approvals (RN's 240 pt cap, ChildThreadApprovals.tsx:117)
    /// share what is left, each never taller than itself. RN needs no such give because its header and chat tabs sit in
    /// the native navigation bar, while here they take about 100 pt of the screen (a Native look deviation).
    private var liveColumn: some View {
        VStack(spacing: 0) {
            chromeTop
            if let briefing = viewModel.briefing {
                ScrollView(.vertical) {
                    GoatBotBriefingCardView(briefing: briefing, viewModel: viewModel)
                        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { briefingHeight = $0 }
                }
                .scrollBounceBehavior(.basedOnSize)
                .frame(maxHeight: briefingHeight > 0 ? briefingHeight : nil)
                .layoutPriority(1)
            }
            feedArea
                .frame(maxHeight: .infinity)
            if let banner = viewModel.banner {
                bannerView(banner)
            }
            if !viewModel.approvals.isEmpty {
                ScrollView(.vertical) {
                    approvalCards
                        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { approvalsHeight = $0 }
                }
                .scrollBounceBehavior(.basedOnSize)
                .frame(maxHeight: min(GoatBotFullMetrics.approvalsMaxHeight, approvalsHeight > 0 ? approvalsHeight : .infinity))
                .layoutPriority(1)
            }
            if viewModel.showsChatChrome {
                GoatBotComposerBar(viewModel: viewModel, staticLayout: false)
                    .layoutPriority(2)
            }
        }
    }

    /// Headless renders: one stack, nothing scrolls.
    private var staticColumn: some View {
        VStack(spacing: 0) {
            chromeTop
            if let briefing = viewModel.briefing {
                GoatBotBriefingCardView(briefing: briefing, viewModel: viewModel)
            }
            feedArea
            if let banner = viewModel.banner {
                bannerView(banner)
            }
            if !viewModel.approvals.isEmpty {
                approvalCards
            }
            if viewModel.showsChatChrome {
                GoatBotComposerBar(viewModel: viewModel, staticLayout: true)
                    .layoutPriority(1)
            }
        }
    }

    @ViewBuilder
    private var chromeTop: some View {
        if viewModel.showsChatChrome {
            GoatBotChatHeader(
                viewModel: viewModel,
                isFindOpen: isFindOpen,
                onToggleFind: toggleFind
            )
        }
        if viewModel.showsChatChrome, viewModel.showsChatSwitcher {
            GoatBotChatTabs(viewModel: viewModel, staticLayout: staticLayout)
        }
        if viewModel.showsChatChrome, isFindOpen, !staticLayout {
            ConversationFindBarView(
                viewModel: findViewModel,
                placeholder: "Find in conversation",
                onClose: {
                    isFindOpen = false
                    findViewModel.close()
                }
            )
            .padding(.horizontal, 12)
            .padding(.vertical, 6)
        }
    }

    private func toggleFind() {
        isFindOpen.toggle()
        if isFindOpen {
            syncFindEntries(viewModel.rows)
            findViewModel.open()
        } else {
            findViewModel.close()
        }
    }

    private func syncFindEntries(_ rows: [GoatBotChatRow]) {
        let entries = rows.compactMap { row -> ConversationFindEntry? in
            guard !row.text.isEmpty else { return nil }
            return ConversationFindEntry(id: row.id, text: row.text)
        }
        findViewModel.updateEntries(entries)
    }

    @ViewBuilder
    private var feedArea: some View {
        switch viewModel.loadPhase {
        case .loaded where viewModel.botUnavailable:
            Text(GoatBotChatCopy.botUnavailable)
                .font(.callout)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
                .padding(.horizontal, 24)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .failed where viewModel.showsRosterRetry:
            // RN GoatBotRouteScreen.tsx:267-286: the syncing line and a Try again pill.
            VStack(spacing: 12) {
                Text(GoatBotChatCopy.rosterSyncing)
                    .font(.callout)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.center)
                Button(GoatBotChatCopy.tryAgain) { viewModel.retry() }
                    .font(.callout.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .buttonStyle(.plain)
                    .padding(.horizontal, 16)
                    .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.rowSelected.color, in: Capsule())
            }
            .padding(.horizontal, 24)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .failed(let message) where viewModel.rows.isEmpty:
            Button(message) { viewModel.retry() }
                .font(.callout)
                .foregroundStyle(palette.danger.color)
                .buttonStyle(.plain)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .loading where viewModel.rows.isEmpty:
            ProgressView()
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        default:
            if staticLayout {
                feedStack(width: feedWidth)
            } else {
                ScrollView {
                    feedStack(width: feedWidth)
                }
                .defaultScrollAnchor(.bottom)
                .scrollDismissesKeyboard(.interactively)
                .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { feedWidth = $0 }
            }
        }
    }

    private func feedStack(width: CGFloat) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if viewModel.rows.isEmpty, viewModel.loadPhase == .loaded, let bot = viewModel.bot {
                GoatBotEmptyChatView(
                    botName: bot.name,
                    isConnected: bot.isConnected,
                    isMember: !bot.isMain,
                    canSend: viewModel.chatCanSend
                ) { draft in
                    viewModel.applyStarterDraft(draft)
                }
            } else {
                GoatBotChatFeedContent(viewModel: viewModel, width: width - 2 * GoatBotFullMetrics.feedGutter)
            }
            if let phase = viewModel.liveStatus {
                GoatBotLiveStatusFooter(phase: phase)
                    .padding(.horizontal, GoatBotFullMetrics.feedGutter)
            }
        }
        .padding(.bottom, 12)
    }

    @ViewBuilder
    /// The approval cards; the live column scrolls them inside its cap.
    private var approvalCards: some View {
        VStack(spacing: 0) {
            ForEach(viewModel.approvals) { approval in
                GoatBotApprovalCard(
                    approval: approval,
                    isResponding: viewModel.approvalsInFlight.contains(approval.requestID),
                    isClosed: viewModel.closedApprovalIDs.contains(approval.requestID),
                    error: viewModel.approvalErrors[approval.requestID]
                ) { decision in
                    Task { await viewModel.respond(to: approval, decision: decision) }
                }
            }
        }
    }

    private func bannerView(_ message: String) -> some View {
        HStack(spacing: 8) {
            Button(message) { viewModel.retry() }
                .font(.footnote)
                .foregroundStyle(palette.danger.color)
                .buttonStyle(.plain)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button {
                viewModel.dismissBanner()
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss")
        }
        .padding(.horizontal, GoatBotFullMetrics.feedGutter)
    }
}

/// RN GoatBotHeaderFace: the bot's face, name and chevron pill (opens Home), adjacent `+` New chat circle,
/// and trailing Find button.
struct GoatBotChatHeader: View {
    @Environment(\.goatPalette) private var palette
    let viewModel: GoatBotFullViewModel
    let isFindOpen: Bool
    let onToggleFind: () -> Void

    private var pillFill: Color {
        RNWorkspaceSurfaces.isDark(palette)
            ? palette.card.color
            : GoatHexColor(hex: 0xEFF1F5).color
    }

    var body: some View {
        GoatBotGlassGroup(spacing: 8) {
            HStack(spacing: 6) {
                Button {
                    viewModel.navigation.openHome()
                } label: {
                    HStack(spacing: 8) {
                        GoatBotGlyphView(size: 28, inkColor: palette.icon.color, eyeColor: palette.card.color)
                        Text(viewModel.bot?.name ?? "")
                            .font(.headline)
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)
                        Image(systemName: "chevron.down")
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(palette.iconMuted.color)
                            .accessibilityHidden(true)
                    }
                    .padding(.leading, 6)
                    .padding(.trailing, 12)
                    .padding(.vertical, 4)
                    .background(pillFill, in: Capsule())
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)

                if viewModel.canOpenNewChat {
                    Button {
                        Task { await viewModel.newChat() }
                    } label: {
                        Image(systemName: "plus")
                            .font(.system(size: 16, weight: .medium))
                            .foregroundStyle(palette.icon.color)
                            .frame(width: 36, height: 36)
                            .background(pillFill, in: Circle())
                            .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                            .contentShape(Circle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("New chat")
                }

                Spacer(minLength: 8)

                Button(action: onToggleFind) {
                    Image(systemName: isFindOpen ? "xmark" : "magnifyingglass")
                        .font(.system(size: 16, weight: .medium))
                        .foregroundStyle(palette.icon.color)
                        .frame(width: GoatTokens.Layout.headerActionButtonSize, height: GoatTokens.Layout.headerActionButtonSize)
                        .goatBotFloatingChrome(Circle())
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(isFindOpen ? "Close find" : "Find in conversation")
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 4)
    }
}

/// RN MobileBotChatSwitcher: chips for each open chat; long press closes any but the first.
/// Uses `LazyHStack` inside `ScrollViewReader` so 64+ open chat tabs scroll smoothly without eager layout cost.
struct GoatBotChatTabs: View {
    @Environment(\.goatPalette) private var palette
    let viewModel: GoatBotFullViewModel
    let staticLayout: Bool

    var body: some View {
        Group {
            if staticLayout {
                HStack(spacing: 4) { chipItems }
                    .padding(.horizontal, 12)
            } else {
                ScrollViewReader { proxy in
                    ScrollView(.horizontal, showsIndicators: false) {
                        LazyHStack(spacing: 4) { chipItems }
                            .padding(.horizontal, 12)
                    }
                    .onChange(of: viewModel.chatID) { _, selectedID in
                        guard let selectedID else { return }
                        withAnimation(.easeOut(duration: 0.18)) {
                            proxy.scrollTo(selectedID, anchor: .center)
                        }
                    }
                }
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Chats")
    }

    @ViewBuilder
    private var chipItems: some View {
        ForEach(Array(viewModel.chats.enumerated()), id: \.element.id) { index, chat in
            let selected = chat.id == viewModel.chatID
            Button {
                viewModel.selectChat(chat.id)
            } label: {
                Text(chat.title)
                    .font(.subheadline.weight(selected ? .semibold : .regular))
                    .foregroundStyle(selected ? palette.foreground.color : palette.foregroundMuted.color)
                    .lineLimit(1)
                    .padding(.horizontal, 14)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .frame(maxWidth: GoatBotFullMetrics.chatChipMaxWidth)
                    .background {
                        if selected {
                            Capsule().fill(Color.clear).goatBotFloatingChrome(Capsule())
                        }
                    }
            }
            .id(chat.id)
            .buttonStyle(.plain)
            .simultaneousGesture(LongPressGesture().onEnded { _ in
                if index > 0 { viewModel.requestCloseChat(chat.id) }
            })
            .accessibilityAddTraits(selected ? [.isSelected] : [])
            .accessibilityHint(index == 0 ? "" : "Long press to close this chat")
        }
    }
}

