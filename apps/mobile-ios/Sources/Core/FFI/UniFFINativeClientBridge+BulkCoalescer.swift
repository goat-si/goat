import Foundation

extension UniFFINativeClientBridge {
    /// Maximum number of consecutive `card_changed` frames coalesced into a single `cards_changed`
    /// batch before crossing Rust FFI (`handle.ingestRawFrame`) and Swift projection (`notifyInboundFrame`).
    static let maxCoalescedCardBatchSize = 256
    /// Cumulative UTF-8 byte cap per coalesced `cards_changed` batch (well under Rust's 8 MiB
    /// `MAX_RPC_FRAME_BYTES`), preventing `PayloadTooLarge` rejections on bursts of huge cards.
    static let maxCoalescedCardBatchBytes = 1 * 1024 * 1024
    /// Timed batch-accumulation window for live async `card_changed` frames so real Tokio arrivals
    /// coalesce into multi-card `cards_changed` SQLite transactions instead of 9,622 batch-of-1 writes.
    static let defaultCardCoalesceDelayNanoseconds: UInt64 = 30_000_000
    static let clientWsZstdOfferReqIDPrefix = "transport-zstd-"
    private static let maxTransportReqIDBytes = 128

    /// Matches Rust `pen_transport_ffi::codec::is_speech_route`: strips `?`/`#`, percent-decodes
    /// path octets, and returns `true` iff the decoded path starts with `"/ws/speech/"`.
    static func isSpeechWebSocketPath(_ wsPath: String) -> Bool {
        let basePath = wsPath.split(maxSplits: 1, omittingEmptySubsequences: false, whereSeparator: { $0 == "?" || $0 == "#" }).first ?? ""
        var decoded: [UInt8] = []
        let rawBytes = Array(basePath.utf8)
        decoded.reserveCapacity(rawBytes.count)
        var idx = 0
        while idx < rawBytes.count {
            let b = rawBytes[idx]
            if b != 0x25 { // '%'
                decoded.append(b)
                idx += 1
                continue
            }
            guard idx + 2 < rawBytes.count,
                  let hi = hexNibble(rawBytes[idx + 1]),
                  let lo = hexNibble(rawBytes[idx + 2]) else {
                return false
            }
            decoded.append((hi << 4) | lo)
            idx += 3
        }
        let speechPrefix: [UInt8] = Array("/ws/speech/".utf8)
        guard decoded.count >= speechPrefix.count else { return false }
        return decoded.prefix(speechPrefix.count).elementsEqual(speechPrefix)
    }

    private static func hexNibble(_ byte: UInt8) -> UInt8? {
        switch byte {
        case 0x30...0x39: return byte - 0x30 // '0'...'9'
        case 0x41...0x46: return byte - 0x41 + 10 // 'A'...'F'
        case 0x61...0x66: return byte - 0x61 + 10 // 'a'...'f'
        default: return nil
        }
    }

    /// Deterministic `transport-zstd-*` request ID strictly bounded to `<= 128` UTF-8 bytes
    /// (matching Rust host `transport_negotiation.rs:94`).
    static func clientWsZstdOfferReqID(socketID: String, epoch: UInt64) -> String {
        let candidate = "\(clientWsZstdOfferReqIDPrefix)\(socketID)-\(epoch)"
        if candidate.utf8.count <= maxTransportReqIDBytes {
            return candidate
        }
        let digest = sha256HexPrefixForTransport("\(socketID)\u{0000}\(epoch)", bytes: 16)
        return "\(clientWsZstdOfferReqIDPrefix)\(digest)-\(epoch)"
    }

    private static func sha256HexPrefixForTransport(_ text: String, bytes: Int) -> String {
        var hash: UInt64 = 14_695_981_039_346_656_037
        var hash2: UInt64 = 0x9e37_79b9_7f4a_7c15
        for b in text.utf8 {
            hash ^= UInt64(b)
            hash &*= 1_099_511_628_211
            hash2 = (hash2 &+ UInt64(b)) &* 0xbf58_476d_1ce4_e5b9
            hash2 ^= hash2 >> 30
        }
        let combined = String(format: "%016llx%016llx", hash, hash2)
        return String(combined.prefix(max(2, bytes * 2)))
    }

