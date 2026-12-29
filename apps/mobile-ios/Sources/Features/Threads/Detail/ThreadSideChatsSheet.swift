import SwiftUI

/// Side Chats management sheet (`INV-06` opaque sheet, `PHIL-01`, `PHIL-02`):
/// - Native `List(.plain)` with trailing swipe-to-archive (`보관`) + context/overflow `⋯` menu (`끝내기/보관`, `삭제` + confirm).
/// - Uses strictly verified real host RPCs (`setThreadArchived(true/false)`, `deleteThread`).
/// - Collapsed-by-default "보관된 사이드 채팅 (N)" disclosure at bottom (reversible door) with Reopen + Delete.
struct ThreadSideChatsSheet: View {
    let chats: ThreadSideChats
    let onOpen: (ThreadSummary) -> Void
    let onStart: (() -> Void)?
    var canManage: Bool = false
    var onArchive: ((ThreadSummary) async throws -> Void)? = nil
    var onUnarchive: ((ThreadSummary) async throws -> Void)? = nil
    var onDelete: ((ThreadSummary) async throws -> Void)? = nil

    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss

    @State private var showsArchived: Bool
    @State private var pendingDelete: ThreadSummary?
    @State private var busyThreadIDs: Set<String> = []
    @State private var actionError: String?

    init(
        chats: ThreadSideChats,
        onOpen: @escaping (ThreadSummary) -> Void,
        onStart: (() -> Void)?,
        canManage: Bool = false,
        onArchive: ((ThreadSummary) async throws -> Void)? = nil,
        onUnarchive: ((ThreadSummary) async throws -> Void)? = nil,
        onDelete: ((ThreadSummary) async throws -> Void)? = nil,
        initialShowsArchived: Bool = false
    ) {
        self.chats = chats
        self.onOpen = onOpen
        self.onStart = onStart
        self.canManage = canManage
        self.onArchive = onArchive
        self.onUnarchive = onUnarchive
        self.onDelete = onDelete
        _showsArchived = State(initialValue: initialShowsArchived)
    }

