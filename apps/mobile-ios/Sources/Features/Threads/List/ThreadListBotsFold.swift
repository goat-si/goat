import SwiftUI

/// Localized copy for RN's collapsible `> Bots · N running` row
/// (`apps/mobile/src/features/threads/ThreadListBotsFold.tsx` & `threadListBotsFoldRows.ts`).
public enum ThreadListBotsFold {
    public static func headerTitle(count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        MobileFeatureL10n.format(.threadsBotsFoldRunning, locale: locale, count)
    }

    public static func accessibilityLabel(count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        headerTitle(count: count, locale: locale)
    }

    public static func accessibilityHint(expanded: Bool, locale: Locale = GoatL10n.activeLocale) -> String {
        expanded
            ? GoatL10n.sourceText("Collapses the coding threads bots are running.", locale: locale)
            : GoatL10n.sourceText("Expands the coding threads bots are running.", locale: locale)
    }
}

/// The bot that a thread in the fold works for.
struct ThreadListDispatchingBot: Equatable {
    /// Nil when the roster does not have it.
    let bot: BotRosterItem?
    let name: String
}

/// Keeps a bot's coding thread in the fold for a moment after its run ends, so the fold neither blinks nor closes
/// between two turns (RN `BOT_CODING_HOLD_MS`, `threadListBotsFoldAtom.ts:7-63`; Web `BotCodingFold.tsx:42-45`).
/// It keeps IDs only, so a running thread's updates write nothing and what is drawn is always the current thread.
struct ThreadBotsFoldHold: Equatable {
    static let duration: TimeInterval = 2.5

    struct Entry: Equatable {
        let id: String
        /// Nil while the run is on.
        let untilMs: Int64?
    }

    private var entries: [Entry] = [] {
        didSet { nextExpiry = ThreadListPartition.nextExpiryOfBotsFold(entries) }
    }

    var isEmpty: Bool { entries.isEmpty }
    var ids: [String] { entries.map(\.id) }
    /// When the next ended thread leaves.
    private(set) var nextExpiry: Date?

    mutating func note(running: [String], now: Date) {
        entries = ThreadListPartition.noteBotsFold(entries, running: running, now: now, duration: Self.duration)
    }

    mutating func expire(now: Date) { entries = ThreadListPartition.expireBotsFold(entries, now: now) }
}

extension ThreadsViewModel {
    private var isSearchingThreads: Bool {
        isSearchPresented && !searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    /// The bots fold's threads for a layout: those running, then those that ended just now. `threads` is every thread the phone
    /// knows: the drawn list leaves out a launched thread once its run ends.
    func botsFoldThreads(_ layout: ThreadListLayout, threads: [ThreadSummary]) -> [ThreadSummary] {
        let running = layout.runningBotThreads
        let held = Set(botsFoldHold.ids).subtracting(running.map(\.id))
        guard !held.isEmpty, !isSearchingThreads else { return running }
        return running + ThreadListPartition.heldBotThreads(
            held, in: threads, lifecycle: lifecycle, machineID: selectedMachineID, hidesGoatBotThreads: hidesGoatBotThreads, now: now()
        )
    }

    /// Takes only threads whose run is on. A held one that came back here would never leave.
    func noteRunningBotThreads(_ ids: [String]) {
        var hold = botsFoldHold
        // A search takes the fold away at once.
        if isSearchingThreads { hold = ThreadBotsFoldHold() }
        hold.note(running: ids, now: now())
        setBotsFoldHold(hold)
    }

    /// Lets go of the threads whose time is up. The fold starts closed when it comes back.
    func expireBotsFoldHold() {
        var hold = botsFoldHold
        hold.expire(now: now())
        setBotsFoldHold(hold)
    }

    private func setBotsFoldHold(_ hold: ThreadBotsFoldHold) {
        if botsFoldHold != hold { botsFoldHold = hold }
        if hold.isEmpty && isBotsFoldExpanded { isBotsFoldExpanded = false }
    }
}

/// Follows the running bot threads of the drawn layout.
struct ThreadBotsFoldObserver: ViewModifier {
    let viewModel: ThreadsViewModel
    let running: [String]