    /// Offers `client_ws.zstd/1` (+ pinned dictionary, without SchemaBinary so outbound `sendText`
    /// remains untouched) on non-speech machine sockets immediately on `onOpen`. Any transport error
    /// is logged and swallowed so the socket continues seamlessly on uncompressed JSON.
    @discardableResult
    static func negotiateClientWsZstdOnOpen(
        socketID: String,
        epoch: UInt64,
        wsPath: String,
        offer: (_ socketID: String, _ reqID: String, _ includeSchemaBinary: Bool) throws -> Void
    ) -> Bool {
        guard !socketID.isEmpty, !isSpeechWebSocketPath(wsPath) else { return false }
        let reqID = clientWsZstdOfferReqID(socketID: socketID, epoch: epoch)
        do {
            try offer(socketID, reqID, false)
            return true
        } catch {
            GoatCoreLog.warning("client_ws.zstd/1 offer skipped socketId=\(socketID) reqId=\(reqID): \(error)")
            return false
        }
    }

    /// True for transport-layer negotiation replies (`transport_negotiated` or `error` matching our
    /// `transport-zstd-*` offer) that Rust `PenTransportManager` already observed synchronously and
    /// that must never be forwarded into RPC error tracking or host frame ingestion.
    static func isTransportNegotiationFrame(frameType: String?, reqID: String?) -> Bool {
        if frameType == "transport_negotiated" {
            return true
        }
        if frameType == "error", let reqID, reqID.hasPrefix(clientWsZstdOfferReqIDPrefix) {
            return true
        }
        return false
    }

