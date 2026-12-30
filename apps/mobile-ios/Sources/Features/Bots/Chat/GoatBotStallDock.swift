import Observation
import SwiftUI

/// The bot's work ledger and the stalls a person can still act on (Web `BotStallDock.tsx`).
@Observable
@MainActor
public final class BotWorkController {
    public private(set) var rows: [BotWorkRowRecord] = []
    public private(set) var notices: [BotWorkStallNotice] = []
    /// The cards of the workers the notices name. An archived worker, or one on a newer run, is no longer this stall.
    public private(set) var workers: [String: BotWorkerState] = [:]
    public private(set) var supportsStallAlerts = false
    public private(set) var supportsStallStop = false
    public private(set) var isLoading = false
    public private(set) var busyStallID: String?
    public private(set) var handledStallIDs: Set<String> = []
    public private(set) var errorMessage: String?
    /// The stall whose Stop or Keep waiting failed; its card alone shows `errorMessage`.
    public private(set) var failedStallID: String?

    /// The threads of the last list the host sent. `rows` also empties on a disconnect, which settles nothing.
    private var ledgerThreadIDs: Set<String> = []
    private let client: any GoatBotWorkClientProtocol
    public let environmentID: String?
    public let botID: String

    public init(client: any GoatBotWorkClientProtocol, environmentID: String?, botID: String) {
        self.client = client
        self.environmentID = environmentID
        self.botID = botID
    }

    public func refresh() async {
        isLoading = true
        defer { isLoading = false }
        do {
            rows = try await client.listBotWork(environmentID: environmentID, botID: botID)
            followLedger(rows)
            errorMessage = nil
        } catch {
            errorMessage = GoatCoreError.userFacingMessage(for: error, fallback: BotL10n.chatWorkLoadFailed(GoatL10n.activeLocale))
        }
        failedStallID = nil
    }

    /// Follows the host until the task ends. The list is read once per connection, when the host runs the watchdog and
    /// has not sent this bot's rows yet; after that the pushed rows are the list.
    public func follow() async {
        for await state in client.botWorkUpdates(environmentID: environmentID, botID: botID) {
            let becameAvailable = state.stallAlerts && !supportsStallAlerts
            supportsStallAlerts = state.stallAlerts
            supportsStallStop = state.stallStop
            if let pushed = state.rows {
                if rows != pushed { rows = pushed }
                followLedger(pushed)
            } else if becameAvailable {
                await refresh()
            } else if !rows.isEmpty {
                rows = []
            }
        }
    }

    private func followLedger(_ listed: [BotWorkRowRecord]) {
        ledgerThreadIDs = Set(listed.compactMap(\.threadID))
        dropSettledStalls()
    }

    /// Keeps each listed thread's last notice, the only one `BotWorkStallFilter` reads, and the handled marks of those.
    private func dropSettledStalls() {
        var kept: [BotWorkStallNotice] = []
        for notice in notices where ledgerThreadIDs.contains(notice.threadID) {
            if let place = kept.firstIndex(where: { $0.threadID == notice.threadID }) { kept[place] = notice } else { kept.append(notice) }
        }
        if notices != kept { notices = kept }
        let handled = handledStallIDs.intersection(kept.map(\.id))
        if handledStallIDs != handled { handledStallIDs = handled }
    }

    /// Stalled rows no loaded notice explains. The notice names the run that Stop and Keep waiting act on.
    public var stallsMissingNotice: [String] {
        guard supportsStallAlerts else { return [] }
        return rows.compactMap { row in
            guard row.state == .noProgress, let threadID = row.threadID,
                  !notices.contains(where: { $0.threadID == threadID && BotWorkStallFilter.sameInstant($0.lastActivityAt, row.since) })
            else { return nil }
            return "\(threadID)@\(row.since)"
        }
    }

    public func loadNotices(botID serviceBotID: String, chatID: String) async {
        guard !stallsMissingNotice.isEmpty,
              let signals = try? await client.loadBotChatSignals(botID: serviceBotID, chatID: chatID),
              !Task.isCancelled else { return }
        // An older stall's notice can have left the newest page; the ledger decides whether it still counts.
        notices = notices.filter { !signals.stallNotices.contains($0) } + signals.stallNotices
        dropSettledStalls()
        await refreshWorkers()
    }

