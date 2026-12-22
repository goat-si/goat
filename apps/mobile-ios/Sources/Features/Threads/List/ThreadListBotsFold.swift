import SwiftUI

/// Localized copy & dispatching-bot resolution for RN's collapsible `> Bots · N running` row
/// (`apps/mobile/src/features/threads/ThreadListBotsFold.tsx` & `threadListBotsFoldRows.ts`).
public enum ThreadListBotsFold {
    public static func headerTitle(count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        MobileFeatureL10n.format(.threadsBotsFoldRunning, locale: locale, count)
    }

    public static func accessibilityLabel(count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        headerTitle(count: count, locale: locale)
    }

    public static func accessibilityHint(expanded: Bool, locale: Locale = GoatL10n.activeLocale) -> String {
        if GoatL10n.isKoreanLocale(locale) {
            return expanded ? "봇이 실행 중인 스레드를 접습니다." : "봇이 실행 중인 스레드를 펼칩니다."
        }
        return expanded
            ? "Collapses the coding threads bots are running."
            : "Expands the coding threads bots are running."
    }

    /// Resolves the dispatching bot for a folded bot coding thread by walking its launch / parent
    /// lineage against `allThreads` and matching `bots` (`threadListBotsFoldRows.ts:69-99`).
    public static func dispatchingBot(
        for thread: ThreadSummary,
        allThreads: [ThreadSummary],
        bots: [BotRosterItem]
    ) -> BotRosterItem? {
        guard !bots.isEmpty else { return nil }
        var byID: [String: ThreadSummary] = [:]
        var byMachineRaw: [String: ThreadSummary] = [:]
        for item in allThreads {
            byID[item.id] = item
            let raw = ThreadGoatBotVisibility.rawThreadID(item.id)
            byMachineRaw["\(item.machineID)\u{0000}\(raw)"] = item
        }

        var seen = Set<String>()
        var queue: [(machineID: String, threadID: String)] = [(thread.machineID, thread.id)]
        var cursor = 0
        while cursor < queue.count && cursor < 32 {
            let (machineID, candidateID) = queue[cursor]
            cursor += 1
            let raw = ThreadGoatBotVisibility.rawThreadID(candidateID)
            let visitKey = "\(machineID)\u{0000}\(raw)"
            guard seen.insert(visitKey).inserted else { continue }

            if let matched = bots.first(where: { bot in
                guard let session = bot.activeThreadID, !session.isEmpty else { return false }
                let sessionRaw = ThreadGoatBotVisibility.rawThreadID(session)
                return (bot.machineID == machineID || bot.machineID.isEmpty)
                    && (session == candidateID || sessionRaw == raw)
            }) {
                return matched
            }

            let current = byID[candidateID] ?? byMachineRaw[visitKey] ?? (cursor == 1 ? thread : nil)
            guard let current else { continue }
            if let origin = current.launchOrigin, !origin.threadID.isEmpty {
                queue.append((origin.environmentID ?? current.machineID, origin.threadID))
            }
            if let parent = current.parentThreadID, !parent.isEmpty {
                queue.append((current.machineID, parent))
            }
            if let lineageParent = current.lineageParentThreadID,
               !lineageParent.isEmpty,
               lineageParent != current.parentThreadID,
               current.lineageRelationship == "subagent" {
                queue.append((current.machineID, lineageParent))
            }
        }
        return bots.first(where: { $0.id == "bot-main" || $0.id == "goat" }) ?? bots.first
    }
}

/// Keeps a bot's coding thread in the fold for a moment after its run ends, so the fold neither blinks nor closes
/// between two turns (RN `BOT_CODING_HOLD_MS`, `threadListBotsFoldAtom.ts:7-63`; Web `BotCodingFold.tsx:42-45`).
struct ThreadBotsFoldHold: Equatable {
    static let duration: TimeInterval = 2.5

    private struct Entry: Equatable {
        let thread: ThreadSummary
        /// Nil while the run is on.
        let until: Date?
    }

    private var entries: [Entry] = []
    private var scope = ""

    var isEmpty: Bool { entries.isEmpty }
    /// When the next ended thread leaves.
    var nextExpiry: Date? { entries.compactMap(\.until).min() }

    /// The threads to draw: those running, then those that ended just now. Another scope (a filter or search) holds none.
    func rows(running: [ThreadSummary], scope: String) -> [ThreadSummary] {
        guard self.scope == scope, !entries.isEmpty else { return running }
        let ids = Set(running.map(\.id))
        return running + entries.map(\.thread).filter { !ids.contains($0.id) }
    }

    mutating func note(running: [ThreadSummary], scope: String, now: Date) {
        let ids = Set(running.map(\.id))
        let ended = self.scope != scope ? [] : entries.compactMap { entry -> Entry? in
            guard !ids.contains(entry.thread.id) else { return nil }
            let until = entry.until ?? now.addingTimeInterval(Self.duration)
            return until > now ? Entry(thread: entry.thread, until: until) : nil
        }
        self.scope = scope
        entries = running.map { Entry(thread: $0, until: nil) } + ended
    }

    mutating func expire(now: Date) {
        entries.removeAll { $0.until.map { $0 <= now } ?? false }
    }
}

extension ThreadsViewModel {
    private var botsFoldScope: String {
        "\(selectedMachineID ?? "")\u{0}\(selectedProjectName ?? "")\u{0}\(isSearchPresented && !searchQuery.isEmpty)"
    }

    /// The bots fold's threads for a layout.
    func botsFoldThreads(_ layout: ThreadListLayout) -> [ThreadSummary] {
        let rows = botsFoldHold.rows(running: layout.runningBotThreads, scope: botsFoldScope)
        guard rows.count > layout.runningBotThreads.count else { return rows }
        // With bot threads shown in Threads, one that ended is a row there already.
        let listed = Set(layout.rows.map(\.id))
        return rows.filter { !listed.contains($0.id) }
    }

    func noteRunningBotThreads(_ running: [ThreadSummary]) {
        var hold = botsFoldHold
        hold.note(running: running, scope: botsFoldScope, now: now())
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
    let running: [ThreadSummary]

    func body(content: Content) -> some View {
        content
            .onChange(of: running, initial: true) { _, threads in viewModel.noteRunningBotThreads(threads) }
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
                ForEach(running, id: \.id) { thread in
                    botCodingRow(thread)
                }
            }
        }
    }

    private func botCodingRow(_ thread: ThreadSummary) -> some View {
        let bot = ThreadListBotsFold.dispatchingBot(for: thread, allThreads: allThreads, bots: bots)
        let botName = bot?.name ?? "GOAT"
        let trimmedTitle = thread.title.trimmingCharacters(in: .whitespacesAndNewlines)
        let title = trimmedTitle.isEmpty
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
        .accessibilityLabel("\(title), \(subtitle), \(GoatL10n.isKoreanLocale(effectiveLocale) ? "실행 중" : "running")")
    }
}
