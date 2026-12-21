import Foundation

extension UniFFINativeClientBridge {
    /// Priority lane for inbound Pen WebSocket frames so latency-critical RPC responses
    /// (`read_page`, `artifact_list`, `memory_list_files`, `list_bots`, `error`), `phone_hello`,
    /// `memory_status`, and live thread stream events NEVER queue behind initial multi-host
    /// `card_changed` bursts on the 2-thread `"goat-pen-rs"` Tokio runtime.
    enum InboundFrameLane: Equatable, Sendable {
        case ping
        case transportControl
        case urgent
        case bulk
    }

    /// Zero-`JSONSerialization` depth-1 JSON top-level envelope scanner running on the Pen Tokio
    /// callback thread to route inbound JSON text into `.ping`, `.urgent`, or `.bulk` in microseconds
    /// without misreading nested `"type"`/`"reqId"` fields or truncating past 1 KiB.
    enum InboundFrameLaneClassifier {
        private static let urgentFrameTypes: Set<String> = [
            "phone_hello",
            "command_result",
            "page",
            "error",
            "memory_status",
            "thread_event",
            "thread_event_batch",
            "thread_reset",
            "thread_caught_up",
            "item_started",
            "text_append",
            "thread_status",
            "run.started",
            "item.completed",
            "run.finished",
            "outbox_ack",
            "artifact_updated",
            "artifact_changed",
            "phone_alert",
            "notification_dismissed",
            "temporary_web_session_alert",
            "thread_find_matches",
            "vcs_commits",
            "vcs_diff",
            "vcs_patch",
            "vcs_diff_file_contents",
            "checkpoint_restore",
            "checkpoint_redo",
            "card_page",
            "git_action_progress",
            "settings",
            "host_status",
            "phones",
            "terminal_output",
            "terminal_state",
            "preview_frame",
            "live_view_control_changed",
            "computer_use_state",
        ]

        /// Authoritative bulk stream frame types that NEVER carry a top-level RPC `reqId` and must
        /// stay serialized on `bulkQueue` (preserving `cards_reset` -> `card_changed` -> `bot_changed`
        /// -> `cards_caught_up` and multi-part `inbox` part-index ordering).
        private static let bulkFrameTypes: Set<String> = [
            "card_changed",
            "cards_changed",
            "cards_reset",
            "card_removed",
            "bot_changed",
            "bot_removed",
            "bot_upsert",
            "bot_delete",
            "bot_profiles",
            "bot_work_changed",
            "proactive_changed",
            "cards_caught_up",
            "inbox",
            "projects",
            "providers",
            "fleet",
            "fleet_summary",
            "fleet_delta",
        ]

        struct ClassifiedEnvelope: Equatable, Sendable {
            let lane: InboundFrameLane
            let frameType: String?
            let reqID: String?
        }

        static func classify(rawJSON: String) -> InboundFrameLane {
            classifyEnvelope(rawJSON: rawJSON).lane
        }

        static func classifyEnvelope(rawJSON: String) -> ClassifiedEnvelope {
            let envelope = scanTopLevelEnvelope(from: rawJSON)
            if UniFFINativeClientBridge.isTransportNegotiationFrame(
                frameType: envelope.type,
                reqID: envelope.reqID
            ) {
                return ClassifiedEnvelope(lane: .transportControl, frameType: envelope.type, reqID: envelope.reqID)
            }
            if let frameType = envelope.type {
                if frameType == "ping" {
                    return ClassifiedEnvelope(lane: .ping, frameType: frameType, reqID: envelope.reqID)
                }
                if urgentFrameTypes.contains(frameType) {
                    return ClassifiedEnvelope(lane: .urgent, frameType: frameType, reqID: envelope.reqID)
                }
                if bulkFrameTypes.contains(frameType) {
                    return ClassifiedEnvelope(lane: .bulk, frameType: frameType, reqID: envelope.reqID)
                }
            }
            if envelope.hasReqID {
                return ClassifiedEnvelope(lane: .urgent, frameType: envelope.type, reqID: envelope.reqID)
            }
            return ClassifiedEnvelope(lane: .bulk, frameType: envelope.type, reqID: envelope.reqID)
        }

