import Foundation

extension UniFFINativeClientBridge {
    enum InboundFrameLane: Equatable, Sendable {
        case ping, transportControl, urgent, bulk
    }

    /// Zero-`JSONSerialization` depth-1 JSON top-level envelope scanner routing inbound frames
    /// into `.ping`, `.transportControl`, `.urgent`, or `.bulk` without misreading nested keys.
    enum InboundFrameLaneClassifier {
        private static let urgentFrameTypes: Set<String> = [
            "phone_hello", "command_result", "page", "error", "memory_status",
            "thread_event", "thread_event_batch", "thread_reset", "thread_caught_up",
            // The running work of a thread belongs to the `thread_caught_up` before it, so it stays in that order.
            "thread_live_work",
            "item_started", "text_append", "thread_status", "run.started", "item.completed",
            "run.finished", "outbox_ack", "artifact_updated", "artifact_changed",
            "phone_alert", "push_seal_key", "notification_dismissed", "temporary_web_session_alert",
            "thread_find_matches", "vcs_commits", "vcs_diff", "vcs_patch",
            "vcs_diff_file_contents", "checkpoint_restore", "checkpoint_redo",
            "card_page", "git_action_progress", "settings", "host_status", "phones",
            // Every frame of a terminal stream shares one queue: a resize or an exit applies after the output before it.
            "terminal_output", "terminal_resume", "terminal_resized", "terminal_status", "terminal_exited",
            "terminal_state", "preview_frame",
            "live_view_control_changed", "computer_use_state",
        ]

        private static let bulkFrameTypes: Set<String> = [
            "card_changed", "cards_changed", "cards_reset", "card_removed",
            "bot_changed", "bot_removed", "bot_upsert", "bot_delete",
            "bot_profiles", "bot_work_changed", "proactive_changed",
            "cards_caught_up", "inbox", "projects", "providers",
            "fleet", "fleet_summary", "fleet_delta",
            // Between the reset before them and the cards after them.
            "group_rollups",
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
            let env = scanTopLevelEnvelope(from: rawJSON)
            if UniFFINativeClientBridge.isTransportNegotiationFrame(frameType: env.type, reqID: env.reqID) {
                return ClassifiedEnvelope(lane: .transportControl, frameType: env.type, reqID: env.reqID)
            }
            if let t = env.type {
                if t == "ping" { return ClassifiedEnvelope(lane: .ping, frameType: t, reqID: env.reqID) }
                // The end of a page of a sheet or of the main list stays behind its cards, which take the bulk lane.
                if t == "card_page", [LiveGroupsAndJobsStore.sheetSubIDPrefix, LiveMainListReads.subIDPrefix].contains(where: { rawJSON.contains("\"\($0)") }) {
                    return ClassifiedEnvelope(lane: .bulk, frameType: t, reqID: env.reqID)
                }
                if urgentFrameTypes.contains(t) { return ClassifiedEnvelope(lane: .urgent, frameType: t, reqID: env.reqID) }
                if bulkFrameTypes.contains(t) { return ClassifiedEnvelope(lane: .bulk, frameType: t, reqID: env.reqID) }
            }
            return ClassifiedEnvelope(lane: env.hasReqID ? .urgent : .bulk, frameType: env.type, reqID: env.reqID)
        }

        static func scanTopLevelEnvelope(from rawJSON: String) -> (type: String?, hasReqID: Bool, reqID: String?) {
            var copy = rawJSON
            return copy.withUTF8 { bytes in
                let count = bytes.count
                var i = 0
                while i < count && isWhitespace(bytes[i]) { i += 1 }
                guard i < count, bytes[i] == 0x7B else { return (nil, false, nil) }
                i += 1
                var topType: String?
                var topReqID: String?
                while i < count {
                    while i < count && (isWhitespace(bytes[i]) || bytes[i] == 0x2C) { i += 1 }
                    if i >= count || bytes[i] == 0x7D { break }
                    guard bytes[i] == 0x22, let (key, afterKey) = readSimpleString(bytes, from: i) else { break }
                    i = afterKey
                    while i < count && isWhitespace(bytes[i]) { i += 1 }
                    guard i < count, bytes[i] == 0x3A else { break }
                    i += 1
                    while i < count && isWhitespace(bytes[i]) { i += 1 }
                    guard i < count else { break }
                    if key == "type", topType == nil, bytes[i] == 0x22, let (val, afterVal) = readSimpleString(bytes, from: i) {
                        topType = val
                        i = afterVal
                        if val == "ping" || val == "transport_negotiated"
                            || (val != "error" && (urgentFrameTypes.contains(val) || bulkFrameTypes.contains(val)))
                            || (val == "error" && topReqID != nil) {
                            return (topType, topReqID != nil, topReqID)
                        }
                        continue
                    }
                    if key == "reqId", topReqID == nil, bytes[i] == 0x22, let (val, afterVal) = readSimpleString(bytes, from: i) {
                        if !val.isEmpty { topReqID = val }
                        i = afterVal
                        if topType != nil && topReqID != nil { return (topType, true, topReqID) }
                        continue
                    }
                    guard let afterValue = skipJSONValue(bytes, from: i) else { break }
                    i = afterValue
                }
                return (topType, topReqID != nil, topReqID)
            }
        }