    public func refreshWorkers() async {
        guard !notices.isEmpty else { return }
        let next = await client.botWorkers(environmentID: environmentID, threadIDs: Set(notices.map(\.threadID)))
        if workers != next { workers = next }
    }

    /// Reads the workers again on every workspace change until the task ends.
    public func followWorkers() async {
        let changes = GoatBotWorkspaceChanges()
        defer { withExtendedLifetime(changes) {} }
        for await _ in changes.stream {
            await refreshWorkers()
        }
    }

    public var currentStalls: [BotWorkStallNotice] {
        guard supportsStallAlerts else { return [] }
        return visibleStalls(
            from: notices,
            archivedThreadIDs: Set(workers.filter(\.value.isArchived).keys),
            activeRunIDByThreadID: workers.compactMapValues(\.activeRunID)
        )
    }

    public func visibleStalls(
        from notices: [BotWorkStallNotice],
        archivedThreadIDs: Set<String> = [],
        activeRunIDByThreadID: [String: String] = [:]
    ) -> [BotWorkStallNotice] {
        BotWorkStallFilter.activeStalls(
            notices: notices,
            workRows: rows,
            archivedThreadIDs: archivedThreadIDs,
            activeRunIDByThreadID: activeRunIDByThreadID
        ).filter { !handledStallIDs.contains($0.id) }
    }

    public func keepWaiting(on stall: BotWorkStallNotice) async {
        await performStallAction(stall, stop: false)
    }

    public func stopStalled(_ stall: BotWorkStallNotice) async {
        await performStallAction(stall, stop: true)
    }

    private func performStallAction(_ stall: BotWorkStallNotice, stop: Bool) async {
        guard busyStallID == nil else { return }
        busyStallID = stall.id
        errorMessage = nil
        failedStallID = nil
        defer { busyStallID = nil }
        do {
            let outcome = stop
                ? try await client.stopStalledBotWork(
                    environmentID: environmentID, workerThreadID: stall.threadID,
                    runID: stall.runID, lastActivityAt: stall.lastActivityAt
                )
                : try await client.waitOnStalledBotWork(
                    environmentID: environmentID, workerThreadID: stall.threadID,
                    runID: stall.runID, lastActivityAt: stall.lastActivityAt
                )
            switch outcome {
            case .applied, .alreadyCleared:
                handledStallIDs.insert(stall.id)
            }
        } catch {
            errorMessage = GoatCoreError.userFacingMessage(for: error, fallback: BotL10n.chatStallUpdateFailed(GoatL10n.activeLocale))
            failedStallID = stall.id
        }
    }
}

public enum BotStallDockCopy {
    public static func line(_ stall: BotWorkStallNotice, locale: Locale) -> String {
        let time = RFC3339FastParser.parseDate(stall.lastActivityAt).map { date in
            date.formatted(Date.FormatStyle(
                date: Calendar.current.isDateInToday(date) ? .omitted : .abbreviated, time: .shortened
            ).locale(locale))
        } ?? stall.lastActivityAt
        return BotL10n.chatStallLine(stall.title, time, locale)
    }

    public static func label(locale: Locale) -> String { BotL10n.chatStallLabel(locale) }
    public static func stop(locale: Locale) -> String { BotL10n.chatStallStop(locale) }
    public static func wait(locale: Locale) -> String { BotL10n.chatStallWait(locale) }
    public static func openTask(locale: Locale) -> String { BotL10n.chatStallOpenTask(locale) }
}

