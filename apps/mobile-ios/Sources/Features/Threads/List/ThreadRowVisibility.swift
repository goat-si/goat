import SwiftUI

/// Viewport visibility state machine for a virtualized `ThreadRowView` cell
/// (PR #6404 `7d8fcd204cf` OPT-19 `thread-list-row-visibility.tsx` + Round 2 recycled-cell guard).
///
/// Guards against SwiftUI `List` / `LazyVStack` cell reuse delivering an out-of-order `onDisappear`
/// from a previously recycled row key after a newer row key has already appeared in the same cell.
public struct ThreadRowVisibilityState: Equatable, Sendable {
    public private(set) var activeRowKey: String?
    public private(set) var activeToken: UInt64 = 0
    public private(set) var isVisible: Bool = false

    public init() {}

    /// Records that `rowKey` appeared in the viewport and returns a monotonic visibility token.
    @discardableResult
    public mutating func markAppeared(rowKey: String) -> UInt64 {
        activeToken &+= 1
        activeRowKey = rowKey
        isVisible = true
        return activeToken
    }

    /// Marks the row invisible ONLY when both `rowKey` and `token` match the currently active appearance.
    /// Out-of-order `onDisappear` callbacks from previously recycled rows are safely ignored.
    public mutating func markDisappeared(rowKey: String, token: UInt64) {
        guard activeRowKey == rowKey, activeToken == token else { return }
        isVisible = false
    }
}

/// Strict viewport + foreground tick gate for ThreadRowView spinners, elapsed timers, relative times,
/// and snooze wake minute clocks (PR #6404 OPT-19: timers tick ONLY for visible on-screen rows).
public enum ThreadRowTickGate {
    public static func shouldTick(
        isTabActive: Bool,
        scenePhase: ScenePhase,
        isRowVisible: Bool
    ) -> Bool {
        isTabActive && scenePhase == .active && isRowVisible
    }
}

/// Keyed invisible probe attached via `.background { ThreadRowVisibilityProbe(rowKey: row.id, state: $visibilityState).id(row.id) }`
/// so each `row.id` owns its own captured visibility token and out-of-order `onDisappear` events from recycled
/// cells pass the OLD `(rowKey, token)` and are cleanly rejected (C-Gate R1 P1-4, OPT-19 Round 2).
struct ThreadRowVisibilityProbe: View {
    let rowKey: String
    @Binding var state: ThreadRowVisibilityState
    @State private var capturedToken: UInt64 = 0

    var body: some View {
        Color.clear
            .accessibilityHidden(true)
            .onAppear {
                capturedToken = state.markAppeared(rowKey: rowKey)
            }
            .onDisappear {
                state.markDisappeared(rowKey: rowKey, token: capturedToken)
            }
    }
}

/// Minute-boundary `TimelineSchedule` for snoozed row wake labels, run ONLY when `ThreadRowTickGate.shouldTick`
/// is true so offscreen expanded launch children never fire minute timers (OPT-19 P2).
struct ThreadSnoozeWakeSchedule: TimelineSchedule {
    let until: Date

    func entries(from startDate: Date, mode: TimelineScheduleMode) -> Entries {
        Entries(until: until, current: startDate)
    }

    struct Entries: Sequence, IteratorProtocol {
        let until: Date
        var current: Date?

        mutating func next() -> Date? {
            guard let date = current else { return nil }
            let remaining = until.timeIntervalSince(date)
            if remaining <= 0 {
                current = nil
                return date
            }
            // C-Gate R1 P2-2: step every 60s under 2h so `2h -> 1h -> 59m` transitions never stall up to 59 minutes;
            // above 2h, clamp hourly ticks to `until - 1h` so minute stepping begins right at the 1h boundary.
            if remaining < 7_200 {
                let nextBoundary = Date(timeIntervalSince1970: (floor(date.timeIntervalSince1970 / 60) + 1) * 60)
                current = Swift.min(nextBoundary, until)
            } else {
                let nextHour = Date(timeIntervalSince1970: (floor(date.timeIntervalSince1970 / 3_600) + 1) * 3_600)
                let minuteThreshold = until.addingTimeInterval(-7_200)
                current = Swift.min(nextHour, Swift.max(date.addingTimeInterval(60), minuteThreshold))
            }
            return date
        }
    }
}
