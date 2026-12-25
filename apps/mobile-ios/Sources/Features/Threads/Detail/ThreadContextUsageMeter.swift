import Foundation
import Observation
import SwiftUI

/// How full the thread's context window is, from the host's `ThreadTokenUsageSnapshot` (`crates/goat2-contracts/src/usage.rs`).
struct ThreadContextUsage: Sendable, Equatable {
    /// `PRE_COMPACTION_CONTEXT_RATIO_THRESHOLD`: below it the host refuses a fork that is not forced.
    static let preCompactForkThreshold = 0.65

    let usedTokens: UInt64
    let maxTokens: UInt64?
    /// What the host compares with the threshold (`pre_compaction.rs:36-59`): the last request, not the running total.
    let pressureTokens: UInt64
    let pressureMaxTokens: UInt64?
    let updatedAt: Date?

    init?(usage: [String: Any], updatedAt: Date?) {
        let number = LiveGoatCoreClientProjections.uint64Value
        guard let used = number(usage["usedTokens"]) else { return nil }
        let max = number(usage["maxTokens"]).flatMap { $0 > 0 ? $0 : nil }
        guard used > 0 || max != nil else { return nil }
        usedTokens = used
        maxTokens = max
        pressureTokens = number(usage["lastUsedTokens"]) ?? number(usage["lastInputTokens"]) ?? used
        pressureMaxTokens = max ?? number(usage["autoCompactThreshold"]).flatMap { $0 > 0 ? $0 : nil }
        self.updatedAt = updatedAt
    }

    var fraction: Double? { maxTokens.map { min(1, Double(usedTokens) / Double($0)) } }

    var recommendsFork: Bool {
        pressureMaxTokens.map { Double(pressureTokens) / Double($0) >= Self.preCompactForkThreshold } ?? false
    }

    /// The newest usage the phone holds. The host sends `thread_usage` only while a turn runs, so an idle thread reads its
    /// loaded log. A cleared session or another branch starts empty, and an older live event does not bring the old value back.
    static func resolve(lines: [[String: Any]], live: HostThreadUsageEvent?) -> ThreadContextUsage? {
        var logged: ThreadContextUsage?
        var clearedAt: Date?
        for line in lines {
            let at = LiveGoatCoreClientProjections.parseDates(line).createdAt
            switch (line["type"] as? String) ?? "" {
            case "session.cleared", "branch.switched":
                logged = nil
                clearedAt = at ?? clearedAt
            case "run.finished":
                if let usage = line["tokenUsage"] as? [String: Any] { logged = Self(usage: usage, updatedAt: at) ?? logged }
            case "checkpoint":
                if let usage = (line["card"] as? [String: Any])?["contextUsage"] as? [String: Any] {
                    logged = Self(usage: usage, updatedAt: at) ?? logged
                }
            default:
                break
            }
        }
        guard let live, let root = LiveGoatCoreClientProjections.parseJSONObject(live.rawJSON) else { return logged }
        let liveAt = LiveGoatCoreClientProjections.parseDates(["at": live.updatedAt ?? ""]).createdAt
        guard let current = Self(usage: (root["usage"] as? [String: Any]) ?? root, updatedAt: liveAt) else { return logged }
        if let newest = [clearedAt, logged?.updatedAt].compactMap({ $0 }).max() {
            // `<` only: the iOS 27.2 beta has no `Date >=`.
            guard let liveAt, !(liveAt < newest) else { return logged }
        }
        return current
    }
}

@Observable
@MainActor
final class ThreadContextUsageState {
    var usage: ThreadContextUsage?
    var isForking = false
}

extension LiveGoatCoreClient {
    /// The usage stored for a thread, by the machine that owns it, together with the thread's loaded log.
    func storedContextUsage(threadID: String, machineID: String?) -> ThreadContextUsage? {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID) else { return nil }
        let owners = if let remote = target.remoteMachineNodeID {
            [remote, target.logicalEnvironmentID]
        } else {
            [target.transportEnvironmentID, frames.catalog.localNodeID(forTransport: target.transportEnvironmentID)].compactMap { $0 }
        }
        let live = owners.lazy
            .compactMap { self.frames.latestThreadUsage(environmentID: $0, threadID: target.wireThreadID) }
            .first
        return ThreadContextUsage.resolve(
            lines: historyPages.cachedParsedPage(scopedThreadID: target.cacheScopedID)?.lines ?? [],
            live: live
        )
    }
}

