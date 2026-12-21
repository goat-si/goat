import SwiftUI

/// Unified single-row navigation bar title cluster matching RN `GoatBotHeaderTitle`:
/// bot's real face/avatar + name + chevron pill (opens Bot Home / Routines) + adjacent `+` New chat circle.
struct GoatBotToolbarTitleCluster: View {
    @Environment(\.goatPalette) private var palette
    let viewModel: GoatBotFullViewModel

    private var pillFill: Color {
        RNWorkspaceSurfaces.isDark(palette)
            ? palette.card.color
            : GoatHexColor(hex: 0xEFF1F5).color
    }

    var body: some View {
        HStack(spacing: 6) {
            Button {
                viewModel.navigation.openHome()
            } label: {
                HStack(spacing: 7) {
                    BotFaceAvatarView(
                        face: viewModel.bot?.face,
                        botID: viewModel.bot?.id ?? "goat",
                        isMain: viewModel.bot?.isMain ?? true,
                        machineID: viewModel.bot?.machineID,
                        size: 24,
                        eyeColor: pillFill,
                        loadAvatar: viewModel.loadAvatar
                    )
                    Text(viewModel.bot?.name ?? "")
                        .font(.headline)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    Image(systemName: "chevron.down")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                        .accessibilityHidden(true)
                }
                .padding(.leading, 5)
                .padding(.trailing, 10)
                .padding(.vertical, 4)
                .background(pillFill, in: Capsule())
                .contentShape(Capsule())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(viewModel.bot?.name ?? "GOAT Bot")
            .accessibilityHint("Opens \(viewModel.bot?.name ?? "GOAT Bot")'s home and routines")

            if viewModel.canOpenNewChat {
                Button {
                    Task { await viewModel.newChat() }
                } label: {
                    Image(systemName: "plus")
                        .font(.system(size: 15, weight: .medium))
                        .foregroundStyle(palette.icon.color)
                        .frame(width: 32, height: 32)
                        .background(pillFill, in: Circle())
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("New chat")
            }
        }
    }
}

/// RN GoatBotHeaderFace (headless/static fallback when no NavigationStack toolbar is mounted).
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
                        BotFaceAvatarView(
                            face: viewModel.bot?.face,
                            botID: viewModel.bot?.id ?? "goat",
                            isMain: viewModel.bot?.isMain ?? true,
                            machineID: viewModel.bot?.machineID,
                            size: 28,
                            eyeColor: pillFill,
                            loadAvatar: viewModel.loadAvatar
                        )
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

/// Older-history pagination row at top of `GoatBotChatView.liveScrollFeed`.
struct GoatBotOlderHistoryHeaderView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: GoatBotFullViewModel
    let isFollowingBottom: Bool
    let onLoadOlder: () -> Void

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        HStack {
            Spacer(minLength: 0)
            if viewModel.isLoadingOlderHistory {
                HStack(spacing: 8) {
                    ProgressView()
                        .controlSize(.small)
                    Text(MobileFeatureL10n.string(.botLoadingEarlierMessages, locale: effectiveLocale))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .padding(.vertical, 10)
            } else if viewModel.olderHistoryError != nil {
                Button(action: onLoadOlder) {
                    Text(MobileFeatureL10n.string(.botOlderHistoryRetry, locale: effectiveLocale))
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.danger.color)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 8)
                }
                .buttonStyle(.plain)
            } else {
                Button(action: onLoadOlder) {
                    Text(MobileFeatureL10n.string(.botLoadEarlierMessages, locale: effectiveLocale))
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 8)
                }
                .buttonStyle(.plain)
            }
            Spacer(minLength: 0)
        }
        .padding(.bottom, 6)
        .id("goat-bot-older-history-header")
        .onAppear {
            guard !isFollowingBottom,
                  viewModel.hasOlderHistory,
                  !viewModel.isLoadingOlderHistory,
                  viewModel.olderHistoryError == nil else {
                return
            }
            onLoadOlder()
        }
    }
}

struct GoatBotApprovalCardsStack: View {
    let viewModel: GoatBotFullViewModel

    var body: some View {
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
}

struct GoatBotBannerView: View {
    @Environment(\.goatPalette) private var palette
    let message: String
    let onRetry: () -> Void
    let onDismiss: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            Button(message, action: onRetry)
                .font(.footnote)
                .foregroundStyle(palette.danger.color)
                .buttonStyle(.plain)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button(action: onDismiss) {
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
                    .frame(height: GoatTokens.Layout.minTouchTarget)
                    .fixedSize(horizontal: false, vertical: true)
                    .onChange(of: viewModel.chatID) { _, selectedID in
                        guard let selectedID else { return }
                        withAnimation(.easeOut(duration: 0.18)) {
                            proxy.scrollTo(selectedID, anchor: .center)
                        }
                    }
                }
            }
        }
        .padding(.vertical, 4)
        .fixedSize(horizontal: false, vertical: true)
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
