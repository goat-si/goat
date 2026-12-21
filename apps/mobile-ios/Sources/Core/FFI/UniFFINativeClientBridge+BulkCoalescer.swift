import Foundation

extension UniFFINativeClientBridge {
    static let maxCoalescedCardBatchSize = 256
    static let maxCoalescedCardBatchBytes = 1 * 1024 * 1024
    static let defaultCardCoalesceDelayNanoseconds: UInt64 = 30_000_000
    static let clientWsZstdOfferReqIDPrefix = "transport-zstd-"
    private static let maxTransportReqIDBytes = 128

    /// Matches Rust `pen_transport_ffi::codec::is_speech_route`.
    static func isSpeechWebSocketPath(_ wsPath: String) -> Bool {
        let base = wsPath.split(maxSplits: 1, omittingEmptySubsequences: false, whereSeparator: { $0 == "?" || $0 == "#" }).first ?? ""
        let raw = Array(base.utf8)
        var decoded: [UInt8] = []
        decoded.reserveCapacity(raw.count)
        var i = 0
        while i < raw.count {
            if raw[i] != 0x25 { decoded.append(raw[i]); i += 1; continue }
            guard i + 2 < raw.count, let hi = hexNibble(raw[i + 1]), let lo = hexNibble(raw[i + 2]) else { return false }
            decoded.append((hi << 4) | lo)
            i += 3
        }
        let prefix = Array("/ws/speech/".utf8)
        return decoded.count >= prefix.count && decoded.prefix(prefix.count).elementsEqual(prefix)
    }

    private static func hexNibble(_ b: UInt8) -> UInt8? {
        switch b {
        case 0x30...0x39: b - 0x30
        case 0x41...0x46: b - 0x41 + 10
        case 0x61...0x66: b - 0x61 + 10
        default: nil
        }
    }

    static func clientWsZstdOfferReqID(socketID: String, epoch: UInt64) -> String {
        let candidate = "\(clientWsZstdOfferReqIDPrefix)\(socketID)-\(epoch)"
        if candidate.utf8.count <= maxTransportReqIDBytes { return candidate }
        var h1: UInt64 = 14_695_981_039_346_656_037, h2: UInt64 = 0x9e37_79b9_7f4a_7c15
        for b in "\(socketID)\u{0000}\(epoch)".utf8 {
            h1 = (h1 ^ UInt64(b)) &* 1_099_511_628_211
            h2 = (h2 &+ UInt64(b)) &* 0xbf58_476d_1ce4_e5b9
            h2 ^= h2 >> 30
        }
        return "\(clientWsZstdOfferReqIDPrefix)\(String(format: "%016llx%016llx", h1, h2))-\(epoch)"
    }

    @discardableResult
    static func negotiateClientWsZstdOnOpen(
        socketID: String,
        epoch: UInt64,
        wsPath: String,
        offer: (_ socketID: String, _ reqID: String, _ includeSchemaBinary: Bool) throws -> Void
    ) -> Bool {
        guard !socketID.isEmpty, !isSpeechWebSocketPath(wsPath) else { return false }
        let reqID = clientWsZstdOfferReqID(socketID: socketID, epoch: epoch)
        do { try offer(socketID, reqID, false); return true }
        catch { GoatCoreLog.warning("client_ws.zstd/1 offer skipped socketId=\(socketID) reqId=\(reqID): \(error)"); return false }
    }

    static func isTransportNegotiationFrame(frameType: String?, reqID: String?) -> Bool {
        frameType == "transport_negotiated"
            || (frameType == "error" && (reqID?.hasPrefix(clientWsZstdOfferReqIDPrefix) == true || reqID?.hasPrefix("zstd-") == true))
    }

