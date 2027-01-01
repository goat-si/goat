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
    private static func pick(_ en: GoatL10nSourceText, _ ko: String, _ locale: Locale) -> String {
        GoatL10n.sourceText(en, ko: ko, locale: locale)
    }

    static func edit(_ locale: Locale) -> String { pick("Edit message", "메시지 수정", locale) }
    static func placeholder(_ locale: Locale) -> String { pick("Edit your message…", "메시지를 수정하세요…", locale) }
    static func send(busy: Bool, restoresFiles: Bool, _ locale: Locale) -> String {
        if busy { return pick("Rewinding…", "되돌리는 중…", locale) }
        return restoresFiles ? pick("Restore & resend", "복원 후 보내기", locale) : pick("Resend", "다시 보내기", locale)
    }
    static func notice(restoresFiles: Bool, _ locale: Locale) -> String {
        let branch = pick("Resending starts a new branch. The current one is kept.",
                          "다시 보내면 새 분기가 시작되고 지금 분기는 그대로 남습니다.", locale)
        let files = restoresFiles
            ? pick("Workspace files go back to this point.", "작업 폴더의 파일을 이 시점으로 되돌립니다.", locale)
            : pick("Workspace files stay as they are now.", "작업 폴더의 파일은 지금 상태로 유지됩니다.", locale)
        let external = pick("External actions (git push, pull requests, emails, remote API calls) are not undone.",
                            "외부 작업(git push, PR, 이메일, 원격 API 호출)은 되돌려지지 않습니다.", locale)
        return [branch, files, external].joined(separator: " ")
    }
    static func stopFirst(_ locale: Locale) -> String {
        pick("A turn is running. Stop it or wait for it to finish, then resend. Your edit stays here.",
             "턴이 실행 중입니다. 멈추거나 끝난 뒤 다시 보내세요. 수정한 내용은 그대로 남습니다.", locale)
    }
    static func offline(_ locale: Locale) -> String {
        pick("This machine is not connected. Your edit stays here.", "이 컴퓨터에 연결되어 있지 않습니다. 수정한 내용은 그대로 남습니다.", locale)
    }
    static func notServed(_ locale: Locale) -> String {
        pick("This machine does not allow editing here right now. Your edit stays here.",
             "지금은 이 컴퓨터에서 메시지를 수정할 수 없습니다. 수정한 내용은 그대로 남습니다.", locale)
    }
    static func restoreFiles(_ locale: Locale) -> String {
        pick("Also restore changed files to this point", "변경된 파일도 이 시점으로 복원", locale)
    }
    static func planLoading(_ locale: Locale) -> String { pick("Checking which files change…", "바뀔 파일을 확인하는 중…", locale) }
    static func planFailed(_ locale: Locale) -> String { pick("Could not check the files.", "파일을 확인하지 못했어요.", locale) }
    static func planStale(_ locale: Locale) -> String {
        pick("The files changed after they were checked. Look at the new list and resend.",
             "확인한 뒤 파일이 바뀌었습니다. 새 목록을 확인하고 다시 보내세요.", locale)
    }
    static func planBlocked(_ locale: Locale) -> String {
        pick("Files cannot be restored in this folder.", "이 폴더에서는 파일을 복원할 수 없습니다.", locale)
    }
    static func planBlockedByHost(_ locale: Locale) -> String {
        pick("This machine does not restore files right now.", "지금은 이 컴퓨터에서 파일을 복원할 수 없습니다.", locale)
    }
    static func sendWithoutFiles(_ locale: Locale) -> String {
        pick("Turn this off to resend without files.", "이 옵션을 끄면 파일 복원 없이 다시 보낼 수 있습니다.", locale)
    }
    static func plan(_ plan: ThreadBranchRestorePlan, _ locale: Locale) -> String {
        guard plan.fileCount > 0 else { return pick("The files already match this point.", "파일이 이미 이 시점과 같습니다.", locale) }
        var text = pick("Files that change: \(plan.fileCount) (\(plan.added) added, \(plan.edited) edited, \(plan.deleted) deleted).",
                        "바뀌는 파일 \(plan.fileCount)개 (추가 \(plan.added), 수정 \(plan.edited), 삭제 \(plan.deleted)).", locale)
        if plan.overwrites > 0 {
            text += " " + pick("Edits made outside GOAT are overwritten in \(plan.overwrites) of them.",
                               "이 중 \(plan.overwrites)개는 GOAT 밖에서 수정한 내용을 덮어씁니다.", locale)
        }
        return text
    }
    static func fork(_ locale: Locale) -> String { pick("Fork from this prompt", "이 프롬프트에서 포크", locale) }
    static func forkHint(_ locale: Locale) -> String {
        pick("Opens a new thread with the conversation before this message and this prompt as the draft",
             "이 메시지 전까지의 내용으로 새 대화를 열고 이 프롬프트를 초안에 넣습니다", locale)
    }
    static func forkFirstMessage(_ locale: Locale) -> String {
        pick("Not available on the first message", "첫 메시지에서는 사용할 수 없습니다", locale)
    }
    static func forkNotLoaded(_ locale: Locale) -> String {
        pick("The messages before this one could not be loaded.", "이 메시지 이전의 대화를 불러오지 못했어요.", locale)
    }
    static func forkFailed(_ locale: Locale) -> String { pick("Could not fork thread", "스레드를 포크하지 못했어요", locale) }
    static func rewound(_ locale: Locale) -> String {
        pick("Rewound to an earlier point. Send a message to start a new branch.",
             "이전 시점으로 되돌아왔습니다. 메시지를 보내면 새 분기가 시작됩니다.", locale)
    }
    static func notLoaded(_ locale: Locale) -> String {
        pick("The selected branch is further back and is not loaded. These messages are from another branch.",
             "선택한 분기는 더 이전에 있어 불러오지 못했습니다. 지금 보이는 메시지는 다른 분기의 내용입니다.", locale)
    }
    static func goBack(_ locale: Locale) -> String { GoatL10n.sourceTextInContext("conversation-branch", "Return", locale: locale) }
    static func rewindFailed(_ locale: Locale) -> String { pick("Could not rewind conversation", "대화를 되돌리지 못했어요", locale) }
    static func switchFailed(_ locale: Locale) -> String { GoatL10n.sourceTextInContext("conversation-branch", "Could not switch branch", locale: locale) }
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
                host.beginRewindEdit(targetRunID: runID, messageID: messageID, text: text)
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

