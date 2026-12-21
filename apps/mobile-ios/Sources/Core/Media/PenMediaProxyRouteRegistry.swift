import Foundation

/// Bounded per-client tracker for registered Rust `PenHttpMedia` loopback proxy routes
/// (matches Rust `MAX_PROXY_ROUTES = 64`), handling explicit unregistration, key-rotation cleanup,
/// environment-purge generation fencing, and deallocated-client sweeps without fighting Rust's
/// access-time LRU eviction of actively playing `AVPlayer` streams.
final class PenMediaProxyRouteRegistry: @unchecked Sendable {
    static let shared = PenMediaProxyRouteRegistry()
    static let maxRoutesPerClient = 64

    private struct RouteKey: Hashable {
        let environmentID: String
        let requestPath: String
    }

    private struct TrackedRoute {
        let key: RouteKey
        let url: URL
        var lastUsedTick: UInt64
    }

    private struct ClientBucket {
        weak var client: LiveGoatCoreClient?
        weak var bridge: (any PenMediaProxyBridgeProtocol)?
        var routesByKey: [RouteKey: TrackedRoute] = [:]
        var envPurgeGeneration: [String: UInt64] = [:]
    }

    private let lock = NSLock()
    private var tick: UInt64 = 0
    private var buckets: [ObjectIdentifier: ClientBucket] = [:]

    func currentEnvironmentGeneration(client: LiveGoatCoreClient, environmentID: String) -> UInt64 {
        let clientID = ObjectIdentifier(client)
        return lock.withLock { buckets[clientID]?.envPurgeGeneration[environmentID] ?? 0 }
    }

    /// Records a newly registered route if `environmentID` was not purged while registration was in flight.
    /// Returns `false` when fenced by a concurrent purge (caller must immediately unregister `url`).
    func record(
        client: LiveGoatCoreClient,
        bridge: any PenMediaProxyBridgeProtocol,
        environmentID: String,
        requestPath: String,
        url: URL,
        expectedEnvGeneration: UInt64
    ) -> Bool {
        let clientID = ObjectIdentifier(client)
        let key = RouteKey(environmentID: environmentID, requestPath: requestPath)
        let (accepted, toUnregister): (Bool, [(any PenMediaProxyBridgeProtocol, URL)]) = lock.withLock {
            var stale = sweepDeadClientsLocked()
            var bucket = buckets[clientID] ?? ClientBucket(client: client, bridge: bridge)
            bucket.client = client
            bucket.bridge = bridge

            guard (bucket.envPurgeGeneration[environmentID] ?? 0) == expectedEnvGeneration else {
                buckets[clientID] = bucket
                return (false, stale)
            }

            tick &+= 1
            let replacedURL = bucket.routesByKey[key]?.url
            bucket.routesByKey[key] = TrackedRoute(key: key, url: url, lastUsedTick: tick)

            // Cap metadata map size without calling `unregisterMediaProxyRoute`: Rust `MediaProxy`
            // owns true access-time LRU eviction on HTTP Range traffic so active playback is never killed.
            while bucket.routesByKey.count > Self.maxRoutesPerClient {
                guard let oldest = bucket.routesByKey.values.min(by: { $0.lastUsedTick < $1.lastUsedTick }) else {
                    break
                }
                bucket.routesByKey.removeValue(forKey: oldest.key)
            }
            buckets[clientID] = bucket

            if let replacedURL, replacedURL != url, !isURLReferencedLocked(replacedURL, onBridge: bridge) {
                stale.append((bridge, replacedURL))
            }
            return (true, stale)
        }
        Self.dispatchUnregisters(toUnregister)
        return accepted
    }

    func unregister(client: LiveGoatCoreClient, routeURL: URL, bridge: (any PenMediaProxyBridgeProtocol)?) {
        let clientID = ObjectIdentifier(client)
        let toUnregister: [(any PenMediaProxyBridgeProtocol, URL)] = lock.withLock {
            var stale = sweepDeadClientsLocked()
            var resolvedBridge = bridge
            if var bucket = buckets[clientID] {
                resolvedBridge = resolvedBridge ?? bucket.bridge
                for key in bucket.routesByKey.compactMap({ $0.value.url == routeURL ? $0.key : nil }) {
                    bucket.routesByKey.removeValue(forKey: key)
                }
                if bucket.routesByKey.isEmpty && bucket.envPurgeGeneration.isEmpty {
                    buckets.removeValue(forKey: clientID)
                } else {
                    buckets[clientID] = bucket
                }
            }
            if let resolvedBridge, !isURLReferencedLocked(routeURL, onBridge: resolvedBridge) {
                stale.append((resolvedBridge, routeURL))
            }
            return stale
        }
        Self.dispatchUnregisters(toUnregister)
    }