        /// Depth-aware JSON top-level key scanner: tracks `{`/`}`/`[`/`]` nesting and string escapes
        /// across the entire frame so nested `"type"` or `"reqId"` inside card titles, excerpts, or
        /// inbox decision bodies can NEVER misclassify a frame.
        static func scanTopLevelEnvelope(from rawJSON: String) -> (type: String?, hasReqID: Bool, reqID: String?) {
            var copy = rawJSON
            return copy.withUTF8 { bytes -> (type: String?, hasReqID: Bool, reqID: String?) in
                let count = bytes.count
                var i = 0
                while i < count && isWhitespace(bytes[i]) { i += 1 }
                guard i < count, bytes[i] == 0x7B else { return (nil, false, nil) } // '{'
                i += 1
                var topLevelType: String?
                var topLevelReqID: String?

                while i < count {
                    while i < count && (isWhitespace(bytes[i]) || bytes[i] == 0x2C) { i += 1 } // whitespace / ','
                    if i >= count || bytes[i] == 0x7D { break } // '}'
                    guard bytes[i] == 0x22 else { return (topLevelType, topLevelReqID != nil, topLevelReqID) } // '"'
                    guard let (key, afterKey) = readSimpleString(bytes, from: i) else {
                        return (topLevelType, topLevelReqID != nil, topLevelReqID)
                    }
                    i = afterKey
                    while i < count && isWhitespace(bytes[i]) { i += 1 }
                    guard i < count, bytes[i] == 0x3A else { return (topLevelType, topLevelReqID != nil, topLevelReqID) } // ':'
                    i += 1
                    while i < count && isWhitespace(bytes[i]) { i += 1 }
                    guard i < count else { break }

                    if key == "type" && topLevelType == nil {
                        if bytes[i] == 0x22, let (val, afterVal) = readSimpleString(bytes, from: i) {
                            topLevelType = val
                            i = afterVal
                            // For `"error"`, keep scanning so we also capture `"reqId"` (e.g. `transport-zstd-*`).
                            if val == "ping" || val == "transport_negotiated"
                                || (val != "error" && (urgentFrameTypes.contains(val) || bulkFrameTypes.contains(val))) {
                                return (topLevelType, topLevelReqID != nil, topLevelReqID)
                            }
                            if val == "error", topLevelReqID != nil {
                                return (topLevelType, true, topLevelReqID)
                            }
                            continue
                        }
                    } else if key == "reqId" && topLevelReqID == nil {
                        if bytes[i] == 0x22, let (val, afterVal) = readSimpleString(bytes, from: i) {
                            if !val.isEmpty { topLevelReqID = val }
                            i = afterVal
                            if topLevelType != nil && topLevelReqID != nil {
                                return (topLevelType, true, topLevelReqID)
                            }
                            continue
                        }
                    }
                    guard let afterValue = skipJSONValue(bytes, from: i) else {
                        return (topLevelType, topLevelReqID != nil, topLevelReqID)
                    }
                    i = afterValue
                }
                return (topLevelType, topLevelReqID != nil, topLevelReqID)
            }
        }

        static func readSimpleString(
            _ bytes: UnsafeBufferPointer<UInt8>,
            from quoteIndex: Int
        ) -> (String, Int)? {
            let count = bytes.count
            guard quoteIndex < count, bytes[quoteIndex] == 0x22 else { return nil }
            var i = quoteIndex + 1
            var hasEscape = false
            while i < count {
                let b = bytes[i]
                if b == 0x5C { // '\\'
                    hasEscape = true
                    i += 2
                    continue
                }
                if b == 0x22 { // '"'
                    if !hasEscape {
                        let value = String(decoding: bytes[(quoteIndex + 1)..<i], as: UTF8.self)
                        return (value, i + 1)
                    }
                    // Escaped string (rare for keys/type/reqId): decode via JSONSerialization fragment fallback.
                    let slice = Data(bytes[quoteIndex...i])
                    guard let decoded = (try? JSONSerialization.jsonObject(with: slice, options: .fragmentsAllowed)) as? String else {
                        return nil
                    }
                    return (decoded, i + 1)
                }
                i += 1
            }
            return nil
        }

        static func skipJSONValue(_ bytes: UnsafeBufferPointer<UInt8>, from start: Int) -> Int? {
            let count = bytes.count
            guard start < count else { return nil }
            let first = bytes[start]
            if first == 0x22 { // string
                var i = start + 1
                while i < count {
                    let b = bytes[i]
                    if b == 0x5C { i += 2; continue }
                    if b == 0x22 { return i + 1 }
                    i += 1
                }
                return nil
            }
            if first == 0x7B || first == 0x5B { // '{' or '['
                var depth = 1
                var i = start + 1
                var inString = false
                while i < count && depth > 0 {
                    let b = bytes[i]
                    if inString {
                        if b == 0x5C { i += 2; continue }
                        if b == 0x22 { inString = false }
                    } else {
                        if b == 0x22 {
                            inString = true
                        } else if b == 0x7B || b == 0x5B {
                            depth += 1
                        } else if b == 0x7D || b == 0x5D {
                            depth -= 1
                        }
                    }
                    i += 1
                }
                return depth == 0 ? i : nil
            }
            // Primitive (number, true, false, null)
            var i = start
            while i < count {
                let b = bytes[i]
                if b == 0x2C || b == 0x7D || b == 0x5D || isWhitespace(b) {
                    return i
                }
                i += 1
            }
            return i
        }

        private static func isWhitespace(_ b: UInt8) -> Bool {
            b == 0x20 || b == 0x09 || b == 0x0A || b == 0x0D
        }
    }