        static func readSimpleString(_ bytes: UnsafeBufferPointer<UInt8>, from quoteIndex: Int) -> (String, Int)? {
            let count = bytes.count
            guard quoteIndex < count, bytes[quoteIndex] == 0x22 else { return nil }
            var i = quoteIndex + 1, hasEscape = false
            while i < count {
                let b = bytes[i]
                if b == 0x5C { hasEscape = true; i += 2; continue }
                if b == 0x22 {
                    if !hasEscape { return (String(decoding: bytes[(quoteIndex + 1)..<i], as: UTF8.self), i + 1) }
                    guard let decoded = (try? JSONSerialization.jsonObject(with: Data(bytes[quoteIndex...i]), options: .fragmentsAllowed)) as? String else { return nil }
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
            if first == 0x22 {
                var i = start + 1
                while i < count {
                    if bytes[i] == 0x5C { i += 2; continue }
                    if bytes[i] == 0x22 { return i + 1 }
                    i += 1
                }
                return nil
            }
            if first == 0x7B || first == 0x5B {
                var depth = 1, i = start + 1, inString = false
                while i < count && depth > 0 {
                    let b = bytes[i]
                    if inString {
                        if b == 0x5C { i += 2; continue }
                        if b == 0x22 { inString = false }
                    } else if b == 0x22 { inString = true }
                    else if b == 0x7B || b == 0x5B { depth += 1 }
                    else if b == 0x7D || b == 0x5D { depth -= 1 }
                    i += 1
                }
                return depth == 0 ? i : nil
            }
            var i = start
            while i < count && bytes[i] != 0x2C && bytes[i] != 0x7D && bytes[i] != 0x5D && !isWhitespace(bytes[i]) { i += 1 }
            return i
        }

        private static func isWhitespace(_ b: UInt8) -> Bool { b == 0x20 || b == 0x09 || b == 0x0A || b == 0x0D }
    }

    struct SocketFenceTracker: Sendable {
        var attachmentEpochsBySocket: [String: UInt64] = [:]
        var latestAttachmentEpochByEnv: [String: UInt64] = [:]
        var activeSocketByEnv: [String: String] = [:]
        var closedSocketIDs: Set<String> = []
        var closedSocketOrder: [String] = []
        let maxTrackedClosedSockets: Int

        init(maxTrackedClosedSockets: Int = 256) { self.maxTrackedClosedSockets = max(1, maxTrackedClosedSockets) }

        mutating func recordOpen(environmentID: String, socketID: String, epoch: UInt64, allowReopenFromClosed: Bool) {
            if !allowReopenFromClosed && closedSocketIDs.contains(socketID) { return }
            guard epoch >= (latestAttachmentEpochByEnv[environmentID] ?? 0) else { return }
            if closedSocketIDs.remove(socketID) != nil { closedSocketOrder.removeAll { $0 == socketID } }
            attachmentEpochsBySocket[socketID] = epoch
            latestAttachmentEpochByEnv[environmentID] = epoch
            activeSocketByEnv[environmentID] = socketID
        }

        mutating func markClosed(environmentID: String?, socketID: String) {
            attachmentEpochsBySocket.removeValue(forKey: socketID)
            if let environmentID {
                if activeSocketByEnv[environmentID] == socketID { activeSocketByEnv.removeValue(forKey: environmentID) }
            } else {
                for (env, active) in activeSocketByEnv where active == socketID { activeSocketByEnv.removeValue(forKey: env) }
            }
            if closedSocketIDs.insert(socketID).inserted {
                closedSocketOrder.append(socketID)
                if closedSocketOrder.count > maxTrackedClosedSockets { closedSocketIDs.remove(closedSocketOrder.removeFirst()) }
            }
        }

        func isStale(environmentID: String, socketID: String, epoch: UInt64) -> Bool {
            if closedSocketIDs.contains(socketID) { return true }
            if let active = activeSocketByEnv[environmentID], active != socketID { return true }
            if epoch > 0 {
                if let current = attachmentEpochsBySocket[socketID], current != epoch { return true }
                if let latest = latestAttachmentEpochByEnv[environmentID], epoch < latest { return true }
            }
            return false
        }
    }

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
                queue: bulkQueue, maxBatchSize: maxCoalescedCardBatchSize,
                maxBatchBytes: maxCoalescedCardBatchBytes, cardCoalesceDelayNanoseconds: cardCoalesceDelayNanoseconds
            )
        }

        func enqueue(lane: InboundFrameLane, work: @escaping @Sendable () -> Void) {
            (lane == .bulk ? bulkQueue : urgentQueue).async(execute: work)
        }

        func enqueueBulk(
            environmentID: String, socketID: String, attachmentEpoch: UInt64,
            frameType: String, rawJSON: String,
            isStale: @escaping BulkPriorityCoalescingQueue.StalePredicate,
            deliver: @escaping BulkPriorityCoalescingQueue.DeliveryHandler
        ) {
            bulkCoalescer.enqueue(
                environmentID: environmentID, socketID: socketID, attachmentEpoch: attachmentEpoch,
                frameType: frameType, rawJSON: rawJSON, isStale: isStale, deliver: deliver
            )
        }

        func waitUntilIdle() async {
            await withCheckedContinuation { (c: CheckedContinuation<Void, Never>) in urgentQueue.async { c.resume() } }
            await bulkCoalescer.waitUntilIdle()
            await withCheckedContinuation { (c: CheckedContinuation<Void, Never>) in bulkQueue.async { c.resume() } }
        }
    }
}