    func body(content: Content) -> some View {
        content
            .onChange(of: running, initial: true) { _, ids in viewModel.noteRunningBotThreads(ids) }
            .task(id: viewModel.botsFoldHold.nextExpiry) {
                guard let expiry = viewModel.botsFoldHold.nextExpiry else { return }
                try? await Task.sleep(for: .seconds(max(0, expiry.timeIntervalSince(viewModel.now())) + 0.05))
                if !Task.isCancelled { viewModel.expireBotsFoldHold() }
            }
    }
}

/// RN `ThreadListBotsFold` (`ThreadListBotsFold.tsx:26-94`): collapsible `> Bots · N running` row
/// above `Priority`, keeping running bot coding threads cleanly separated from regular user threads.
struct ThreadListBotsFoldView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let running: [ThreadSummary]
    let allThreads: [ThreadSummary]
    let bots: [BotRosterItem]
    let showsMachineLabel: Bool
    @Binding var isExpanded: Bool
    let onSelectThread: (ThreadSummary) -> Void

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    var body: some View {
        let count = running.count
        let headerLabel = ThreadListBotsFold.headerTitle(count: count, locale: effectiveLocale)
        VStack(spacing: 0) {
            Button {
                withAnimation(.snappy(duration: 0.2)) {
                    isExpanded.toggle()
                }
            } label: {
                HStack(spacing: 10) {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .rotationEffect(.degrees(isExpanded ? 90 : 0))
                        .accessibilityHidden(true)
                    Text(headerLabel)
                        .font(GoatL10n.font(size: 12, weight: .medium, locale: effectiveLocale))
                        .foregroundStyle(palette.iconMuted.color)
                        .lineLimit(1)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    HStack(spacing: 10) {
                        ForEach(running.prefix(8), id: \.id) { _ in
                            Circle()
                                .fill(palette.statusOnline.color)
                                .frame(width: 6, height: 6)
                        }
                    }
                    .accessibilityHidden(true)
                }
                .padding(.horizontal, 20)
                .padding(.top, 10)
                .padding(.bottom, 4)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(ThreadListBotsFold.accessibilityLabel(count: count, locale: effectiveLocale))
            .accessibilityHint(ThreadListBotsFold.accessibilityHint(expanded: isExpanded, locale: effectiveLocale))
            .accessibilityAddTraits(.isButton)
            .accessibilityIdentifier("threads-bots-fold-header")

            if isExpanded {
                let dispatchers = ThreadListPartition.dispatchingBots(for: running, among: allThreads, bots: bots)
                ForEach(running, id: \.id) { thread in
                    botCodingRow(thread, dispatcher: dispatchers[thread.id])
                }
            }
        }
    }

    private func botCodingRow(_ thread: ThreadSummary, dispatcher: ThreadListDispatchingBot?) -> some View {
        let bot = dispatcher?.bot
        let botName = dispatcher?.name ?? "GOAT"
        let trimmedTitle = thread.title.trimmingCharacters(in: .whitespacesAndNewlines)
        let title = trimmedTitle.isEmpty || trimmedTitle == "Untitled thread"
            ? MobileFeatureL10n.string(.threadsUntitled, locale: effectiveLocale)
            : trimmedTitle
        let machine = showsMachineLabel && !thread.machineName.isEmpty ? thread.machineName : nil
        let subtitle = machine.map { "\(botName) · \($0)" } ?? botName

        return Button {
            onSelectThread(thread)
        } label: {
            HStack(spacing: 10) {
                BotFaceAvatarView(
                    face: bot?.face,
                    botID: bot?.id ?? "goat",
                    isMain: bot == nil || bot?.id == "bot-main" || bot?.id == "goat",
                    machineID: bot?.machineID ?? thread.machineID,
                    size: 20
                )
                .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(title)
                        .font(.subheadline)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    Text(subtitle)
                        .font(.caption)
                        .foregroundStyle(palette.iconMuted.color)
                        .lineLimit(1)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 8)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("\(title), \(subtitle), \(GoatL10n.sourceText("running", locale: effectiveLocale))")
    }
}
