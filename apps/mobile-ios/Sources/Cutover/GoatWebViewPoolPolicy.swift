import Foundation

/// Global WebView LRU pool caps aligned with `apps/mobile/modules/goat-thread-feed/ios/FeedPolicies.swift:89-108`:
/// `normal = 2`, `memoryWarning = 1`, `background = 0`.
public enum GoatWebViewPoolState: Sendable, Equatable {
    case normal
    case memoryWarning
    case background

    public var capacity: Int {
        switch self {
        case .normal:
            return 2
        case .memoryWarning:
            return 1
        case .background:
            return 0
        }
    }
}

/// Deterministic LRU eviction policy for pooled WebView instances (cap `2 / 1 / 0`).
public struct GoatWebViewLRUPolicy<Key: Hashable & Sendable>: Sendable {
    public private(set) var state: GoatWebViewPoolState
    /// Ordered from least-recently-used (`first`) to most-recently-used (`last`).
    public private(set) var lruOrder: [Key] = []

    public init(state: GoatWebViewPoolState = .normal) {
        self.state = state
    }

    public var capacity: Int {
        state.capacity
    }

    /// Marks `key` as most-recently-used and returns any keys evicted to satisfy `capacity`.
    @discardableResult
    public mutating func touch(_ key: Key) -> [Key] {
        lruOrder.removeAll { $0 == key }
        guard capacity > 0 else {
            let evicted = lruOrder + [key]
            lruOrder.removeAll()
            return evicted
        }
        lruOrder.append(key)
        return trimToCapacity()
    }

    /// Transitions lifecycle state (`normal: 2 -> memoryWarning: 1 -> background: 0`) and returns evicted keys in LRU order.
    @discardableResult
    public mutating func transition(to newState: GoatWebViewPoolState) -> [Key] {
        state = newState
        return trimToCapacity()
    }

    /// Forgets `key`: its view has gone (RN `unregisterSlot`, `widgetWebViewLru.ts`).
    public mutating func remove(_ key: Key) {
        lruOrder.removeAll { $0 == key }
    }

    private mutating func trimToCapacity() -> [Key] {
        let cap = capacity
        guard lruOrder.count > cap else { return [] }
        let overflow = lruOrder.count - cap
        let evicted = Array(lruOrder.prefix(overflow))
        lruOrder.removeFirst(overflow)
        return evicted
    }
}

/// Content-blocking rule list and frame-reveal scripts for sandboxed GOAT inline visual WebViews.
public enum GoatWebViewSecurity {
    public static let ruleListIdentifier = "si.goat.goat2.native.webview.block-network.v1"

    /// `WKContentRuleList` JSON blocking all external `http://`, `https://`, `ws://`, and `wss://` requests
    /// inside sandboxed inline visuals (`live-html`, `chart-json`, `mermaid`).
    public static let blockExternalNetworkRuleListJSON: String = """
    [
      {
        "trigger": {
          "url-filter": "^https?://.*"
        },
        "action": {
          "type": "block"
        }
      },
      {
        "trigger": {
          "url-filter": "^wss?://.*"
        },
        "action": {
          "type": "block"
        }
      }
    ]
    """

    /// Double-`requestAnimationFrame` reveal script ensuring WebView visuals paint two frames before
    /// fading in, preventing white/dark flash during thread scrolling.
    public static let doubleRAFRevealScript: String = """
    (function() {
      window.requestAnimationFrame(function() {
        window.requestAnimationFrame(function() {
          if (window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.goatVisualReady) {
            window.webkit.messageHandlers.goatVisualReady.postMessage({ ready: true });
          }
        });
      });
    })();
    """
}