/// Fork beside a user message's footer icons (web ForkUserMessageButton). A tap forks in the same folder. A long press also
/// offers a new worktree where the thread can have one. On the first message there is nothing before it to fork, so it is dimmed.
struct ThreadMessageForkButton: View {
    let message: ThreadMessageItem
    @Environment(\.threadMessageBranchHost) private var host
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatHaptics) private var haptics
    @Environment(\.locale) private var environmentLocale

    var body: some View {
        if let host, let point = host.messageForkPoint(forMessageID: message.id) {
            let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale)
            let isBusy = host.forkingRunID != nil || host.branchState.forkingMessageID != nil
            let isFirst = point == .firstMessage
            Button { fork(on: host) } label: {
                Group {
                    if host.branchState.forkingMessageID == message.id {
                        ProgressView().controlSize(.mini)
                    } else {
                        Image(systemName: "arrow.triangle.branch")
                            .font(.system(size: ThreadRNFeedStyle.messageFooterIconSize, weight: .regular))
                            .foregroundStyle(ThreadRNFeedStyle.footerIconSubtle(for: palette).color)
                    }
                }
                .frame(width: 28, height: ThreadRNFeedStyle.messageFooterHeight)
                .contentShape(Rectangle().inset(by: -7))
            }
            .buttonStyle(.plain)
            .disabled(isBusy || isFirst)
            .opacity(isFirst ? 0.4 : 1)
            .accessibilityLabel(ThreadBranchL10n.fork(locale))
            .accessibilityHint(isFirst ? ThreadBranchL10n.forkFirstMessage(locale) : ThreadBranchL10n.forkHint(locale))
            .contextMenu {
                if host.canForkIntoWorktree, !isBusy, !isFirst {
                    Button(ThreadLiveFeedL10n.forkInPlace) { fork(on: host) }
                    Button(ThreadLiveFeedL10n.forkInWorktree) { fork(on: host, worktree: ThreadForkWorktreeOptions()) }
                }
            }
        }
    }

    private func fork(on host: ThreadDetailViewModel, worktree: ThreadForkWorktreeOptions? = nil) {
        haptics?.selectionTick()
        Task { await host.forkBeforeMessage(id: message.id, text: message.quotedText.body, quote: message.quotedText.composerQuote, worktree: worktree) }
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
    @State private var asksToDiscard = false

    private var hasChanges: Bool { viewModel.branchState.rewindEditedText != viewModel.branchState.rewindOriginalText }

    var body: some View {
        @Bindable var state = viewModel.branchState
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale)
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let quote = state.rewindQuoted?.quote {
                        GoatQuoteBlockView(authorLabel: quote.shownAuthor(locale), excerpt: quote.excerpt, style: .composer)
                    }
                    let comments = ComposerReviewComments.chips(in: state.rewindEditedText)
                    if !comments.isEmpty { ComposerContextChipsStripView(chips: comments) { state.removeComposerChip($0) } }
                    TextEditor(text: $state.composerText)
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foreground.color)
                        .scrollContentBackground(.hidden)
                        .focused($isEditing)
                        .disabled(state.isBranchMutating)
                        .accessibilityLabel(ThreadBranchL10n.placeholder(locale))
                        .padding(10)
                        .frame(height: 200)
                        .background(palette.recessedTray.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                        )
                    if let error = state.lastBranchError {
                        Text(error).font(GoatTokens.Typography.caption).foregroundStyle(palette.danger.color)
                    }
                    if state.fileRestore.turn != nil { ThreadBranchFileRestoreRow(viewModel: viewModel) }
                    if let blocked = blockedReason(locale) {
                        Text(blocked).font(GoatTokens.Typography.caption).foregroundStyle(palette.foreground.color)
                    }
                    Text(ThreadBranchL10n.notice(restoresFiles: state.fileRestore.isOn, locale))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(16)
            }
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(ThreadBranchL10n.edit(locale))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(GoatL10n.string(.actionCancel, locale: locale)) { if hasChanges { asksToDiscard = true } else { viewModel.cancelRewindEdit() } }
                        .disabled(state.isBranchMutating)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(ThreadBranchL10n.send(busy: state.isBranchMutating, restoresFiles: state.fileRestore.isOn, locale)) {
                        Task { await viewModel.sendRewindEdit() }
                    }
                    .disabled(!viewModel.canSendRewindEdit)
                }
            }
        }
        .tint(palette.foreground.color)
        .goatKeepsUnsavedText(hasChanges, isBusy: state.isBranchMutating, asksToDiscard: $asksToDiscard) { viewModel.cancelRewindEdit() }
        .modifier(SecretTextWarning(
            scope: viewModel.rewindSecretScope, text: { state.rewindEditedText },
            onHide: { state.rewindEditedText = ComposerSecretScanner.replacingSecrets(in: state.rewindEditedText) { $0.suggestedName } },
            onSend: { Task { await viewModel.sendRewindEdit() } }
        ))
        .onAppear { isEditing = true }
        .task(id: "\(state.pendingRewindRunID ?? "")|\(viewModel.canRestoreFilesWithRewind)") { await viewModel.loadRewindCheckpoint() }
    }

    /// Why Resend is dimmed although there is text to send.
    private func blockedReason(_ locale: Locale) -> String? {
        if viewModel.isMachineOffline { return ThreadBranchL10n.offline(locale) }
        if !viewModel.canShowBranchControls { return ThreadBranchL10n.notServed(locale) }
        if viewModel.isRewindTargetReplaced { return ThreadDetailCopy.resendReplaced(locale) }
        return viewModel.isStreamingActive ? ThreadBranchL10n.stopFirst(locale) : nil
    }
}

