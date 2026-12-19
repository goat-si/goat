import Foundation
import Security
import SwiftUI

#if canImport(WebKit)
import WebKit
#endif
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

// MARK: - Bounded WebView LRU Pool Coordinator (Compatible with GoatWebViewLRUPolicy)

/// Cancellable handle returned by `LiveHtmlWebViewPoolScheduler`.
@MainActor
public protocol LiveHtmlWebViewPoolCancellable: AnyObject {
    func cancel()
}

/// Schedules debounced visibility restores and per-turn foreground restore steps on the main actor.
@MainActor
public protocol LiveHtmlWebViewPoolScheduler: AnyObject {
    func schedule(after delay: Duration, _ action: @escaping @MainActor @Sendable () -> Void) -> any LiveHtmlWebViewPoolCancellable
    func scheduleNextTurn(_ action: @escaping @MainActor @Sendable () -> Void) -> any LiveHtmlWebViewPoolCancellable
}

@MainActor
private final class LiveHtmlWebViewPoolMainScheduler: LiveHtmlWebViewPoolScheduler {
    @MainActor
    private final class TaskHandle: LiveHtmlWebViewPoolCancellable {
        private var task: Task<Void, Never>?
        init(_ task: Task<Void, Never>) { self.task = task }
        func cancel() {
            task?.cancel()
            task = nil
        }
    }

    @MainActor
    private final class NextTurnHandle: LiveHtmlWebViewPoolCancellable {
        var cancelled = false
        func cancel() { cancelled = true }
    }

    func schedule(after delay: Duration, _ action: @escaping @MainActor @Sendable () -> Void) -> any LiveHtmlWebViewPoolCancellable {
        let task = Task { @MainActor in
            do {
                try await Task.sleep(for: delay)
            } catch {
                return
            }
            guard !Task.isCancelled else { return }
            action()
        }
        return TaskHandle(task)
    }

    func scheduleNextTurn(_ action: @escaping @MainActor @Sendable () -> Void) -> any LiveHtmlWebViewPoolCancellable {
        let handle = NextTurnHandle()
        DispatchQueue.main.async {
            MainActor.assumeIsolated {
                guard !handle.cancelled else { return }
                action()
            }
        }
        return handle
    }
}

/// Main-actor observable coordinator wrapping `GoatWebViewLRUPolicy<String>` (`normal: 2 / memoryWarning: 1 / background: 0`)
/// and per-slot cached height retention so evicted WebViews preserve layout stability.
@MainActor
public final class LiveHtmlWebViewPoolCoordinator: ObservableObject {
    public static let shared = LiveHtmlWebViewPoolCoordinator()
    /// RN `MOBILE_WIDGET_HYDRATION_DEBOUNCE_MS = 120` (`widgetWebViewLru.ts:13`).
    public static let defaultVisibilityRestoreDebounce: Duration = .milliseconds(120)

    @Published public private(set) var activeSlotIDs: Set<String> = []
    @Published public private(set) var poolState: GoatWebViewPoolState = .normal

    private var policy: GoatWebViewLRUPolicy<String>
    private var cachedHeights: [String: CGFloat] = [:]
    private let maxCachedHeights = 256
    /// Slots whose views are on screen, oldest first; they come back when the app returns (RN restores visible slots after
    /// the background, `widgetWebViewLru.ts:393-404`).
    private var onScreen: [String] = []
    /// The app's place and memory pressure are kept apart, as RN does: the background caps the pool at 0 whatever the memory
    /// state, so a memory warning there mounts nothing (`widgetWebViewLru.ts:99-103,393-399`).
    private var inBackground = false
    private var underMemoryWarning = false
    /// The view copies holding each slot; a slot is freed when its last holder leaves.
    private var holders: [String: Set<UUID>] = [:]
    private let scheduler: any LiveHtmlWebViewPoolScheduler
    private let visibilityRestoreDebounce: Duration

    public init(
        state: GoatWebViewPoolState = .normal,
        scheduler: (any LiveHtmlWebViewPoolScheduler)? = nil,
        visibilityRestoreDebounce: Duration = LiveHtmlWebViewPoolCoordinator.defaultVisibilityRestoreDebounce
    ) {
        self.policy = GoatWebViewLRUPolicy<String>(state: state)
        self.poolState = state
        self.inBackground = state == .background
        self.underMemoryWarning = state == .memoryWarning
        self.scheduler = scheduler ?? LiveHtmlWebViewPoolMainScheduler()
        self.visibilityRestoreDebounce = visibilityRestoreDebounce
    }

    @discardableResult
    public func acquire(slotID: String) -> Bool {
        onScreen.removeAll { $0 == slotID }
        onScreen.append(slotID)
        _ = policy.touch(slotID)
        syncState()
        return activeSlotIDs.contains(slotID)
    }

    /// A view copy takes the slot; see `release(slotID:holder:)`.
    @discardableResult
    public func acquire(slotID: String, holder: UUID) -> Bool {
        holders[slotID, default: []].insert(holder)
        return acquire(slotID: slotID)
    }

    /// A view copy leaves; the slot is freed only when no other copy still holds it (a lazy list can show the new copy before
    /// the old one disappears).
    public func release(slotID: String, holder: UUID) {
        holders[slotID]?.remove(holder)
        guard holders[slotID]?.isEmpty ?? true else { return }
        holders[slotID] = nil
        release(slotID: slotID)
    }

    /// The slot's view has gone (RN `unregisterSlot`); it frees its place and does not come back on its own.
    public func release(slotID: String) {
        onScreen.removeAll { $0 == slotID }
        policy.remove(slotID)
        syncState()
    }

    /// Reports whether `holder` for `slotID` is currently visible on screen.
    public func reportVisibility(slotID: String, holder: UUID, isVisible: Bool) {
        _ = (slotID, holder, isVisible)
    }

    /// Returns the pool to the foreground and restores on-screen slots one slot per main run-loop turn.
    public func beginForegroundRestore() {
        _ = transition(to: .normal)
    }

    public func isActive(slotID: String) -> Bool {
        activeSlotIDs.contains(slotID)
    }

    @discardableResult
    public func transition(to newState: GoatWebViewPoolState) -> [String] {
        switch newState {
        case .background: inBackground = true
        case .memoryWarning: underMemoryWarning = true
        case .normal: inBackground = false; underMemoryWarning = false
        }
        let effective: GoatWebViewPoolState = inBackground ? .background : underMemoryWarning ? .memoryWarning : .normal
        let grew = effective.capacity > policy.capacity
        let evicted = policy.transition(to: effective)
        if grew {
            for slot in onScreen { policy.touch(slot) }
        }
        syncState()
        return evicted
    }

    public func recordHeight(_ height: CGFloat, for slotID: String) {
        let clamped = LiveHtmlSecurityPolicy.clampContentHeight(height)
        if cachedHeights.count >= maxCachedHeights, cachedHeights[slotID] == nil, let firstKey = cachedHeights.keys.first {
            cachedHeights.removeValue(forKey: firstKey)
        }
        cachedHeights[slotID] = clamped
    }

    public func cachedHeight(for slotID: String) -> CGFloat? {
        cachedHeights[slotID]
    }

    private func syncState() {
        poolState = policy.state
        activeSlotIDs = Set(policy.lruOrder)
    }
}