    func unregisterEnvironment(
        client: LiveGoatCoreClient,
        environmentID: String,
        bridge: (any PenMediaProxyBridgeProtocol)?
    ) {
        let clientID = ObjectIdentifier(client)
        let toUnregister: [(any PenMediaProxyBridgeProtocol, URL)] = lock.withLock {
            var stale = sweepDeadClientsLocked()
            var bucket = buckets[clientID] ?? ClientBucket(client: client, bridge: bridge)
            bucket.client = client
            bucket.bridge = bridge ?? bucket.bridge
            bucket.envPurgeGeneration[environmentID, default: 0] &+= 1
            let matching = bucket.routesByKey.values
                .filter { $0.key.environmentID == environmentID }
                .sorted { $0.lastUsedTick < $1.lastUsedTick }
            for entry in matching { bucket.routesByKey.removeValue(forKey: entry.key) }
            buckets[clientID] = bucket
            if let activeBridge = bucket.bridge {
                stale.append(contentsOf: collectUnreferencedLocked(matching.map(\.url), onBridge: activeBridge))
            }
            return stale
        }
        Self.dispatchUnregisters(toUnregister)
    }

    func unregisterAll(client: LiveGoatCoreClient, bridge: (any PenMediaProxyBridgeProtocol)?) {
        let clientID = ObjectIdentifier(client)
        let toUnregister: [(any PenMediaProxyBridgeProtocol, URL)] = lock.withLock {
            var stale = sweepDeadClientsLocked()
            if let bucket = buckets.removeValue(forKey: clientID),
               let activeBridge = bridge ?? bucket.bridge {
                let ordered = bucket.routesByKey.values.sorted { $0.lastUsedTick < $1.lastUsedTick }
                stale.append(contentsOf: collectUnreferencedLocked(ordered.map(\.url), onBridge: activeBridge))
            }
            return stale
        }
        Self.dispatchUnregisters(toUnregister)
    }

    private func collectUnreferencedLocked(
        _ urls: [URL],
        onBridge bridge: any PenMediaProxyBridgeProtocol
    ) -> [(any PenMediaProxyBridgeProtocol, URL)] {
        var seen: Set<URL> = []
        var out: [(any PenMediaProxyBridgeProtocol, URL)] = []
        for url in urls where seen.insert(url).inserted && !isURLReferencedLocked(url, onBridge: bridge) {
            out.append((bridge, url))
        }
        return out
    }

    private func isURLReferencedLocked(_ url: URL, onBridge bridge: any PenMediaProxyBridgeProtocol) -> Bool {
        let targetBridgeID = ObjectIdentifier(bridge)
        return buckets.values.contains { bucket in
            guard let bucketBridge = bucket.bridge, ObjectIdentifier(bucketBridge) == targetBridgeID else {
                return false
            }
            return bucket.routesByKey.values.contains(where: { $0.url == url })
        }
    }

    private func sweepDeadClientsLocked() -> [(any PenMediaProxyBridgeProtocol, URL)] {
        let deadBuckets = buckets.compactMap { $0.value.client == nil ? $0.key : nil }
            .compactMap { buckets.removeValue(forKey: $0) }
        return deadBuckets.flatMap { bucket -> [(any PenMediaProxyBridgeProtocol, URL)] in
            guard let activeBridge = bucket.bridge else { return [] }
            return collectUnreferencedLocked(bucket.routesByKey.values.map(\.url), onBridge: activeBridge)
        }
    }

    private static func dispatchUnregisters(_ entries: [(any PenMediaProxyBridgeProtocol, URL)]) {
        for (targetBridge, targetURL) in entries {
            targetBridge.penHttpUnregisterMediaProxyRoute(routeURL: targetURL)
        }
    }
}