@MainActor
extension ThreadDetailViewModel {
    private static let usageStates = ThreadDetailSideStates { ThreadContextUsageState() }

    var contextUsageState: ThreadContextUsageState { Self.usageStates.state(for: self) }

    var canPreCompactFork: Bool {
        client is any GoatThreadQueueBackfillClientProtocol && !isMachineOffline && contextUsageState.usage?.recommendsFork == true
    }

    func refreshContextUsage() async {
        _ = await ThreadDetailLiveAccess.states.state(for: self).resolve(client)
        applyContextUsage()
    }

    func applyContextUsage() {
        guard let live = ThreadDetailLiveAccess.states.state(for: self).client else { return }
        let next = live.storedContextUsage(threadID: inlineDiffScopedThreadID, machineID: machineID)
        if contextUsageState.usage != next { contextUsageState.usage = next }
    }

    func handleContextUsageEvent(_ event: HostThreadUsageEvent) {
        let raw = HostScopedThreadID.rawThreadID(from: threadID)
        guard raw == event.threadID || raw.hasSuffix(":\(event.threadID)") else { return }
        applyContextUsage()
    }

    /// Starts a clean thread from a checkpoint summary and opens it. Never forces: the host decides at its own threshold.
    @discardableResult
    func preCompactFork() async -> Bool {
        let state = contextUsageState
        guard canPreCompactFork, !state.isForking, let forking = client as? any GoatThreadQueueBackfillClientProtocol else { return false }
        state.isForking = true
        defer { state.isForking = false }
        let scopedID = inlineDiffScopedThreadID
        do {
            let result = try await forking.preCompactForkThread(threadID: scopedID, title: nil, force: nil)
            openedForkedThread = forkedSummary(rawForkID: result.threadID, sourceID: scopedID)
            return true
        } catch {
            sessionActionAlert = ComposerAlert(
                title: ThreadContextUsageL10n.forkFailed(locale: GoatL10n.activeLocale),
                message: GoatCoreError.userFacingMessage(for: error, fallback: error.localizedDescription)
            )
            return false
        }
    }

    /// The host answers with the bare id. A peer's thread keeps its machine prefix, as `forkThread` does.
    private func forkedSummary(rawForkID: String, sourceID: String) -> ThreadSummary {
        let environmentID = HostScopedThreadID.environmentID(from: sourceID) ?? machineID ?? ""
        let raw = if let peer = LiveSurfaceThreadIds.parseRemoteMachineThread(sourceID) {
            "\(LiveSurfaceThreadIds.remoteMachinePrefix)\(peer.nodeId):\(rawForkID)"
        } else {
            rawForkID
        }
        let source = feedDetail?.summary
        return ThreadSummary(
            id: HostScopedThreadID.format(environmentID: environmentID, threadID: raw),
            title: source?.title ?? "", projectName: source?.projectName ?? "", machineName: source?.machineName ?? "",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false,
            machineID: environmentID, projectID: source?.projectID ?? "", updatedAt: Date()
        )
    }
}

/// Copy from the web context ring (`contextUsage.*`).
enum ThreadContextUsageL10n {
    private static func pick(_ en: GoatL10nSourceText, _ ko: String, _ locale: Locale) -> String {
        GoatL10n.sourceText(en, ko: ko, locale: locale)
    }

    /// RN `formatMobileContextUsageSummary` (`ComposerStatusSheet.tsx:34-54`).
    static func percent(_ usage: ThreadContextUsage, locale: Locale) -> String {
        guard let fraction = usage.fraction else {
            return pick("\(compact(usage.usedTokens)) tokens used", "\(compact(usage.usedTokens)) 토큰 사용", locale)
        }
        let value = fraction * 100
        let text = (value < 10 ? trimmed(value) : String(Int(value.rounded()))) + "%"
        return pick("\(text) used", "\(text) 사용", locale)
    }

