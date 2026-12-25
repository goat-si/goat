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
    private struct HolderKey: Hashable {
        let slotID: String
        let holder: UUID
    }

    /// The view copies holding each slot; a slot is freed when its last holder leaves.
    private var holders: [String: Set<UUID>] = [:]
    /// View copies that explicitly reported offscreen (`isVisible == false`).
    private var hiddenHolders: [String: Set<UUID>] = [:]
    /// View copies that reported to be on screen. A row can be mounted far below the screen, and its visual appears there.
    private var visibleHolders: [String: Set<UUID>] = [:]
    /// Pending 120 ms debounced re-acquire handles for paused holders that came back on screen.
    private var visibilityRestoreHandles: [HolderKey: any LiveHtmlWebViewPoolCancellable] = [:]
    /// Pending next-turn handle while staggering foreground WebView restores (1 slot per main run-loop turn).
    private var foregroundRestoreHandle: (any LiveHtmlWebViewPoolCancellable)?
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
        cancelVisibilityRestores(for: slotID)
        onScreen.removeAll { $0 == slotID }
        onScreen.append(slotID)
        // The ones nobody sees give way first.
        keepSeenSlotsLongest()
        let seen = policy.lruOrder.filter { $0 != slotID && isSeen($0) }
        _ = policy.touch(slotID)
        // A visual nobody sees yet never takes the place of one that is seen. It gets its own when it comes on screen.
        if !isSeen(slotID) { for slot in seen { policy.touch(slot) } }
        syncState()
        return activeSlotIDs.contains(slotID)
    }

    /// A view copy takes the slot; see `release(slotID:holder:)`.
    @discardableResult
    public func acquire(slotID: String, holder: UUID) -> Bool {
        holders[slotID, default: []].insert(holder)
        clearHidden(slotID: slotID, holder: holder)
        return acquire(slotID: slotID)
    }

    /// A view copy leaves; the slot is freed only when no other copy still holds it (a lazy list can show the new copy before
    /// the old one disappears). Unknown holders are ignored so they cannot release slots acquired without a holder.
    public func release(slotID: String, holder: UUID) {
        guard holders[slotID]?.remove(holder) != nil else { return }
        cancelVisibilityRestore(slotID: slotID, holder: holder)
        clearHidden(slotID: slotID, holder: holder)
        visibleHolders[slotID]?.remove(holder)
        guard holders[slotID]?.isEmpty == true else { return }
        holders[slotID] = nil
        release(slotID: slotID)
    }

    /// The slot's view has gone (RN `unregisterSlot`); it frees its place and does not come back on its own.
    public func release(slotID: String) {
        holders[slotID] = nil
        cancelVisibilityRestores(for: slotID)
        hiddenHolders[slotID] = nil
        visibleHolders[slotID] = nil
        onScreen.removeAll { $0 == slotID }
        policy.remove(slotID)
        syncState()
    }

    /// Reports whether `holder` for `slotID` is currently visible on screen.
    /// When a paused holder becomes visible, it re-acquires after `visibilityRestoreDebounce` (120 ms),
    /// cancelling if it becomes hidden, released, or backgrounded first (RN `widgetWebViewLru.ts:13,156-175`).
    public func reportVisibility(slotID: String, holder: UUID, isVisible: Bool) {
        if !isVisible {
            cancelVisibilityRestore(slotID: slotID, holder: holder)
            visibleHolders[slotID]?.remove(holder)
            if holders[slotID]?.contains(holder) == true {
                hiddenHolders[slotID, default: []].insert(holder)
            }
            return
        }
        clearHidden(slotID: slotID, holder: holder)
        guard holders[slotID]?.contains(holder) == true else { return }
        visibleHolders[slotID, default: []].insert(holder)
        guard !inBackground else { return }
        if isActive(slotID: slotID) {
            cancelVisibilityRestore(slotID: slotID, holder: holder)
            return
        }
        let key = HolderKey(slotID: slotID, holder: holder)
        guard visibilityRestoreHandles[key] == nil else { return }
        visibilityRestoreHandles[key] = scheduler.schedule(after: visibilityRestoreDebounce) { [weak self] in
            guard let self else { return }
            self.visibilityRestoreHandles.removeValue(forKey: key)
            guard !self.inBackground,
                  self.holders[slotID]?.contains(holder) == true,
                  self.hiddenHolders[slotID]?.contains(holder) != true,
                  !self.isActive(slotID: slotID) else {
                return
            }
            self.acquire(slotID: slotID, holder: holder)
        }
    }

    /// Returns the pool to the foreground and restores visible on-screen slots one slot per main run-loop turn
    /// instead of mounting every WebView on the same frame (RN `widgetWebViewLru.ts:361-399`).
    public func beginForegroundRestore() {
        cancelForegroundRestore()
        let wasConstrained = inBackground || underMemoryWarning || policy.state != .normal
        inBackground = false
        underMemoryWarning = false
        guard wasConstrained else { return }
        _ = policy.transition(to: .normal)
        let restorable = restorableOnScreenSlots()
        guard !restorable.isEmpty else {
            syncState()
            return
        }
        stepForegroundRestore(budget: max(1, policy.lruOrder.count + 1))
    }

    public func isActive(slotID: String) -> Bool {
        activeSlotIDs.contains(slotID)
    }

    @discardableResult
    public func transition(to newState: GoatWebViewPoolState) -> [String] {
        cancelForegroundRestore()
        switch newState {
        case .background:
            inBackground = true
            cancelAllVisibilityRestores()
        case .memoryWarning:
            underMemoryWarning = true
        case .normal:
            inBackground = false
            underMemoryWarning = false
        }
        let effective: GoatWebViewPoolState = inBackground ? .background : underMemoryWarning ? .memoryWarning : .normal
        let grew = effective.capacity > policy.capacity
        keepSeenSlotsLongest()
        let evicted = policy.transition(to: effective)
        if grew {
            for slot in restorableOnScreenSlots() { policy.touch(slot) }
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

    private func stepForegroundRestore(budget: Int) {
        guard !inBackground else { return }
        let effectiveCapacity = policy.capacity
        guard effectiveCapacity > 0 else {
            syncState()
            return
        }
        let restorable = restorableOnScreenSlots()
        let limit = min(effectiveCapacity, budget)
        for slot in restorable.suffix(limit) {
            _ = policy.touch(slot)
        }
        syncState()
        guard limit < effectiveCapacity, restorable.count > limit else { return }
        let nextBudget = budget + 1
        foregroundRestoreHandle = scheduler.scheduleNextTurn { [weak self] in
            guard let self else { return }
            self.foregroundRestoreHandle = nil
            self.stepForegroundRestore(budget: nextBudget)
        }
    }

    private func isSeen(_ slotID: String) -> Bool { visibleHolders[slotID]?.isEmpty == false }

    /// Moves the slots that are seen behind the others, each group in its order. The pool lets go of the first ones.
    private func keepSeenSlotsLongest() {
        for slot in policy.lruOrder.filter(isSeen) { policy.touch(slot) }
    }

    /// The ones that are seen come last, which is where a small pool takes them from.
    private func restorableOnScreenSlots() -> [String] {
        let restorable = onScreen.filter { slotID in
            guard let slotHolders = holders[slotID], !slotHolders.isEmpty else { return true }
            let hidden = hiddenHolders[slotID] ?? []
            return slotHolders.contains { !hidden.contains($0) }
        }
        return restorable.filter { !isSeen($0) } + restorable.filter(isSeen)
    }

    private func clearHidden(slotID: String, holder: UUID) {
        hiddenHolders[slotID]?.remove(holder)
        if hiddenHolders[slotID]?.isEmpty == true {
            hiddenHolders[slotID] = nil
        }
    }

    private func cancelVisibilityRestore(slotID: String, holder: UUID) {
        let key = HolderKey(slotID: slotID, holder: holder)
        visibilityRestoreHandles.removeValue(forKey: key)?.cancel()
    }

    private func cancelVisibilityRestores(for slotID: String) {
        let keys = visibilityRestoreHandles.keys.filter { $0.slotID == slotID }
        for key in keys {
            visibilityRestoreHandles.removeValue(forKey: key)?.cancel()
        }
    }

    private func cancelAllVisibilityRestores() {
        for handle in visibilityRestoreHandles.values {
            handle.cancel()
        }
        visibilityRestoreHandles.removeAll()
    }

    private func cancelForegroundRestore() {
        foregroundRestoreHandle?.cancel()
        foregroundRestoreHandle = nil
    }

    private func syncState() {
        poolState = policy.state
        activeSlotIDs = Set(policy.lruOrder)
    }
}