/// One card per stalled worker: what stalled, Stop (Open task on a host without the fenced stop) and Keep waiting.
public struct BotStallDockView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let stalls: [BotWorkStallNotice]
    let busyStallID: String?
    let errorMessage: String?
    let failedStallID: String?
    let supportsStop: Bool
    let onStop: (BotWorkStallNotice) -> Void
    let onKeepWaiting: (BotWorkStallNotice) -> Void
    let onOpenTask: (BotWorkStallNotice) -> Void

    public init(
        stalls: [BotWorkStallNotice],
        busyStallID: String?,
        errorMessage: String? = nil,
        failedStallID: String? = nil,
        supportsStop: Bool = true,
        onStop: @escaping (BotWorkStallNotice) -> Void,
        onKeepWaiting: @escaping (BotWorkStallNotice) -> Void,
        onOpenTask: @escaping (BotWorkStallNotice) -> Void
    ) {
        self.stalls = stalls
        self.busyStallID = busyStallID
        self.errorMessage = errorMessage
        self.failedStallID = failedStallID
        self.supportsStop = supportsStop
        self.onStop = onStop
        self.onKeepWaiting = onKeepWaiting
        self.onOpenTask = onOpenTask
    }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        if !stalls.isEmpty {
            VStack(spacing: 8) {
                ForEach(stalls) { card($0, locale: effectiveLocale) }
            }
            .padding(.horizontal, 16)
            .padding(.bottom, 8)
            .accessibilityElement(children: .contain)
            .accessibilityLabel(BotStallDockCopy.label(locale: effectiveLocale))
        }
    }

    private func card(_ stall: BotWorkStallNotice, locale: Locale) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Button { onOpenTask(stall) } label: {
                Text(BotStallDockCopy.line(stall, locale: locale))
                    .font(.subheadline)
                    .foregroundStyle(palette.foreground.color)
                    .multilineTextAlignment(.leading)
                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityHint(BotStallDockCopy.openTask(locale: locale))

            if failedStallID == stall.id, let errorMessage, !errorMessage.isEmpty {
                Text(errorMessage)
                    .font(.caption)
                    .foregroundStyle(palette.danger.color)
            }

            GoatBotWrapLayout(spacing: 8) {
                if supportsStop {
                    GoatBotPillButton(
                        label: BotStallDockCopy.stop(locale: locale), isPrimary: false, isDisabled: busyStallID != nil
                    ) { onStop(stall) }
                } else {
                    GoatBotPillButton(
                        label: BotStallDockCopy.openTask(locale: locale), isPrimary: false, isDisabled: false
                    ) { onOpenTask(stall) }
                }
                GoatBotPillButton(
                    label: BotStallDockCopy.wait(locale: locale), isPrimary: true, isDisabled: busyStallID != nil
                ) { onKeepWaiting(stall) }
            }
        }
        .padding(12)
        .background(palette.card.color, in: RoundedRectangle(cornerRadius: GoatBotFullMetrics.approvalRadius, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatBotFullMetrics.approvalRadius, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }
}

/// Mounts the dock in `GoatBotChatView` and keeps it on the open chat's ledger and notices.
struct GoatBotStallDockContainerView: View {
    let viewModel: GoatBotFullViewModel
    @State private var controller: BotWorkController?

    private struct NoticeKey: Equatable {
        let missing: [String]
        let lastRowID: String?
    }

    var body: some View {
        // The stack keeps the tasks alive while there is nothing to show: a modifier on an empty view never runs.
        VStack(spacing: 0) {
            BotStallDockView(
                stalls: controller?.currentStalls ?? [],
                busyStallID: controller?.busyStallID,
                errorMessage: controller?.errorMessage,
                failedStallID: controller?.failedStallID,
                supportsStop: controller?.supportsStallStop ?? false,
                onStop: { stall in Task { await controller?.stopStalled(stall) } },
                onKeepWaiting: { stall in Task { await controller?.keepWaiting(on: stall) } },
                onOpenTask: { stall in
                    viewModel.openActiveWork(GoatBotActiveWorkItem(
                        id: stall.threadID, title: stall.title, threadID: stall.threadID, machineID: viewModel.bot?.machineID
                    ))
                }
            )
        }
        .task(id: "\(viewModel.bot?.machineID ?? "")::\(viewModel.bot?.id ?? "")::\(viewModel.chatID ?? "")") {
            guard let client = viewModel.botWorkClient, let bot = viewModel.bot, viewModel.chatID != nil else {
                controller = nil
                return
            }
            let next = BotWorkController(
                client: client,
                environmentID: HostScopedThreadID.parse(bot.id)?.environmentID ?? bot.machineID,
                botID: HostScopedThreadID.rawThreadID(from: bot.id)
            )
            controller = next
            await next.follow()
        }
        .task(id: controller.map(ObjectIdentifier.init)) { await controller?.followWorkers() }
        // The notice can land in the log after the ledger row turns stalled, so a new chat row looks again.
        .task(id: NoticeKey(missing: controller?.stallsMissingNotice ?? [], lastRowID: viewModel.rows.last?.id)) {
            guard let controller, let bot = viewModel.bot, let chatID = viewModel.chatID else { return }
            await controller.loadNotices(botID: viewModel.canonicalServiceBotID(for: bot), chatID: chatID)
        }
    }
}
