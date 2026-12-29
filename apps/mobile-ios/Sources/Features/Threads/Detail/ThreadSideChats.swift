import SwiftUI
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Default fail-closed `deleteThread` so custom test stubs keep compiling while live/preview/cutover clients wire real RPCs.
public extension GoatCoreClientProtocol {
    func deleteThread(threadID: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "deleteThread(\(threadID))")
    }
}

/// The side chats a main thread shows on its status line and in its Side Chats sheet.
/// Open side chats follow the core's `shown_side_chats`; archived side chats mirror Rust `archived_side_chats` 1:1.
public struct ThreadSideChats: Sendable, Equatable {
    /// Active (non-archived) side chats, latest activity first. Empty for a thread without one.
    public private(set) var threads: [ThreadSummary] = []
    /// Archived side chats of this main thread held in memory, newest activity first, for the reversible disclosure.
    public private(set) var archivedThreads: [ThreadSummary] = []
    private(set) var state: FfiSideChatState = .idle

    init() {}

    init(threads: [ThreadSummary], state: FfiSideChatState, archivedThreads: [ThreadSummary] = []) {
        self.threads = threads
        self.archivedThreads = archivedThreads
        self.state = state
    }

    static func state(of thread: ThreadSummary) -> FfiSideChatState {
        switch thread.status.runState {
        case .needsApproval: return .needsYou
        case .running: return .working
        case .failed: return .failed
        default: return thread.unreadCount > 0 ? .newAnswer : .idle
        }
    }

    /// 1:1 Swift mirror of `crates/goat2-client-core/src/domains/side_chats.rs::archived_side_chats`.
    static func archivedIDs(parentID: String, machine: String, cards: [FfiSideChatCard]) -> [String] {
        let parent = parentID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !parent.isEmpty else { return [] }
        func rank(_ card: FfiSideChatCard) -> (Int64, Int64, String) {
            let created = card.createdMs ?? .min
            return (max(card.updatedMs ?? .min, created), created, card.id)
        }
        return cards
            .filter {
                $0.isArchived
                    && $0.machine == machine
                    && $0.sideChatOf?.trimmingCharacters(in: .whitespacesAndNewlines) == parent
            }
            .sorted { rank($0) > rank($1) }
            .map(\.id)
    }
}

struct ThreadSideChatCopy {
    let locale: Locale

    private func pick(_ en: GoatL10nSourceText, ko: String) -> String {
        GoatL10n.sourceText(en, ko: ko, locale: locale)
    }

    /// "Side chat", or how many there are.
    func name(_ chats: ThreadSideChats) -> String {
        chats.threads.count == 1
            ? pick("Side chat", ko: "사이드 채팅")
            : pick("Side chats: \(chats.threads.count)", ko: "사이드 채팅 \(chats.threads.count)")
    }

    /// Nil when there is nothing to say.
    func state(_ state: FfiSideChatState) -> String? {
        switch state {
        case .needsYou: pick("Needs you", ko: "확인 필요")
        case .working: pick("Working", ko: "작업 중")
        case .failed: pick("Failed", ko: "실패")
        case .newAnswer: pick("New answer", ko: "새 답변")
        case .idle: nil
        }
    }

    func line(_ chats: ThreadSideChats) -> String { [name(chats), state(chats.state)].compactMap(\.self).joined(separator: " · ") }

    var title: String { pick("Side chats", ko: "사이드 채팅") }
    var start: String { pick("New side chat", ko: "새 사이드 채팅") }
    var open: String { pick("Open side chat", ko: "사이드 채팅 열기") }
    var finishShort: String { pick("Done", ko: "끝내기") }
    var finishAccessibility: String { pick("Finish and archive side chat", ko: "사이드 채팅 끝내기 및 보관") }
    var archiveAction: String { pick("Finish & archive", ko: "끝내기 (보관)") }
    var archiveSwipeLabel: String { pick("Archive", ko: "보관") }
    var reopenAction: String { pick("Reopen", ko: "다시 열기") }
    var deleteAction: String { pick("Delete", ko: "삭제") }
    var deleteSideChatMenu: String { pick("Delete side chat", ko: "사이드 채팅 삭제") }
    var deleteConfirmTitle: String { pick("Delete side chat?", ko: "사이드 채팅을 삭제할까요?") }
    func deleteConfirmMessage(_ title: String) -> String {
        pick("“\(title)” and its conversation will be deleted.", ko: "“\(title)” 대화가 삭제돼요.")
    }
    var backToMain: String { pick("Back to main thread", ko: "메인 스레드로 돌아가기") }
    var collapseSheet: String { pick("Hide", ko: "접기") }
    var moreActions: String { pick("More actions", ko: "더 보기") }
    var noActiveChats: String { pick("No open side chats", ko: "열린 사이드 채팅이 없어요") }
    func archivedDisclosure(_ count: Int) -> String {
        pick("Archived side chats (\(count))", ko: "보관된 사이드 채팅 (\(count))")
    }
    var manageErrorTitle: String { pick("Could not update side chat", ko: "사이드 채팅을 업데이트할 수 없었어요") }
}

extension FfiSideChatState {
    func color(_ palette: GoatColorPalette) -> Color {
        switch self {
        case .failed: palette.danger.color
        case .needsYou, .newAnswer: palette.foreground.color
        case .working, .idle: palette.foregroundMuted.color
        }
    }
}

/// The side chats on the status line, with a tap of their own. Alone it is the whole line. Beside other work it is the symbol with
/// the count and a dot when there is something to see.
struct ThreadSideChatsSegment: View {
    let chats: ThreadSideChats
    let isAlone: Bool
    let onOpen: () -> Void
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    var body: some View {
        let copy = ThreadSideChatCopy(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        Button(action: onOpen) {
            HStack(spacing: isAlone ? 8 : 4) {
                Image(systemName: "bubble.left.and.bubble.right")
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(chats.state == .idle ? palette.foregroundMuted.color : palette.foreground.color)
                    .overlay(alignment: .topTrailing) { if !isAlone, chats.state != .idle { dot } }
                if isAlone {
                    HStack(spacing: 0) {
                        Text(copy.name(chats)).foregroundStyle(palette.foreground.color).layoutPriority(1)
                        if let state = copy.state(chats.state) {
                            Text(verbatim: " · ").foregroundStyle(palette.foregroundMuted.color)
                            Text(state).foregroundStyle(chats.state.color(palette))
                        }
                    }
                    .font(.system(size: 12, weight: .semibold))
                    .lineLimit(1)
                    Spacer(minLength: 0)
                    Image(systemName: "chevron.right").font(.system(size: 11, weight: .semibold)).foregroundStyle(palette.foregroundMuted.color)
                } else if chats.threads.count > 1 {
                    Text("\(chats.threads.count)").font(.system(size: 12, weight: .semibold)).monospacedDigit().foregroundStyle(palette.foreground.color)
                }
            }
            .padding(.horizontal, isAlone ? 14 : 8)
            .frame(minWidth: ThreadStatusLineView.height, maxWidth: isAlone ? .infinity : nil, minHeight: ThreadStatusLineView.height)
            .contentShape([.interaction, .accessibility], Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(copy.line(chats))
        .accessibilityHint(chats.threads.count == 1 && chats.archivedThreads.isEmpty ? copy.open : copy.title)
        .accessibilityIdentifier("thread-side-chats")
    }

    private var dot: some View {
        Circle().fill(chats.state == .failed ? palette.danger.color : palette.foreground.color).frame(width: 6, height: 6).offset(x: 4, y: -3)
    }
}