/// Puts the files back too. Off by default, and it lists what changes before anything can be sent.
private struct ThreadBranchFileRestoreRow: View {
    let viewModel: ThreadDetailViewModel
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var environmentLocale

    var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale)
        let restore = viewModel.branchState.fileRestore
        VStack(alignment: .leading, spacing: 6) {
            Toggle(isOn: Binding(
                get: { restore.isOn },
                set: { isOn in Task { await viewModel.setRestoresFilesWithRewind(isOn) } }
            )) {
                Text(ThreadBranchL10n.restoreFiles(locale)).font(GoatTokens.Typography.body).foregroundStyle(palette.foreground.color)
            }
            .tint(palette.primary.color)
            .disabled(viewModel.branchState.isBranchMutating)
            // Without branching at all, the sheet gives that reason and nothing can be sent either way.
            let lostRestore = restore.isOn && viewModel.canShowBranchControls && !viewModel.canRestoreFilesWithRewind
            switch lostRestore ? .failed(ThreadBranchL10n.planBlockedByHost(locale)) : restore.plan {
            case .none: EmptyView()
            case .loading: line(ThreadBranchL10n.planLoading(locale))
            case .failed(let message): blockedLine(message, locale)
            case .ready(let plan):
                if let blocked = plan.blockedMessage {
                    blockedLine(blocked.isEmpty ? ThreadBranchL10n.planBlocked(locale) : blocked, locale)
                } else {
                    line(ThreadBranchL10n.plan(plan, locale))
                    if !plan.files.isEmpty { ThreadRestorePreviewView(plan: plan) }
                }
            }
        }
        .padding(12)
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private func line(_ text: String) -> some View {
        Text(text).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
    }

    private func blockedLine(_ message: String, _ locale: Locale) -> some View {
        Text(message + " " + ThreadBranchL10n.sendWithoutFiles(locale))
            .font(GoatTokens.Typography.caption).foregroundStyle(palette.foreground.color)
    }
}
