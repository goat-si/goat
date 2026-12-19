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

/// Main-actor observable coordinator wrapping `GoatWebViewLRUPolicy<String>` (`normal: 2 / memoryWarning: 1 / background: 0`)
/// and per-slot cached height retention so evicted WebViews preserve layout stability.
@MainActor
public final class LiveHtmlWebViewPoolCoordinator: ObservableObject {
    public static let shared = LiveHtmlWebViewPoolCoordinator()

    @Published public private(set) var activeSlotIDs: Set<String> = []
    @Published public private(set) var poolState: GoatWebViewPoolState = .normal

    private var policy: GoatWebViewLRUPolicy<String>
    private var cachedHeights: [String: CGFloat] = [:]
    private let maxCachedHeights = 256
    /// Slots whose views are on screen, oldest first; they come back when the app returns (RN restores visible slots after
    /// the background, `widgetWebViewLru.ts:393-404`).
    private var onScreen: [String] = []

    public init(state: GoatWebViewPoolState = .normal) {
        self.policy = GoatWebViewLRUPolicy<String>(state: state)
        self.poolState = state
    }

    @discardableResult
    public func acquire(slotID: String) -> Bool {
        onScreen.removeAll { $0 == slotID }
        onScreen.append(slotID)
        _ = policy.touch(slotID)
        syncState()
        return activeSlotIDs.contains(slotID)
    }

    /// The slot's view has gone (RN `unregisterSlot`); it frees its place and does not come back on its own.
    public func release(slotID: String) {
        onScreen.removeAll { $0 == slotID }
        policy.remove(slotID)
        syncState()
    }

    public func isActive(slotID: String) -> Bool {
        activeSlotIDs.contains(slotID)
    }

    @discardableResult
    public func transition(to newState: GoatWebViewPoolState) -> [String] {
        let grew = newState.capacity > policy.capacity
        let evicted = policy.transition(to: newState)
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