    /// Formats a secret-free diagnostic log line for `transport_negotiated` so live QA can verify
    /// whether `client_ws.zstd/1` (and optional dictionary) was granted by the host.
    static func formatTransportNegotiatedLog(
        environmentID: String,
        socketID: String,
        rawJSON: String
    ) -> String {
        let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) ?? [:]
        let reqID = (root["reqId"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "-"
        let grantedList: [String] = {
            if let list = root["granted"] as? [String], !list.isEmpty { return list }
            if let list = root["modes"] as? [String], !list.isEmpty { return list }
            if let list = root["capabilities"] as? [String], !list.isEmpty { return list }
            var out: [String] = []
            if let mode = (root["mode"] as? String) ?? (root["compression"] as? String), !mode.isEmpty {
                out.append(mode)
            } else if (root["zstd"] as? Bool) == true {
                out.append("client_ws.zstd/1")
            }
            if let dict = (root["dictionary"] as? String) ?? (root["dictionaryId"] as? String), !dict.isEmpty {
                out.append("dict=\(dict)")
            }
            return out
        }()
        let granted = grantedList.isEmpty ? "none" : grantedList.joined(separator: ",")
        return "Transport negotiated env=\(environmentID) socketId=\(socketID) reqId=\(reqID) granted=\(granted)"
    }

    /// Zero-`JSONSerialization` extractor pulling `("subId", raw "card" JSON object slice)` from a
    /// canonical `card_changed` frame whose top-level keys are strictly a subset of `{"type", "subId", "card"}`.
    /// Returns `nil` for malformed or extended frames so they pass through unmodified.
    enum CardChangedPayloadExtractor {
        struct Extracted: Equatable, Sendable {
            let subID: String?
            let cardJSONSlice: String
        }

        static func extract(from rawJSON: String) -> Extracted? {
            var copy = rawJSON
            return copy.withUTF8 { bytes -> Extracted? in
                let count = bytes.count
                var i = 0
                while i < count && isWS(bytes[i]) { i += 1 }
                guard i < count, bytes[i] == 0x7B else { return nil } // '{'
                i += 1
                var sawCardChangedType = false
                var subID: String?
                var cardRange: Range<Int>?

                while i < count {
                    while i < count && (isWS(bytes[i]) || bytes[i] == 0x2C) { i += 1 }
                    if i >= count { return nil }
                    if bytes[i] == 0x7D { // '}'
                        i += 1
                        while i < count && isWS(bytes[i]) { i += 1 }
                        guard i == count, sawCardChangedType, let cardRange else { return nil }
                        let slice = String(decoding: bytes[cardRange], as: UTF8.self)
                        return Extracted(subID: subID, cardJSONSlice: slice)
                    }
                    guard bytes[i] == 0x22,
                          let (key, afterKey) = InboundFrameLaneClassifier.readSimpleString(bytes, from: i) else {
                        return nil
                    }
                    i = afterKey
                    while i < count && isWS(bytes[i]) { i += 1 }
                    guard i < count, bytes[i] == 0x3A else { return nil } // ':'
                    i += 1
                    while i < count && isWS(bytes[i]) { i += 1 }
                    guard i < count else { return nil }

                    switch key {
                    case "type":
                        guard bytes[i] == 0x22,
                              let (val, afterVal) = InboundFrameLaneClassifier.readSimpleString(bytes, from: i),
                              val == "card_changed" else {
                            return nil
                        }
                        sawCardChangedType = true
                        i = afterVal
                    case "subId":
                        guard bytes[i] == 0x22,
                              let (val, afterVal) = InboundFrameLaneClassifier.readSimpleString(bytes, from: i) else {
                            return nil
                        }
                        subID = val
                        i = afterVal
                    case "card":
                        guard bytes[i] == 0x7B,
                              let afterObj = InboundFrameLaneClassifier.skipJSONValue(bytes, from: i) else {
                            return nil
                        }
                        cardRange = i..<afterObj
                        i = afterObj
                    default:
                        // Unexpected top-level field: do not coalesce; pass frame through untouched.
                        return nil
                    }
                }
                return nil
            }
        }

        static func buildCoalescedCardsChangedJSON(subID: String?, cardSlices: [String]) -> String {
            var estimatedBytes = 32 + (subID?.utf8.count ?? 0)
            for slice in cardSlices {
                estimatedBytes += slice.utf8.count + 1
            }
            var out = String()
            out.reserveCapacity(estimatedBytes)
            out.append(#"{"type":"cards_changed""#)
            if let subID {
                out.append(#","subId":"#)
                appendJSONStringLiteral(subID, to: &out)
            }
            out.append(#","cards":["#)
            for (idx, slice) in cardSlices.enumerated() {
                if idx > 0 { out.append(",") }
                out.append(slice)
            }
            out.append("]}")
            return out
        }

        private static func appendJSONStringLiteral(_ value: String, to out: inout String) {
            out.append("\"")
            for scalar in value.unicodeScalars {
                switch scalar.value {
                case 0x22: out.append("\\\"")
                case 0x5C: out.append("\\\\")
                case 0x08: out.append("\\b")
                case 0x0C: out.append("\\f")
                case 0x0A: out.append("\\n")
                case 0x0D: out.append("\\r")
                case 0x09: out.append("\\t")
                case 0x00...0x1F:
                    out.append(String(format: "\\u%04x", scalar.value))
                default:
                    out.unicodeScalars.append(scalar)
                }
            }
            out.append("\"")
        }

        private static func isWS(_ b: UInt8) -> Bool {
            b == 0x20 || b == 0x09 || b == 0x0A || b == 0x0D
        }
    }

    /// O(1) amortized FIFO deque avoiding Swift `Array.removeFirst()` O(N) shifts on 10k-frame bursts.
    struct HeadIndexDeque<Element> {
        private var storage: [Element?] = []
        private var head: Int = 0

        var isEmpty: Bool { head >= storage.count }
        var count: Int { storage.count - head }
        var first: Element? { head < storage.count ? storage[head] : nil }

        mutating func append(_ element: Element) {
            storage.append(element)
        }

        mutating func append<S: Sequence>(contentsOf elements: S) where S.Element == Element {
            for element in elements {
                storage.append(element)
            }
        }

        mutating func popFirst() -> Element? {
            guard head < storage.count else { return nil }
            let element = storage[head]
            storage[head] = nil
            head += 1
            if head >= storage.count {
                storage.removeAll(keepingCapacity: true)
                head = 0
            } else if head >= 256 && head * 2 >= storage.count {
                storage.removeFirst(head)
                head = 0
            }
            return element
        }
    }

    /// Priority-aware coalescing queue for bulk inbound Pen frames:
    /// - Coalesces consecutive `card_changed` frames with matching `(environmentID, socketID, attachmentEpoch, subId)`
    ///   into a single `cards_changed` batch (up to `maxCoalescedCardBatchSize` = 256) BEFORE Rust FFI & Swift projection.
    /// - Unblocks bot roster frames (`bot_changed`, `bot_removed`, `bot_upsert`, `bot_delete`, `bot_profiles`,
    ///   `bot_work_changed`, `proactive_changed`) ahead of queued `card_changed` backlogs while strictly preserving
    ///   `cards_reset` -> `bot_changed` -> `cards_caught_up` ordering via per-environment reset sequence gates.
    final class BulkPriorityCoalescingQueue: @unchecked Sendable {
        static let botPriorityFrameTypes: Set<String> = [
            "bot_changed",
            "bot_removed",
            "bot_upsert",
            "bot_delete",
            "bot_profiles",
            "bot_work_changed",
            "proactive_changed",
        ]

        struct Delivery: Sendable {
            let environmentID: String
            let socketID: String
            let attachmentEpoch: UInt64
            let rawJSON: String
            let preParsed: PreParsedJSONObject?
            let coalescedCardCount: Int
        }

        typealias StalePredicate = @Sendable (_ environmentID: String, _ socketID: String, _ attachmentEpoch: UInt64) -> Bool
        typealias DeliveryHandler = @Sendable (_ delivery: Delivery) -> Void

        private struct Entry {
            let environmentID: String
            let socketID: String
            let attachmentEpoch: UInt64
            let frameType: String
            let rawJSON: String
            let resetSeq: UInt64?
            let isStale: StalePredicate
            let deliver: DeliveryHandler
        }

        private let queue: DispatchQueue
        private let maxBatchSize: Int
        private let maxBatchBytes: Int
        private let cardCoalesceDelayNanoseconds: UInt64
        private let lock = NSLock()
        private var botFastQueue = HeadIndexDeque<Entry>()
        private var standardBulkQueue = HeadIndexDeque<Entry>()
        private var enqueuedResetSeqByEnv: [String: UInt64] = [:]
        private var processedResetSeqByEnv: [String: UInt64] = [:]
        private var gatedBotQueuesByEnv: [String: [UInt64: [Entry]]] = [:]
        private var isDrainScheduled = false
        private var pendingCardCount = 0
        private var pendingCardBytes = 0
        private var pendingCoalesceWorkItem: DispatchWorkItem?
        private var pendingCoalesceGeneration: UInt64 = 0
        private var idleWaiters: [CheckedContinuation<Void, Never>] = []

        init(
            queue: DispatchQueue,
            maxBatchSize: Int = UniFFINativeClientBridge.maxCoalescedCardBatchSize,
            maxBatchBytes: Int = UniFFINativeClientBridge.maxCoalescedCardBatchBytes,
            cardCoalesceDelayNanoseconds: UInt64 = UniFFINativeClientBridge.defaultCardCoalesceDelayNanoseconds
        ) {
            self.queue = queue
            self.maxBatchSize = max(1, maxBatchSize)
            self.maxBatchBytes = max(1, maxBatchBytes)
            self.cardCoalesceDelayNanoseconds = cardCoalesceDelayNanoseconds
        }

        func enqueue(
            environmentID: String,
            socketID: String,
            attachmentEpoch: UInt64,
            frameType: String,
            rawJSON: String,
            isStale: @escaping StalePredicate,
            deliver: @escaping DeliveryHandler
        ) {
            // Schedule `queue.async` / `queue.asyncAfter` INSIDE `lock` so `waitUntilIdle()` can
            // never observe an empty window between enqueue and drain scheduling.
            var cancelledTimer: DispatchWorkItem?
            lock.withLock {
                let isCardChanged = (frameType == "card_changed")
                if frameType == "cards_reset" {
                    let nextSeq = (enqueuedResetSeqByEnv[environmentID] ?? 0) &+ 1
                    enqueuedResetSeqByEnv[environmentID] = nextSeq
                    standardBulkQueue.append(Entry(
                        environmentID: environmentID,
                        socketID: socketID,
                        attachmentEpoch: attachmentEpoch,
                        frameType: frameType,
                        rawJSON: rawJSON,
                        resetSeq: nextSeq,
                        isStale: isStale,
                        deliver: deliver
                    ))
                } else if Self.botPriorityFrameTypes.contains(frameType) {
                    let entry = Entry(
                        environmentID: environmentID,
                        socketID: socketID,
                        attachmentEpoch: attachmentEpoch,
                        frameType: frameType,
                        rawJSON: rawJSON,
                        resetSeq: nil,
                        isStale: isStale,
                        deliver: deliver
                    )
                    let enqueued = enqueuedResetSeqByEnv[environmentID] ?? 0
                    let processed = processedResetSeqByEnv[environmentID] ?? 0
                    if processed == enqueued {
                        botFastQueue.append(entry)
                    } else {
                        gatedBotQueuesByEnv[environmentID, default: [:]][enqueued, default: []].append(entry)
                    }
                } else {
                    standardBulkQueue.append(Entry(
                        environmentID: environmentID,
                        socketID: socketID,
                        attachmentEpoch: attachmentEpoch,
                        frameType: frameType,
                        rawJSON: rawJSON,
                        resetSeq: nil,
                        isStale: isStale,
                        deliver: deliver
                    ))
                    if isCardChanged {
                        pendingCardCount += 1
                        pendingCardBytes += rawJSON.utf8.count
                    }
                }

                guard !isDrainScheduled else { return }

                let shouldDeferCardBatch = isCardChanged
                    && cardCoalesceDelayNanoseconds > 0
                    && maxBatchSize > 1
                    && botFastQueue.isEmpty
                    && pendingCardCount < maxBatchSize
                    && pendingCardBytes < maxBatchBytes
                    && standardBulkQueue.count == pendingCardCount

                if shouldDeferCardBatch {
                    if pendingCoalesceWorkItem == nil {
                        scheduleCoalesceTimerLocked()
                    }
                } else {
                    cancelledTimer = cancelCoalesceTimerLocked()
                    isDrainScheduled = true
                    queue.async { [weak self] in
                        self?.drainLoop(triggeredByCoalesceTimer: false)
                    }
                }
            }
            cancelledTimer?.cancel()
        }

        func waitUntilIdle() async {
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                let alreadyIdle = lock.withLock { () -> Bool in
                    if !isDrainScheduled && pendingCoalesceWorkItem == nil && standardBulkQueue.isEmpty && botFastQueue.isEmpty {
                        return true
                    }
                    idleWaiters.append(continuation)
                    return false
                }
                if alreadyIdle {
                    continuation.resume()
                }
            }
        }

        private func scheduleCoalesceTimerLocked() {
            pendingCoalesceGeneration &+= 1
            let token = pendingCoalesceGeneration
            let delayNs = Int(min(cardCoalesceDelayNanoseconds, UInt64(Int.max)))
            let item = DispatchWorkItem { [weak self] in
                guard let self else { return }
                let shouldRun = self.lock.withLock { () -> Bool in
                    guard self.pendingCoalesceGeneration == token, self.pendingCoalesceWorkItem != nil else {
                        return false
                    }
                    self.pendingCoalesceWorkItem = nil
                    guard !self.isDrainScheduled else { return false }
                    self.isDrainScheduled = true
                    return true
                }
                if shouldRun {
                    self.drainLoop(triggeredByCoalesceTimer: true)
                }
            }
            pendingCoalesceWorkItem = item
            queue.asyncAfter(deadline: .now() + .nanoseconds(delayNs), execute: item)
        }

        private func cancelCoalesceTimerLocked() -> DispatchWorkItem? {
            let prev = pendingCoalesceWorkItem
            pendingCoalesceWorkItem = nil
            pendingCoalesceGeneration &+= 1
            return prev
        }

        private enum PoppedWork {
            case single(Entry)
            case cardBatch(first: Entry, subID: String?, cardSlices: [String])
            case empty([CheckedContinuation<Void, Never>])
            case deferred
        }

        private func drainLoop(triggeredByCoalesceTimer: Bool) {
            var allowTrailingSingleCardFlush = triggeredByCoalesceTimer
            while true {
                let work = popNextWork(allowSingleCardFlush: allowTrailingSingleCardFlush)
                allowTrailingSingleCardFlush = false
                switch work {
                case .empty(let waiters):
                    for waiter in waiters { waiter.resume() }
                    return
                case .deferred:
                    return
                case .single(let entry):
                    autoreleasepool {
                        let stale = entry.isStale(entry.environmentID, entry.socketID, entry.attachmentEpoch)
                        if !stale {
                            let parsed = LiveGoatCoreClientProjections.parseJSONObject(entry.rawJSON)
                            entry.deliver(Delivery(
                                environmentID: entry.environmentID,
                                socketID: entry.socketID,
                                attachmentEpoch: entry.attachmentEpoch,
                                rawJSON: entry.rawJSON,
                                preParsed: parsed.map(PreParsedJSONObject.init),
                                coalescedCardCount: entry.frameType == "card_changed" ? 1 : 0
                            ))
                        }
                        if let resetSeq = entry.resetSeq {
                            promoteGatedBots(forEnvironment: entry.environmentID, completedResetSeq: resetSeq)
                        }
                    }
                case .cardBatch(let first, let subID, let cardSlices):
                    autoreleasepool {
                        guard !first.isStale(first.environmentID, first.socketID, first.attachmentEpoch) else {
                            return
                        }
                        let batchJSON = CardChangedPayloadExtractor.buildCoalescedCardsChangedJSON(
                            subID: subID,
                            cardSlices: cardSlices
                        )
                        let parsed = LiveGoatCoreClientProjections.parseJSONObject(batchJSON)
                        first.deliver(Delivery(
                            environmentID: first.environmentID,
                            socketID: first.socketID,
                            attachmentEpoch: first.attachmentEpoch,
                            rawJSON: batchJSON,
                            preParsed: parsed.map(PreParsedJSONObject.init),
                            coalescedCardCount: cardSlices.count
                        ))
                    }
                }
            }
        }

        private func promoteGatedBots(forEnvironment environmentID: String, completedResetSeq: UInt64) {
            lock.withLock {
                processedResetSeqByEnv[environmentID] = completedResetSeq
                if var bySeq = gatedBotQueuesByEnv.removeValue(forKey: environmentID) {
                    if let ready = bySeq.removeValue(forKey: completedResetSeq) {
                        botFastQueue.append(contentsOf: ready)
                    }
                    if !bySeq.isEmpty {
                        gatedBotQueuesByEnv[environmentID] = bySeq
                    }
                }
            }
        }

        private func popNextWork(allowSingleCardFlush: Bool) -> PoppedWork {
            lock.withLock {
                if let botEntry = botFastQueue.popFirst() {
                    return .single(botEntry)
                }
                guard let peekFirst = standardBulkQueue.first else {
                    isDrainScheduled = false
                    let waiters = (pendingCoalesceWorkItem == nil) ? idleWaiters : []
                    if !waiters.isEmpty { idleWaiters.removeAll() }
                    return .empty(waiters)
                }
                if peekFirst.frameType == "card_changed",
                   !allowSingleCardFlush,
                   cardCoalesceDelayNanoseconds > 0,
                   maxBatchSize > 1,
                   standardBulkQueue.count == 1,
                   pendingCardCount == 1,
                   pendingCardBytes < maxBatchBytes {
                    isDrainScheduled = false
                    if pendingCoalesceWorkItem == nil {
                        scheduleCoalesceTimerLocked()
                    }
                    return .deferred
                }
                guard let first = standardBulkQueue.popFirst() else {
                    isDrainScheduled = false
                    let waiters = (pendingCoalesceWorkItem == nil) ? idleWaiters : []
                    if !waiters.isEmpty { idleWaiters.removeAll() }
                    return .empty(waiters)
                }
                if first.frameType == "card_changed" {
                    pendingCardCount = max(0, pendingCardCount - 1)
                    pendingCardBytes = max(0, pendingCardBytes - first.rawJSON.utf8.count)
                }
                guard first.frameType == "card_changed",
                      maxBatchSize > 1,
                      let nextCandidate = standardBulkQueue.first,
                      nextCandidate.frameType == "card_changed",
                      nextCandidate.environmentID == first.environmentID,
                      nextCandidate.socketID == first.socketID,
                      nextCandidate.attachmentEpoch == first.attachmentEpoch,
                      let firstExtracted = CardChangedPayloadExtractor.extract(from: first.rawJSON) else {
                    return .single(first)
                }

                var slices: [String] = []
                slices.reserveCapacity(min(maxBatchSize, standardBulkQueue.count + 1))
                slices.append(firstExtracted.cardJSONSlice)
                var cumulativeBytes = firstExtracted.cardJSONSlice.utf8.count + (firstExtracted.subID?.utf8.count ?? 0) + 48

                while slices.count < maxBatchSize,
                      let peek = standardBulkQueue.first,
                      peek.frameType == "card_changed",
                      peek.environmentID == first.environmentID,
                      peek.socketID == first.socketID,
                      peek.attachmentEpoch == first.attachmentEpoch,
                      let extracted = CardChangedPayloadExtractor.extract(from: peek.rawJSON),
                      extracted.subID == firstExtracted.subID {
                    let addedBytes = extracted.cardJSONSlice.utf8.count + 1
                    if cumulativeBytes + addedBytes > maxBatchBytes {
                        break
                    }
                    _ = standardBulkQueue.popFirst()
                    pendingCardCount = max(0, pendingCardCount - 1)
                    pendingCardBytes = max(0, pendingCardBytes - peek.rawJSON.utf8.count)
                    slices.append(extracted.cardJSONSlice)
                    cumulativeBytes += addedBytes
                }

                if slices.count == 1 {
                    return .single(first)
                }
                return .cardBatch(first: first, subID: firstExtracted.subID, cardSlices: slices)
            }
        }
    }
}