    static func tokens(_ usage: ThreadContextUsage, locale: Locale) -> String {
        guard let max = usage.maxTokens else { return percent(usage, locale: locale) }
        return "\(compact(usage.usedTokens)) / \(compact(max)) " + pick("tokens", "토큰", locale)
    }

    static func title(locale: Locale) -> String { pick("Context window", "컨텍스트 윈도우", locale) }

    static func fork(busy: Bool, locale: Locale) -> String {
        busy ? pick("Forking…", "분기하는 중…", locale) : pick("Fork with checkpoint summary", "체크포인트 요약으로 분기", locale)
    }

    static func forkFailed(locale: Locale) -> String { pick("Could not fork thread", "스레드를 분기하지 못했어요", locale) }

    private static func trimmed(_ value: Double) -> String {
        let text = String(format: "%.1f", value)
        return text.hasSuffix(".0") ? String(text.dropLast(2)) : text
    }

    private static func compact(_ tokens: UInt64) -> String {
        let value = Double(tokens)
        if tokens >= 1_000_000 { return (tokens >= 10_000_000 ? String(Int((value / 1_000_000).rounded())) : trimmed(value / 1_000_000)) + "M" }
        if tokens >= 1_000 { return (tokens >= 100_000 ? String(Int((value / 1_000).rounded())) : trimmed(value / 1_000)) + "k" }
        return String(tokens)
    }
}

/// A quiet ring and percent above the composer. A tap shows the token counts. The fork joins it from 65% on.
/// Nothing shows until the thread reports usage.
struct ThreadContextUsageMeterView: View {
    let viewModel: ThreadDetailViewModel
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatHaptics) private var haptics
    @Environment(\.locale) private var environmentLocale
    @State private var showsTokens = false

    /// Web ring tiers: ink until 90%, then danger (`ContextUsageRing.tsx`).
    private static let dangerFraction = 0.9

    var body: some View {
        if let usage = viewModel.contextUsageState.usage {
            let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale)
            let percent = ThreadContextUsageL10n.percent(usage, locale: locale)
            let tokens = ThreadContextUsageL10n.tokens(usage, locale: locale)
            HStack(spacing: 8) {
                Button {
                    haptics?.selectionTick()
                    showsTokens.toggle()
                } label: {
                    HStack(spacing: 6) {
                        if let fraction = usage.fraction { ring(fraction) }
                        Text(showsTokens ? tokens : percent)
                            .font(GoatTokens.Typography.caption.monospacedDigit())
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                    }
                    .contentShape(Rectangle().inset(by: -10))
                }
                .buttonStyle(.plain)
                .accessibilityLabel(ThreadContextUsageL10n.title(locale: locale))
                .accessibilityValue("\(percent), \(tokens)")
                Spacer(minLength: 0)
                if viewModel.canPreCompactFork {
                    let busy = viewModel.contextUsageState.isForking
                    Button {
                        haptics?.selectionTick()
                        Task { await viewModel.preCompactFork() }
                    } label: {
                        Label(ThreadContextUsageL10n.fork(busy: busy, locale: locale), systemImage: "arrow.triangle.branch")
                            .font(GoatTokens.Typography.caption.weight(.medium))
                            .foregroundStyle(busy ? palette.foregroundMuted.color : palette.foreground.color)
                            .lineLimit(1)
                            .contentShape(Rectangle().inset(by: -10))
                    }
                    .buttonStyle(.plain)
                    .disabled(busy)
                }
            }
            .padding(.horizontal, 10)
        }
    }

    private func ring(_ fraction: Double) -> some View {
        ZStack {
            Circle().stroke(palette.border.color, lineWidth: 2)
            Circle()
                .trim(from: 0, to: fraction)
                .stroke(
                    fraction >= Self.dangerFraction ? palette.danger.color : palette.foreground.color,
                    style: StrokeStyle(lineWidth: 2, lineCap: .round)
                )
                .rotationEffect(.degrees(-90))
        }
        .frame(width: 14, height: 14)
    }
}
