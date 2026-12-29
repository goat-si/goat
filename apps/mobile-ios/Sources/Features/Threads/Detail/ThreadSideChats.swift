import SwiftUI
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The side chats a main thread shows on its status line. Which ones, in which order and in which state is the core's
/// `shown_side_chats`.
public struct ThreadSideChats: Sendable, Equatable {
    /// The latest activity first. Empty for a thread without one.
    public private(set) var threads: [ThreadSummary] = []
    private(set) var state: FfiSideChatState = .idle

    init() {}

    init(threads: [ThreadSummary], state: FfiSideChatState) {
        self.threads = threads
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
}

struct ThreadSideChatCopy {
    let locale: Locale

    /// "Side chat", or how many there are.
    func name(_ chats: ThreadSideChats) -> String {
        chats.threads.count == 1 ? GoatL10n.sourceText("Side chat", locale: locale) : GoatL10n.sourceText("Side chats: \(chats.threads.count)", locale: locale)
    }

    /// Nil when there is nothing to say.
    func state(_ state: FfiSideChatState) -> String? {
        switch state {
        case .needsYou: GoatL10n.sourceText("Needs you", locale: locale)
        case .working: GoatL10n.sourceText("Working", locale: locale)
        case .failed: GoatL10n.sourceText("Failed", locale: locale)
        case .newAnswer: GoatL10n.sourceText("New answer", locale: locale)
        case .idle: nil
        }
    }

    func line(_ chats: ThreadSideChats) -> String { [name(chats), state(chats.state)].compactMap(\.self).joined(separator: " · ") }

    var title: String { GoatL10n.sourceText("Side chats", locale: locale) }
    var start: String { GoatL10n.sourceText("New side chat", locale: locale) }
    var open: String { GoatL10n.sourceText("Open side chat", locale: locale) }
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
                    .font(.caption.weight(.medium))
                    .lineLimit(1)
                    Spacer(minLength: 0)
                    Image(systemName: "chevron.right").font(.system(size: 11, weight: .semibold)).foregroundStyle(palette.foregroundMuted.color)
                } else if chats.threads.count > 1 {
                    Text("\(chats.threads.count)").font(.caption.weight(.medium)).monospacedDigit().foregroundStyle(palette.foreground.color)
                }
            }
            .padding(.horizontal, isAlone ? 14 : 8)
            .frame(minWidth: ThreadStatusLineView.height, maxWidth: isAlone ? .infinity : nil, minHeight: ThreadStatusLineView.height)
            .contentShape([.interaction, .accessibility], Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(copy.line(chats))
        .accessibilityHint(chats.threads.count == 1 ? copy.open : copy.title)
        .accessibilityIdentifier("thread-side-chats")
    }

    private var dot: some View {
        Circle().fill(chats.state == .failed ? palette.danger.color : palette.foreground.color).frame(width: 6, height: 6).offset(x: 4, y: -3)
    }
}

/// Every side chat of the thread, for a thread with more than one, and a new one.
struct ThreadSideChatsSheet: View {
    let chats: ThreadSideChats
    let onOpen: (ThreadSummary) -> Void
    let onStart: (() -> Void)?
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let effective = GoatL10n.effectiveTypographyLocale(environmentLocale: locale), copy = ThreadSideChatCopy(locale: effective)
        NavigationStack {
            ScrollView {
                VStack(spacing: 0) {
                    ForEach(chats.threads) { thread in
                        row(thread, copy)
                        Rectangle().fill(palette.hairlineColor).frame(height: 0.5)
                    }
                    if let onStart {
                        Button { dismiss(); onStart() } label: {
                            Label(copy.start, systemImage: "plus")
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(palette.foreground.color)
                                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .padding(.vertical, 4)
                    }
                }
                .padding(.horizontal, 20)
            }
            .background(palette.sheet.color)
            .navigationTitle(copy.title)
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button { dismiss() } label: { Image(systemName: "xmark") }.tint(palette.foreground.color)
                        .accessibilityLabel(ThreadStatusCopy(locale: effective).close)
                }
            }
        }
        .presentationDetents([.medium, .large])
    }

    /// The start of the last answer as one text, without Markdown.
    static func answer(of thread: ThreadSummary) -> String {
        ConversationFindEngine.plainFindText(thread.previewText).split(whereSeparator: \.isNewline).joined(separator: " ")
    }

    private func row(_ thread: ThreadSummary, _ copy: ThreadSideChatCopy) -> some View {
        let state = ThreadSideChats.state(of: thread), answer = Self.answer(of: thread)
        return Button { dismiss(); onOpen(thread) } label: {
            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(thread.title).font(.subheadline.weight(.medium)).foregroundStyle(palette.foreground.color).lineLimit(1)
                    if !answer.isEmpty {
                        Text(answer).font(.footnote).foregroundStyle(palette.foregroundMuted.color).lineLimit(2)
                    }
                }
                Spacer(minLength: 0)
                if let word = copy.state(state) { Text(word).font(.footnote.weight(.medium)).foregroundStyle(state.color(palette)).fixedSize() }
                Image(systemName: "chevron.right").font(.system(size: 11, weight: .semibold)).foregroundStyle(palette.foregroundMuted.color)
                    .accessibilityHidden(true)
            }
            .multilineTextAlignment(.leading)
            .padding(.vertical, 10)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}