    static func formatTransportNegotiatedLog(environmentID: String, socketID: String, rawJSON: String) -> String {
        let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) ?? [:]
        let reqID = (root["reqId"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "-"
        let list: [String] = (root["granted"] as? [String]).flatMap { $0.isEmpty ? nil : $0 }
            ?? (root["modes"] as? [String]).flatMap { $0.isEmpty ? nil : $0 }
            ?? (root["capabilities"] as? [String]).flatMap { $0.isEmpty ? nil : $0 }
            ?? {
                var out: [String] = []
                if let m = (root["mode"] as? String) ?? (root["compression"] as? String), !m.isEmpty { out.append(m) }
                else if (root["zstd"] as? Bool) == true { out.append("client_ws.zstd/1") }
                if let d = (root["dictionary"] as? String) ?? (root["dictionaryId"] as? String), !d.isEmpty { out.append("dict=\(d)") }
                return out
            }()
        return "Transport negotiated env=\(environmentID) socketId=\(socketID) reqId=\(reqID) granted=\(list.isEmpty ? "none" : list.joined(separator: ","))"
    }

    enum CardChangedPayloadExtractor {
        struct Extracted: Equatable, Sendable { let subID: String?; let cardJSONSlice: String }

        static func extract(from rawJSON: String) -> Extracted? {
            var copy = rawJSON
            return copy.withUTF8 { bytes in
                let count = bytes.count
                var i = 0
                while i < count && isWS(bytes[i]) { i += 1 }
                guard i < count, bytes[i] == 0x7B else { return nil }
                i += 1
                var sawType = false, subID: String? = nil, cardRange: Range<Int>? = nil
                while i < count {
                    while i < count && (isWS(bytes[i]) || bytes[i] == 0x2C) { i += 1 }
                    guard i < count else { return nil }
                    if bytes[i] == 0x7D {
                        i += 1
                        while i < count && isWS(bytes[i]) { i += 1 }
                        guard i == count, sawType, let cardRange else { return nil }
                        return Extracted(subID: subID, cardJSONSlice: String(decoding: bytes[cardRange], as: UTF8.self))
                    }
                    guard bytes[i] == 0x22, let (key, afterKey) = InboundFrameLaneClassifier.readSimpleString(bytes, from: i) else { return nil }
                    i = afterKey
                    while i < count && isWS(bytes[i]) { i += 1 }
                    guard i < count, bytes[i] == 0x3A else { return nil }
                    i += 1
                    while i < count && isWS(bytes[i]) { i += 1 }
                    guard i < count else { return nil }
                    switch key {
                    case "type":
                        guard bytes[i] == 0x22, let (v, next) = InboundFrameLaneClassifier.readSimpleString(bytes, from: i), v == "card_changed" else { return nil }
                        sawType = true; i = next
                    case "subId":
                        guard bytes[i] == 0x22, let (v, next) = InboundFrameLaneClassifier.readSimpleString(bytes, from: i) else { return nil }
                        subID = v; i = next
                    case "card":
                        guard bytes[i] == 0x7B, let next = InboundFrameLaneClassifier.skipJSONValue(bytes, from: i) else { return nil }
                        cardRange = i..<next; i = next
                    default: return nil
                    }
                }
                return nil
            }
        }

        static func buildCoalescedCardsChangedJSON(subID: String?, cardSlices: [String]) -> String {
            var out = String()
            out.reserveCapacity(32 + (subID?.utf8.count ?? 0) + cardSlices.reduce(0) { $0 + $1.utf8.count + 1 })
            out.append(#"{"type":"cards_changed""#)
            if let subID {
                out.append(#","subId":""#)
                for scalar in subID.unicodeScalars {
                    switch scalar.value {
                    case 0x22: out.append("\\\"")
                    case 0x5C: out.append("\\\\")
                    case 0x08: out.append("\\b")
                    case 0x0C: out.append("\\f")
                    case 0x0A: out.append("\\n")
                    case 0x0D: out.append("\\r")
                    case 0x09: out.append("\\t")
                    case 0x00...0x1F: out.append(String(format: "\\u%04x", scalar.value))
                    default: out.unicodeScalars.append(scalar)
                    }
                }
                out.append("\"")
            }
            out.append(#","cards":["#)
            for (idx, slice) in cardSlices.enumerated() {
                if idx > 0 { out.append(",") }
                out.append(slice)
            }
            out.append("]}")
            return out
        }

        private static func isWS(_ b: UInt8) -> Bool { b == 0x20 || b == 0x09 || b == 0x0A || b == 0x0D }
    }

    struct HeadIndexDeque<Element> {
        private var storage: [Element?] = []
        private var head = 0
        var isEmpty: Bool { head >= storage.count }
        var count: Int { storage.count - head }
        var first: Element? { head < storage.count ? storage[head] : nil }
        mutating func append(_ element: Element) { storage.append(element) }
        mutating func append<S: Sequence>(contentsOf elements: S) where S.Element == Element { elements.forEach { storage.append($0) } }
        mutating func popFirst() -> Element? {
            guard head < storage.count else { return nil }
            let element = storage[head]; storage[head] = nil; head += 1
            if head >= storage.count { storage.removeAll(keepingCapacity: true); head = 0 }
            else if head >= 256 && head * 2 >= storage.count { storage.removeFirst(head); head = 0 }
            return element
        }
    }

    final class BulkPriorityCoalescingQueue: @unchecked Sendable {
        static let botPriorityFrameTypes: Set<String> = [
            "bot_changed", "bot_removed", "bot_upsert", "bot_delete",
            "bot_profiles", "bot_work_changed", "proactive_changed",
        ]

        struct Delivery: Sendable {
            let environmentID: String, socketID: String, attachmentEpoch: UInt64
            let rawJSON: String, preParsed: PreParsedJSONObject?, coalescedCardCount: Int
        }

        typealias StalePredicate = @Sendable (_ environmentID: String, _ socketID: String, _ attachmentEpoch: UInt64) -> Bool
        typealias DeliveryHandler = @Sendable (_ delivery: Delivery) -> Void

        private struct Entry {
            let environmentID: String, socketID: String, attachmentEpoch: UInt64
            let frameType: String, rawJSON: String, resetSeq: UInt64?
            let isStale: StalePredicate, deliver: DeliveryHandler
        }

        private let queue: DispatchQueue
        private let maxBatchSize: Int, maxBatchBytes: Int, cardCoalesceDelayNanoseconds: UInt64
        private let lock = NSLock()
        private var botFastQueue = HeadIndexDeque<Entry>(), standardBulkQueue = HeadIndexDeque<Entry>()
        private var enqueuedResetSeqByEnv: [String: UInt64] = [:], processedResetSeqByEnv: [String: UInt64] = [:]
        private var gatedBotQueuesByEnv: [String: [UInt64: [Entry]]] = [:]
        private var isDrainScheduled = false, pendingCardCount = 0, pendingCardBytes = 0
        private var pendingCoalesceWorkItem: DispatchWorkItem?, pendingCoalesceGeneration: UInt64 = 0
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
            environmentID: String, socketID: String, attachmentEpoch: UInt64,
            frameType: String, rawJSON: String,
            isStale: @escaping StalePredicate, deliver: @escaping DeliveryHandler
        ) {
            var cancelledTimer: DispatchWorkItem?
            lock.withLock {
                let isCard = frameType == "card_changed"
                if frameType == "cards_reset" {
                    let seq = (enqueuedResetSeqByEnv[environmentID] ?? 0) &+ 1
                    enqueuedResetSeqByEnv[environmentID] = seq
                    standardBulkQueue.append(Entry(environmentID: environmentID, socketID: socketID, attachmentEpoch: attachmentEpoch, frameType: frameType, rawJSON: rawJSON, resetSeq: seq, isStale: isStale, deliver: deliver))
                } else if Self.botPriorityFrameTypes.contains(frameType) {
                    let entry = Entry(environmentID: environmentID, socketID: socketID, attachmentEpoch: attachmentEpoch, frameType: frameType, rawJSON: rawJSON, resetSeq: nil, isStale: isStale, deliver: deliver)
                    let enq = enqueuedResetSeqByEnv[environmentID] ?? 0
                    if (processedResetSeqByEnv[environmentID] ?? 0) == enq { botFastQueue.append(entry) }
                    else { gatedBotQueuesByEnv[environmentID, default: [:]][enq, default: []].append(entry) }
                } else {
                    standardBulkQueue.append(Entry(environmentID: environmentID, socketID: socketID, attachmentEpoch: attachmentEpoch, frameType: frameType, rawJSON: rawJSON, resetSeq: nil, isStale: isStale, deliver: deliver))
                    if isCard { pendingCardCount += 1; pendingCardBytes += rawJSON.utf8.count }
                }
                guard !isDrainScheduled else { return }
                let deferCard = isCard && cardCoalesceDelayNanoseconds > 0 && maxBatchSize > 1
                    && botFastQueue.isEmpty && pendingCardCount < maxBatchSize && pendingCardBytes < maxBatchBytes
                    && standardBulkQueue.count == pendingCardCount
                if deferCard {
                    if pendingCoalesceWorkItem == nil { scheduleCoalesceTimerLocked() }
                } else {
                    cancelledTimer = cancelCoalesceTimerLocked()
                    isDrainScheduled = true
                    queue.async { [weak self] in self?.drainLoop(triggeredByCoalesceTimer: false) }
                }
            }
            cancelledTimer?.cancel()
        }

        func waitUntilIdle() async {
            await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
                let idle = lock.withLock { () -> Bool in
                    if !isDrainScheduled && pendingCoalesceWorkItem == nil && standardBulkQueue.isEmpty && botFastQueue.isEmpty { return true }
                    idleWaiters.append(cont); return false
                }
                if idle { cont.resume() }
            }
        }

        private func scheduleCoalesceTimerLocked() {
            pendingCoalesceGeneration &+= 1
            let token = pendingCoalesceGeneration
            let item = DispatchWorkItem { [weak self] in
                guard let self else { return }
                let run = self.lock.withLock { () -> Bool in
                    guard self.pendingCoalesceGeneration == token, self.pendingCoalesceWorkItem != nil else { return false }
                    self.pendingCoalesceWorkItem = nil
                    guard !self.isDrainScheduled else { return false }
                    self.isDrainScheduled = true; return true
                }
                if run { self.drainLoop(triggeredByCoalesceTimer: true) }
            }
            pendingCoalesceWorkItem = item
            queue.asyncAfter(deadline: .now() + .nanoseconds(Int(min(cardCoalesceDelayNanoseconds, UInt64(Int.max)))), execute: item)
        }

        private func cancelCoalesceTimerLocked() -> DispatchWorkItem? {
            let prev = pendingCoalesceWorkItem; pendingCoalesceWorkItem = nil; pendingCoalesceGeneration &+= 1; return prev
        }

        private enum PoppedWork {
            case single(Entry), cardBatch(first: Entry, subID: String?, cardSlices: [String])
            case empty([CheckedContinuation<Void, Never>]), deferred
        }

        private func drainLoop(triggeredByCoalesceTimer: Bool) {
            var allowTrailingFlush = triggeredByCoalesceTimer
            while true {
                let work = popNextWork(allowSingleCardFlush: allowTrailingFlush)
                allowTrailingFlush = false
                switch work {
                case .empty(let waiters): waiters.forEach { $0.resume() }; return
                case .deferred: return
                case .single(let e):
                    autoreleasepool {
                        if !e.isStale(e.environmentID, e.socketID, e.attachmentEpoch) {
                            let parsed = LiveGoatCoreClientProjections.parseJSONObject(e.rawJSON)
                            e.deliver(Delivery(environmentID: e.environmentID, socketID: e.socketID, attachmentEpoch: e.attachmentEpoch, rawJSON: e.rawJSON, preParsed: parsed.map(PreParsedJSONObject.init), coalescedCardCount: e.frameType == "card_changed" ? 1 : 0))
                        }
                        if let resetSeq = e.resetSeq { promoteGatedBots(forEnvironment: e.environmentID, completedResetSeq: resetSeq) }
                    }
                case .cardBatch(let first, let subID, let slices):
                    autoreleasepool {
                        guard !first.isStale(first.environmentID, first.socketID, first.attachmentEpoch) else { return }
                        let json = CardChangedPayloadExtractor.buildCoalescedCardsChangedJSON(subID: subID, cardSlices: slices)
                        let parsed = LiveGoatCoreClientProjections.parseJSONObject(json)
                        first.deliver(Delivery(environmentID: first.environmentID, socketID: first.socketID, attachmentEpoch: first.attachmentEpoch, rawJSON: json, preParsed: parsed.map(PreParsedJSONObject.init), coalescedCardCount: slices.count))
                    }
                }
            }
        }

        private func promoteGatedBots(forEnvironment envID: String, completedResetSeq: UInt64) {
            lock.withLock {
                processedResetSeqByEnv[envID] = completedResetSeq
                guard var bySeq = gatedBotQueuesByEnv.removeValue(forKey: envID) else { return }
                if let ready = bySeq.removeValue(forKey: completedResetSeq) { botFastQueue.append(contentsOf: ready) }
                if !bySeq.isEmpty { gatedBotQueuesByEnv[envID] = bySeq }
            }
        }

        private func popNextWork(allowSingleCardFlush: Bool) -> PoppedWork {
            lock.withLock {
                if let bot = botFastQueue.popFirst() { return .single(bot) }
                guard let peekFirst = standardBulkQueue.first else {
                    isDrainScheduled = false
                    let waiters = pendingCoalesceWorkItem == nil ? idleWaiters : []
                    if !waiters.isEmpty { idleWaiters.removeAll() }
                    return .empty(waiters)
                }
                if peekFirst.frameType == "card_changed", !allowSingleCardFlush, cardCoalesceDelayNanoseconds > 0,
                   maxBatchSize > 1, standardBulkQueue.count == 1, pendingCardCount == 1, pendingCardBytes < maxBatchBytes {
                    isDrainScheduled = false
                    if pendingCoalesceWorkItem == nil { scheduleCoalesceTimerLocked() }
                    return .deferred
                }
                guard let first = standardBulkQueue.popFirst() else { isDrainScheduled = false; return .empty([]) }
                if first.frameType == "card_changed" {
                    pendingCardCount = max(0, pendingCardCount - 1)
                    pendingCardBytes = max(0, pendingCardBytes - first.rawJSON.utf8.count)
                }
                guard first.frameType == "card_changed", maxBatchSize > 1,
                      let next = standardBulkQueue.first, next.frameType == "card_changed",
                      next.environmentID == first.environmentID, next.socketID == first.socketID,
                      next.attachmentEpoch == first.attachmentEpoch,
                      let firstEx = CardChangedPayloadExtractor.extract(from: first.rawJSON) else { return .single(first) }
                var slices = [firstEx.cardJSONSlice]
                var bytes = firstEx.cardJSONSlice.utf8.count + (firstEx.subID?.utf8.count ?? 0) + 48
                while slices.count < maxBatchSize, let p = standardBulkQueue.first,
                      p.frameType == "card_changed", p.environmentID == first.environmentID,
                      p.socketID == first.socketID, p.attachmentEpoch == first.attachmentEpoch,
                      let ex = CardChangedPayloadExtractor.extract(from: p.rawJSON), ex.subID == firstEx.subID {
                    let add = ex.cardJSONSlice.utf8.count + 1
                    if bytes + add > maxBatchBytes { break }
                    _ = standardBulkQueue.popFirst()
                    pendingCardCount = max(0, pendingCardCount - 1)
                    pendingCardBytes = max(0, pendingCardBytes - p.rawJSON.utf8.count)
                    slices.append(ex.cardJSONSlice)
                    bytes += add
                }
                return slices.count == 1 ? .single(first) : .cardBatch(first: first, subID: firstEx.subID, cardSlices: slices)
            }
        }
    }
}
