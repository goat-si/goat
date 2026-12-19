import SwiftUI

/// The native GOAT Bot chat (RN GoatBotScreen.tsx): header, chat tabs, proactive briefing, feed, live status,
/// approvals pinned above the composer, and the composer.
public struct GoatBotChatView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: GoatBotFullViewModel
    /// Non-scrolling, non-interactive composition for headless renders.
    let staticLayout: Bool
    @State private var feedWidth: CGFloat = 390

    public init(viewModel: GoatBotFullViewModel) {
        self.init(viewModel: viewModel, staticLayout: false)
    }

    init(viewModel: GoatBotFullViewModel, staticLayout: Bool) {
        self.viewModel = viewModel
        self.staticLayout = staticLayout
    }

    public var body: some View {
        VStack(spacing: 0) {
            if viewModel.showsChatChrome {
                GoatBotChatHeader(viewModel: viewModel)
            }
            if viewModel.showsChatChrome, viewModel.showsChatSwitcher {
                GoatBotChatTabs(viewModel: viewModel, staticLayout: staticLayout)
            }
            if let briefing = viewModel.briefing {
                GoatBotBriefingCardView(briefing: briefing, viewModel: viewModel)
            }
            feedArea
            if let banner = viewModel.banner {
                bannerView(banner)
            }
            if !viewModel.approvals.isEmpty {
                approvalsArea
            }
            if viewModel.showsChatChrome {
                GoatBotComposerBar(viewModel: viewModel, staticLayout: staticLayout)
                    // The feed yields first, so the / and @ menu keeps its rows (up to its 220pt cap).
                    .layoutPriority(1)
            }
        }
        .background(palette.screen.color.ignoresSafeArea())
        .task {
            guard !staticLayout else { return }
            await viewModel.start()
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
            GoatBotChatFeedContent(viewModel: viewModel, width: width - 2 * GoatBotFullMetrics.feedGutter)
            if let phase = viewModel.liveStatus {
                GoatBotLiveStatusFooter(phase: phase)
                    .padding(.horizontal, GoatBotFullMetrics.feedGutter)
            }
        }
        .padding(.bottom, 12)
    }

    @ViewBuilder
    private var approvalsArea: some View {
        let cards = VStack(spacing: 0) {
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
        if staticLayout {
            cards
        } else {
            ScrollView { cards }
                .scrollBounceBehavior(.basedOnSize)
                .frame(maxHeight: GoatBotFullMetrics.approvalsMaxHeight)
                .fixedSize(horizontal: false, vertical: true)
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

/// RN GoatBotHeaderFace: the bot's face and name (opens its Home) and New chat where chat tabs are supported.
struct GoatBotChatHeader: View {
    @Environment(\.goatPalette) private var palette
    let viewModel: GoatBotFullViewModel

    var body: some View {
        GoatBotGlassGroup(spacing: 8) {
            HStack(spacing: 8) {
                Button {
                    viewModel.navigation.openHome()
                } label: {
                    HStack(spacing: 8) {
                        GoatBotGlyphView(size: 28, inkColor: palette.icon.color, eyeColor: palette.card.color)
                        Text(viewModel.bot?.name ?? "")
                            .font(.headline)
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)
                    }
                    .padding(.leading, 6)
                    .padding(.trailing, 14)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .goatBotFloatingChrome(Capsule())
                }
                .buttonStyle(.plain)
                Spacer(minLength: 8)
                if viewModel.canOpenNewChat {
                    Button {
                        Task { await viewModel.newChat() }
                    } label: {
                        Image(systemName: "plus")
                            .font(.system(size: 17, weight: .medium))
                            .foregroundStyle(palette.icon.color)
                            .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                            .goatBotFloatingChrome(Circle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("New chat")
                }
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
    }
}

/// RN MobileBotChatSwitcher: chips for each open chat; long press closes any but the first.
struct GoatBotChatTabs: View {
    @Environment(\.goatPalette) private var palette
    let viewModel: GoatBotFullViewModel
    let staticLayout: Bool

    var body: some View {
        Group {
            if staticLayout {
                chips
            } else {
                ScrollView(.horizontal, showsIndicators: false) { chips }
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Chats")
    }

    private var chips: some View {
        HStack(spacing: 4) {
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
                .buttonStyle(.plain)
                .simultaneousGesture(LongPressGesture().onEnded { _ in
                    if index > 0 { viewModel.requestCloseChat(chat.id) }
                })
                .accessibilityAddTraits(selected ? [.isSelected] : [])
                .accessibilityHint(index == 0 ? "" : "Long press to close this chat")
            }
        }
        .padding(.horizontal, 12)
    }
}