    var body: some View {
        let effective = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let copy = ThreadSideChatCopy(locale: effective)
        NavigationStack {
            VStack(spacing: 0) {
                #if !os(iOS)
                HStack(spacing: 8) {
                    Text(copy.title)
                        .font(.system(size: 17, weight: .semibold))
                        .foregroundStyle(palette.foreground.color)
                    Spacer(minLength: 0)
                    Button { dismiss() } label: {
                        Image(systemName: "chevron.down")
                            .font(.body.weight(.semibold))
                            .foregroundStyle(palette.foreground.color)
                            .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(copy.collapseSheet)
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 6)
                .background(palette.sheet.color)
                #endif
                List {
                if let actionError {
                    Text(actionError)
                        .font(.system(size: 12, weight: .regular))
                        .foregroundStyle(palette.danger.color)
                        .listRowBackground(palette.sheet.color)
                        .listRowSeparator(.hidden)
                }

                Section {
                    if chats.threads.isEmpty {
                        Text(copy.noActiveChats)
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .listRowBackground(palette.sheet.color)
                    } else {
                        ForEach(chats.threads) { thread in
                            activeRow(thread, copy: copy)
                        }
                    }

                    if let onStart {
                        Button {
                            dismiss()
                            onStart()
                        } label: {
                            Label(copy.start, systemImage: "plus")
                                .font(.system(size: 15, weight: .semibold))
                                .foregroundStyle(palette.foreground.color)
                                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .listRowBackground(palette.sheet.color)
                        .listRowSeparator(.hidden)
                        .accessibilityIdentifier("side-chats-sheet-new")
                    }
                }

                if !chats.archivedThreads.isEmpty {
                    Section {
                        Button {
                            withAnimation(.easeInOut(duration: 0.18)) {
                                showsArchived.toggle()
                            }
                        } label: {
                            HStack(spacing: 8) {
                                Text(copy.archivedDisclosure(chats.archivedThreads.count))
                                    .font(.system(size: 13, weight: .semibold))
                                    .foregroundStyle(palette.foregroundMuted.color)
                                Spacer(minLength: 0)
                                Image(systemName: showsArchived ? "chevron.up" : "chevron.down")
                                    .font(.system(size: 12, weight: .semibold))
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .listRowBackground(palette.sheet.color)
                        .listRowSeparator(.hidden)
                        .accessibilityIdentifier("side-chats-archived-disclosure")

                        if showsArchived {
                            ForEach(chats.archivedThreads) { thread in
                                archivedRow(thread, copy: copy)
                            }
                        }
                    }
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .background(palette.sheet.color)
            }
            .navigationTitle(copy.title)
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button { dismiss() } label: {
                        Image(systemName: "chevron.down")
                            .font(.body.weight(.semibold))
                    }
                    .tint(palette.foreground.color)
                    .accessibilityLabel(copy.collapseSheet)
                }
            }
        }
        .presentationDetents([.medium, .large])
        .confirmationDialog(
            copy.deleteConfirmTitle,
            isPresented: Binding(get: { pendingDelete != nil }, set: { if !$0 { pendingDelete = nil } }),
            titleVisibility: .visible
        ) {
            if let target = pendingDelete {
                Button(copy.deleteAction, role: .destructive) {
                    pendingDelete = nil
                    runAction(on: target) { try await onDelete?(target) }
                }
            }
            Button(GoatL10n.string(.actionCancel, locale: effective), role: .cancel) { pendingDelete = nil }
        } message: {
            if let target = pendingDelete {
                Text(copy.deleteConfirmMessage(target.title))
            }
        }
    }

    /// The start of the last answer as one text, without Markdown.
    static func answer(of thread: ThreadSummary) -> String {
        ConversationFindEngine.plainFindText(thread.previewText).split(whereSeparator: \.isNewline).joined(separator: " ")
    }

    @ViewBuilder
    private func activeRow(_ thread: ThreadSummary, copy: ThreadSideChatCopy) -> some View {
        let state = ThreadSideChats.state(of: thread)
        let answer = Self.answer(of: thread)
        let isBusy = busyThreadIDs.contains(thread.id)

        HStack(spacing: 8) {
            Button {
                dismiss()
                onOpen(thread)
            } label: {
                HStack(spacing: 12) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(thread.title)
                            .font(.system(size: 15, weight: .semibold))
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)
                        if !answer.isEmpty {
                            Text(answer)
                                .font(.system(size: 13, weight: .regular))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .lineLimit(2)
                        }
                    }
                    Spacer(minLength: 0)
                    if let word = copy.state(state) {
                        Text(word)
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(state.color(palette))
                            .fixedSize()
                    }
                }
                .multilineTextAlignment(.leading)
                .padding(.vertical, 6)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(isBusy)

            if canManage, (onArchive != nil || onDelete != nil) {
                Menu {
                    if let onArchive {
                        Button {
                            runAction(on: thread) { try await onArchive(thread) }
                        } label: {
                            Label(copy.archiveAction, systemImage: "checkmark.circle")
                        }
                    }
                    if onDelete != nil {
                        Button(role: .destructive) {
                            pendingDelete = thread
                        } label: {
                            Label(copy.deleteAction, systemImage: "trash")
                        }
                    }
                } label: {
                    Image(systemName: "ellipsis")
                        .font(.system(size: 15, weight: .medium))
                        .foregroundStyle(palette.iconMuted.color)
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(isBusy)
                .accessibilityLabel(copy.moreActions)
                .accessibilityIdentifier("side-chat-row-menu-\(thread.id)")
            } else {
                Image(systemName: "chevron.right")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .accessibilityHidden(true)
            }
        }
        .listRowBackground(palette.sheet.color)
        .swipeActions(edge: .trailing, allowsFullSwipe: true) {
            if canManage, let onArchive {
                Button {
                    runAction(on: thread) { try await onArchive(thread) }
                } label: {
                    Label(copy.archiveSwipeLabel, systemImage: "archivebox")
                }
                .tint(palette.primary.color)
                .disabled(isBusy)
            }
        }
    }

    @ViewBuilder
    private func archivedRow(_ thread: ThreadSummary, copy: ThreadSideChatCopy) -> some View {
        let isBusy = busyThreadIDs.contains(thread.id)
        HStack(spacing: 8) {
            Button {
                dismiss()
                onOpen(thread)
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text(thread.title)
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                    let answer = Self.answer(of: thread)
                    if !answer.isEmpty {
                        Text(answer)
                            .font(.system(size: 12, weight: .regular))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                    }
                }
                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(isBusy)

            if canManage, let onUnarchive {
                Button {
                    runAction(on: thread) { try await onUnarchive(thread) }
                } label: {
                    Text(copy.reopenAction)
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(palette.foreground.color)
                        .padding(.horizontal, 10)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                }
                .buttonStyle(.plain)
                .disabled(isBusy)
                .accessibilityIdentifier("side-chat-reopen-\(thread.id)")
            }

            if canManage, onDelete != nil {
                Button(role: .destructive) {
                    pendingDelete = thread
                } label: {
                    Image(systemName: "trash")
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(palette.danger.color)
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(isBusy)
                .accessibilityLabel(copy.deleteAction)
                .accessibilityIdentifier("side-chat-delete-\(thread.id)")
            }
        }
        .listRowBackground(palette.sheet.color)
    }

    private func runAction(on thread: ThreadSummary, _ operation: @escaping @MainActor () async throws -> Void) {
        guard busyThreadIDs.insert(thread.id).inserted else { return }
        actionError = nil
        Task { @MainActor in
            defer { busyThreadIDs.remove(thread.id) }
            do {
                try await operation()
            } catch {
                actionError = error.localizedDescription
            }
        }
    }
}
