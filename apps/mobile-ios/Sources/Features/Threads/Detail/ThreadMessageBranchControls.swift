import SwiftUI

private struct ThreadMessageBranchHostKey: EnvironmentKey {
    static let defaultValue: ThreadDetailViewModel? = nil
}

extension EnvironmentValues {
    /// The thread whose branches a message's Edit and `< 1 / 2 >` controls change. Nil outside the thread feed.
    var threadMessageBranchHost: ThreadDetailViewModel? {
        get { self[ThreadMessageBranchHostKey.self] }
        set { self[ThreadMessageBranchHostKey.self] = newValue }
    }
}

/// Copy from the web rewind controls (`rollback.branch.*`).
enum ThreadBranchL10n {
    private static func pick(_ en: String, _ ko: String, _ locale: Locale) -> String {
        GoatL10n.isKoreanLocale(locale) ? ko : en
    }

    static func edit(_ locale: Locale) -> String { pick("Edit message", "메시지 수정", locale) }
    static func placeholder(_ locale: Locale) -> String { pick("Edit your message…", "메시지를 수정하세요…", locale) }
    static func send(busy: Bool, _ locale: Locale) -> String {
        busy ? pick("Rewinding…", "되돌리는 중…", locale) : pick("Send", "보내기", locale)
    }
    static func notice(_ locale: Locale) -> String {
        pick(
            "This starts a new branch from here. The current one is kept. Files and external actions (git push, pull requests, emails, remote API calls) are not undone.",
            "여기에서 새 분기를 시작하고 지금 분기는 그대로 남습니다. 파일과 외부 작업(git push, PR, 이메일, 원격 API 호출)은 되돌려지지 않습니다.",
            locale
        )
    }
    static func rewound(_ locale: Locale) -> String {
        pick("Rewound to an earlier point. Send a message to start a new branch.",
             "이전 시점으로 되돌아왔습니다. 메시지를 보내면 새 분기가 시작됩니다.", locale)
    }
    static func notLoaded(_ locale: Locale) -> String {
        pick("The selected branch is further back and is not loaded yet. These messages are from another branch.",
             "선택한 분기는 더 이전에 있어 아직 불러오지 못했습니다. 지금 보이는 메시지는 다른 분기의 내용입니다.", locale)
    }
    static func goBack(_ locale: Locale) -> String { pick("Return", "원래 분기로 돌아가기", locale) }
    static func rewindFailed(_ locale: Locale) -> String { pick("Could not rewind conversation", "대화를 되돌리지 못했어요", locale) }
    static func switchFailed(_ locale: Locale) -> String { pick("Could not switch branch", "분기를 전환하지 못했어요", locale) }
}

/// Edit beside a user message's footer icons (web `EditUserMessageButton`, `TimelineUserMessageRow.tsx:761-763`).
struct ThreadMessageEditButton: View {
    let messageID: String
    let text: String
    @Environment(\.threadMessageBranchHost) private var host
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatHaptics) private var haptics
    @Environment(\.locale) private var locale

    var body: some View {
        if let host, let runID = host.branchEditRunID(forMessageID: messageID) {
            Button {
                haptics?.selectionTick()
                host.beginRewindEdit(targetRunID: runID, originalText: text)
            } label: {
                Image(systemName: "pencil")
                    .font(.system(size: ThreadRNFeedStyle.messageFooterIconSize, weight: .regular))
                    .foregroundStyle(ThreadRNFeedStyle.footerIconSubtle(for: palette).color)
                    .frame(width: 28, height: ThreadRNFeedStyle.messageFooterHeight)
                    .contentShape(Rectangle().inset(by: -7))
            }
            .buttonStyle(.plain)
            .disabled(!host.canUseBranchControls)
            .opacity(host.canUseBranchControls ? 1 : 0.4)
            .accessibilityLabel(ThreadBranchL10n.edit(GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
        }
    }
}

/// `< 1 / 2 >` under a user message that has sibling branches (web `TimelineUserMessageRow.tsx:788-790`).
struct ThreadMessageBranchSwitcher: View {
    let messageID: String
    @Environment(\.threadMessageBranchHost) private var host

    var body: some View {
        if let host, let info = host.branchSiblings(forMessageID: messageID) {
            ThreadBranchSwitcherPillView(
                siblings: info.siblings, currentIndex: info.index - 1, isBusy: !host.canUseBranchControls
            ) { target in
                Task { await host.switchBranch(targetRunID: target) }
            }
        }
    }
}

/// Shown while the active branch is not on the loaded page, or while the thread is rewound and no new message was sent (web `RewoundBranchBanner`).
struct ThreadRewoundBranchBannerView: View {
    let viewModel: ThreadDetailViewModel
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var environmentLocale

    var body: some View {
        let projection = viewModel.branchState.projection
        let target = viewModel.canShowBranchControls ? projection.rejoinRunID : nil
        if projection.isActiveBranchMissing || target != nil {
            let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale)
            HStack(spacing: 10) {
                Image(systemName: "arrow.uturn.backward")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                Text(projection.isActiveBranchMissing ? ThreadBranchL10n.notLoaded(locale) : ThreadBranchL10n.rewound(locale))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if let target {
                    Button(ThreadBranchL10n.goBack(locale)) {
                        Task { await viewModel.switchBranch(targetRunID: target) }
                    }
                    .font(GoatTokens.Typography.caption.weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
                    .buttonStyle(.plain)
                    .disabled(!viewModel.canUseBranchControls)
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(ThreadRNFeedStyle.cardAlt(for: palette).color))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
            .padding(.horizontal, 16)
            .padding(.bottom, 8)
            .threadFeedTapExcluded()
        }
    }
}

/// Edits an earlier message and sends it as a new branch. A refusal stays here with the typed text.
struct ThreadBranchEditSheetView: View {
    let viewModel: ThreadDetailViewModel
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var environmentLocale
    @FocusState private var isEditing: Bool

    var body: some View {
        @Bindable var state = viewModel.branchState
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale)
        let isEmpty = state.rewindEditedText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        NavigationStack {
            VStack(alignment: .leading, spacing: 12) {
                TextEditor(text: $state.rewindEditedText)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foreground.color)
                    .scrollContentBackground(.hidden)
                    .focused($isEditing)
                    .accessibilityLabel(ThreadBranchL10n.placeholder(locale))
                    .padding(10)
                    .frame(minHeight: 140)
                    .background(palette.recessedTray.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                    )
                if let error = state.lastBranchError {
                    Text(error).font(GoatTokens.Typography.caption).foregroundStyle(palette.danger.color)
                }
                Text(ThreadBranchL10n.notice(locale))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                Spacer(minLength: 0)
            }
            .padding(16)
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(ThreadBranchL10n.edit(locale))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(GoatL10n.string(.actionCancel, locale: locale)) { viewModel.cancelRewindEdit() }
                        .disabled(state.isBranchMutating)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(ThreadBranchL10n.send(busy: state.isBranchMutating, locale)) {
                        guard let runID = state.pendingRewindRunID else { return }
                        Task { await viewModel.rewindBranch(targetRunID: runID, newText: state.rewindEditedText) }
                    }
                    .disabled(isEmpty || !viewModel.canUseBranchControls)
                }
            }
        }
        .tint(palette.foreground.color)
        .interactiveDismissDisabled(state.isBranchMutating)
        .onAppear { isEditing = true }
    }
}
