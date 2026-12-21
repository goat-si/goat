import SwiftUI

/// Localized copy & dispatching-bot resolution for RN's collapsible `> Bots · N running` row
/// (`apps/mobile/src/features/threads/ThreadListBotsFold.tsx` & `threadListBotsFoldRows.ts`).
public enum ThreadListBotsFold {
    public static func headerTitle(count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        if GoatL10n.isKoreanLocale(locale) {
            let bots = GoatL10n.string(.botsTitle, locale: locale)
            return "\(bots) · \(count)개 실행 중"
        }
        let template = GoatL10n.string(
            forKey: "threads_bots_fold_running",
            defaultValue: "Bots · %d running",
            locale: locale
        )
        return String(format: template, locale: locale, count)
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
                        .foregroundStyle(palette.iconMuted.color)
                        .rotationEffect(.degrees(isExpanded ? 90 : 0))
                        .accessibilityHidden(true)
                    Text(headerLabel)
                        .font(GoatL10n.font(size: 12, weight: .medium, locale: effectiveLocale))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    HStack(spacing: 4) {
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
        let title = trimmedTitle.isEmpty ? "Untitled thread" : trimmedTitle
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
                        .foregroundStyle(palette.foregroundMuted.color)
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
        .accessibilityLabel("\(title), \(subtitle)")
    }
}