    /// Epoch-fenced socket lifecycle tracker preventing closed/replaced sockets from ingesting
    /// offloaded frames, preventing `drainChanges` from resurrecting closed sockets, and keeping
    /// `closedSocketOrder` exact across A->B->A socket ID reuse.
    struct SocketFenceTracker: Sendable {
        var attachmentEpochsBySocket: [String: UInt64] = [:]
        var latestAttachmentEpochByEnv: [String: UInt64] = [:]
        var activeSocketByEnv: [String: String] = [:]
        var closedSocketIDs: Set<String> = []
        var closedSocketOrder: [String] = []
        let maxTrackedClosedSockets: Int

        init(maxTrackedClosedSockets: Int = 256) {
            self.maxTrackedClosedSockets = max(1, maxTrackedClosedSockets)
        }

        mutating func recordOpen(environmentID: String, socketID: String, epoch: UInt64, allowReopenFromClosed: Bool) {
            if !allowReopenFromClosed && closedSocketIDs.contains(socketID) {
                return
            }
            let currentLatest = latestAttachmentEpochByEnv[environmentID] ?? 0
            guard epoch >= currentLatest else { return }
            if closedSocketIDs.remove(socketID) != nil {
                closedSocketOrder.removeAll { $0 == socketID }
            }
            attachmentEpochsBySocket[socketID] = epoch
            latestAttachmentEpochByEnv[environmentID] = epoch
            activeSocketByEnv[environmentID] = socketID
        }

        mutating func markClosed(environmentID: String?, socketID: String) {
            attachmentEpochsBySocket.removeValue(forKey: socketID)
            if let environmentID {
                if activeSocketByEnv[environmentID] == socketID {
                    activeSocketByEnv.removeValue(forKey: environmentID)
                }
            } else {
                for (env, active) in activeSocketByEnv where active == socketID {
                    activeSocketByEnv.removeValue(forKey: env)
                }
            }
            if closedSocketIDs.insert(socketID).inserted {
                closedSocketOrder.append(socketID)
                if closedSocketOrder.count > maxTrackedClosedSockets {
                    let evicted = closedSocketOrder.removeFirst()
                    closedSocketIDs.remove(evicted)
                }
            }
        }

        func isStale(environmentID: String, socketID: String, epoch: UInt64) -> Bool {
            if closedSocketIDs.contains(socketID) { return true }
            if let active = activeSocketByEnv[environmentID], active != socketID {
                return true
            }
            if epoch > 0 {
                if let currentEpoch = attachmentEpochsBySocket[socketID], currentEpoch != epoch {
                    return true
                }
                if let latestEnvEpoch = latestAttachmentEpochByEnv[environmentID], epoch < latestEnvEpoch {
                    return true
                }
            }
            return false
        }
    }

    /// Dual-lane asynchronous inbound frame dispatcher moving JSON parsing, Rust `ingestRawFrame`,
    /// and Swift frame projection completely OFF the 2-thread `"goat-pen-rs"` Tokio runtime.
    final class InboundFrameDispatcher: @unchecked Sendable {
        let urgentQueue: DispatchQueue
        let bulkQueue: DispatchQueue
        let bulkCoalescer: BulkPriorityCoalescingQueue

        init(
            labelPrefix: String = "si.goat.native.bridge.inbound",
            maxCoalescedCardBatchSize: Int = UniFFINativeClientBridge.maxCoalescedCardBatchSize,
            maxCoalescedCardBatchBytes: Int = UniFFINativeClientBridge.maxCoalescedCardBatchBytes,
            cardCoalesceDelayNanoseconds: UInt64 = UniFFINativeClientBridge.defaultCardCoalesceDelayNanoseconds
        ) {
            self.urgentQueue = DispatchQueue(label: "\(labelPrefix).urgent", qos: .userInitiated)
            self.bulkQueue = DispatchQueue(label: "\(labelPrefix).bulk", qos: .utility)
            self.bulkCoalescer = BulkPriorityCoalescingQueue(
                queue: self.bulkQueue,
                maxBatchSize: maxCoalescedCardBatchSize,
                maxBatchBytes: maxCoalescedCardBatchBytes,
                cardCoalesceDelayNanoseconds: cardCoalesceDelayNanoseconds
            )
        }

        func enqueue(lane: InboundFrameLane, work: @escaping @Sendable () -> Void) {
            switch lane {
            case .ping, .transportControl, .urgent:
                urgentQueue.async(execute: work)
            case .bulk:
                bulkQueue.async(execute: work)
            }
        }

        func enqueueBulk(
            environmentID: String,
            socketID: String,
            attachmentEpoch: UInt64,
            frameType: String,
            rawJSON: String,
            isStale: @escaping BulkPriorityCoalescingQueue.StalePredicate,
            deliver: @escaping BulkPriorityCoalescingQueue.DeliveryHandler
        ) {
            bulkCoalescer.enqueue(
                environmentID: environmentID,
                socketID: socketID,
                attachmentEpoch: attachmentEpoch,
                frameType: frameType,
                rawJSON: rawJSON,
                isStale: isStale,
                deliver: deliver
            )
        }

        func waitUntilIdle() async {
            await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
                urgentQueue.async { cont.resume() }
            }
            await bulkCoalescer.waitUntilIdle()
            await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
                bulkQueue.async { cont.resume() }
            }
        }
    }
}
