import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Decoded `T1` (`terminal_ws.binary/1`) or legacy JSON `terminal_output` frame carrying raw PTY bytes.
public struct TerminalDecodedOutputFrame: Sendable, Equatable {
    public let subID: String, terminalID: String, epoch: UInt64, position: UInt64, gap: Bool, reset: Bool, data: Data
    public var cursor: TerminalCursor { TerminalCursor(epoch: epoch, byteOffset: position) }
}

/// Canonical R-17B/T1 (`terminal_ws.binary/1`) PTY binary wire codec & negotiation helpers delegating
/// to Rust `pen_transport_ffi` when `GoatClientCore` is linked, with 1:1 SwiftPM fallback parity.
public enum TerminalBinaryWireCodec {
    public static let magic: [UInt8] = [0x54, 0x31], versionOutput: UInt8 = 0x01, flagGap: UInt8 = 0x01, flagReset: UInt8 = 0x02
    public static let headerLength = 28, maxFrameBytes = 8 * 1024 * 1024, maxSafeUInt64: UInt64 = (1 << 53) - 1

    public static func isBinaryFrame(_ data: Data) -> Bool {
        #if canImport(GoatClientCore)
        return penIsTerminalBinaryFrame(data: data)
        #else
        return data.count >= 2 && data[data.startIndex] == magic[0] && data[data.index(after: data.startIndex)] == magic[1]
        #endif
    }

    public static func encodeBinaryFrame(subID: String, terminalID: String, epoch: UInt64, position: UInt64, gap: Bool, reset: Bool, data: Data) throws -> Data {
        #if canImport(GoatClientCore)
        do { return try penEncodeTerminalBinaryFrame(subId: subID, terminalId: terminalID, epoch: epoch, position: position, gap: gap, reset: reset, data: data) }
        catch { throw GoatCoreError.rpcFailure(message: error.localizedDescription) }
        #else
        let subB = Data(subID.utf8), termB = Data(terminalID.utf8)
        guard !subB.isEmpty, !termB.isEmpty, subB.count <= Int(UInt16.max), termB.count <= Int(UInt16.max) else { throw GoatCoreError.rpcFailure(message: "empty or oversized sub_id / terminal_id") }
        guard epoch <= maxSafeUInt64, position <= maxSafeUInt64 else { throw GoatCoreError.rpcFailure(message: "cursor exceeds safe integer bound") }
        guard headerLength + subB.count + termB.count + data.count <= maxFrameBytes else { throw GoatCoreError.rpcFailure(message: "T1 frame exceeds max size") }
        var out = Data([magic[0], magic[1], versionOutput, (gap ? flagGap : 0) | (reset ? flagReset : 0)])
        var e = epoch.bigEndian, p = position.bigEndian, sL = UInt16(subB.count).bigEndian, tL = UInt16(termB.count).bigEndian, dL = UInt32(data.count).bigEndian
        withUnsafeBytes(of: &e) { out.append(contentsOf: $0) }; withUnsafeBytes(of: &p) { out.append(contentsOf: $0) }
        withUnsafeBytes(of: &sL) { out.append(contentsOf: $0) }; withUnsafeBytes(of: &tL) { out.append(contentsOf: $0) }; withUnsafeBytes(of: &dL) { out.append(contentsOf: $0) }
        out.append(subB); out.append(termB); out.append(data); return out
        #endif
    }

    public static func decodeBinaryFrame(_ data: Data) throws -> TerminalDecodedOutputFrame {
        #if canImport(GoatClientCore)
        do {
            let f = try penDecodeTerminalBinaryFrame(data: data)
            return TerminalDecodedOutputFrame(subID: f.subId, terminalID: f.terminalId, epoch: f.epoch, position: f.position, gap: f.gap, reset: f.reset, data: f.data)
        } catch { throw GoatCoreError.rpcFailure(message: error.localizedDescription) }
        #else
        guard data.count <= maxFrameBytes, data.count >= headerLength else { throw GoatCoreError.rpcFailure(message: "invalid T1 frame size") }
        let b = [UInt8](data)
        guard b[0] == magic[0], b[1] == magic[1], b[2] == versionOutput, (b[3] & ~(flagGap | flagReset)) == 0 else {
            throw GoatCoreError.rpcFailure(message: "invalid T1 header magic/version/flags")
        }
        let epoch = (4..<12).reduce(UInt64(0)) { ($0 << 8) | UInt64(b[$1]) }, pos = (12..<20).reduce(UInt64(0)) { ($0 << 8) | UInt64(b[$1]) }
        let sL = Int(UInt16(b[20]) << 8 | UInt16(b[21])), tL = Int(UInt16(b[22]) << 8 | UInt16(b[23]))
        let dL = Int((24..<28).reduce(UInt32(0)) { ($0 << 8) | UInt32(b[$1]) })
        guard epoch <= maxSafeUInt64, pos <= maxSafeUInt64, sL > 0, tL > 0, headerLength + sL + tL + dL == b.count else {
            throw GoatCoreError.rpcFailure(message: "invalid T1 cursor or lengths")
        }
        let sEnd = headerLength + sL, tEnd = sEnd + tL
        guard let subID = String(bytes: b[headerLength..<sEnd], encoding: .utf8), let termID = String(bytes: b[sEnd..<tEnd], encoding: .utf8) else {
            throw GoatCoreError.rpcFailure(message: "invalid UTF-8 in T1 IDs")
        }
        return TerminalDecodedOutputFrame(subID: subID, terminalID: termID, epoch: epoch, position: pos, gap: (b[3] & flagGap) != 0, reset: (b[3] & flagReset) != 0, data: Data(b[tEnd...]))
        #endif
    }

    public static func decodeLegacyOutputJSON(_ json: String) throws -> TerminalDecodedOutputFrame {
        #if canImport(GoatClientCore)
        do {
            let f = try penDecodeTerminalOutputJsonFallback(json: json)
            return TerminalDecodedOutputFrame(subID: f.subId, terminalID: f.terminalId, epoch: f.epoch, position: f.position, gap: f.gap, reset: f.reset, data: f.data)
        } catch { throw GoatCoreError.rpcFailure(message: error.localizedDescription) }
        #else
        struct LegacyCursor: Decodable { let epoch: UInt64, position: UInt64 }
        struct LegacyFrame: Decodable { let type: String, subId: String, terminalId: String, cursor: LegacyCursor, data: String, gap: Bool?, reset: Bool? }
        guard let f = try? JSONDecoder().decode(LegacyFrame.self, from: Data(json.utf8)),
              f.type == "terminal_output", !f.subId.isEmpty, !f.terminalId.isEmpty,
              f.cursor.epoch <= maxSafeUInt64, f.cursor.position <= maxSafeUInt64 else {
            throw GoatCoreError.rpcFailure(message: "invalid legacy terminal_output JSON frame")
        }
        return TerminalDecodedOutputFrame(subID: f.subId, terminalID: f.terminalId, epoch: f.cursor.epoch, position: f.cursor.position, gap: f.gap ?? false, reset: f.reset ?? false, data: Data(f.data.utf8))
        #endif
    }

    public static func encodeInputFrame(terminalID: String, data: String, threadID: String? = nil, machineNodeID: String? = nil, machineName: String? = nil) throws -> String {
        #if canImport(GoatClientCore)
        do { return try penEncodeTerminalInputFrame(terminalId: terminalID, data: data, threadId: threadID, machineNodeId: machineNodeID, machineName: machineName) }
        catch { throw GoatCoreError.rpcFailure(message: error.localizedDescription) }
        #else
        guard !terminalID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw GoatCoreError.rpcFailure(message: "empty terminal_id") }
        var obj: [String: Any] = ["type": "terminal_input", "terminalId": terminalID, "data": data]
        if let tid = threadID { let t = tid.trimmingCharacters(in: .whitespacesAndNewlines); guard !t.isEmpty else { throw GoatCoreError.rpcFailure(message: "empty threadId") }; obj["threadId"] = t }
        switch (machineNodeID, machineName) {
        case let (n?, m?):
            let nt = n.trimmingCharacters(in: .whitespacesAndNewlines), mt = m.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !nt.isEmpty, !mt.isEmpty else { throw GoatCoreError.rpcFailure(message: "empty machine ref") }
            obj["machine"] = ["nodeId": nt, "name": mt]
        case (nil, nil): break
        default: throw GoatCoreError.rpcFailure(message: "machineNodeID and machineName must both be set or both omitted")
        }
        let encoded = LiveGoatCoreClientProjections.encodeJSON(obj)
        guard encoded.utf8.count <= maxFrameBytes else { throw GoatCoreError.rpcFailure(message: "terminal_input exceeds max frame size") }
        return encoded
        #endif
    }

    #if canImport(GoatClientCore)
    public static func offerTerminalBinary(transport: PenTransportManager, socketID: String, reqID: String) throws { try transport.offerTerminalBinary(socketId: socketID, reqId: reqID) }
    public static func offerTransportCapabilities(transport: PenTransportManager, socketID: String, reqID: String, includeZstd: Bool, includeSchemaBinary: Bool, includeTerminalBinary: Bool) throws {
        try transport.offerTransportCapabilities(socketId: socketID, reqId: reqID, includeZstd: includeZstd, includeSchemaBinary: includeSchemaBinary, includeTerminalBinary: includeTerminalBinary)
    }
    public static func isTerminalBinaryGranted(transport: PenTransportManager, socketID: String) -> Bool { transport.isTerminalBinaryGranted(socketId: socketID) }
    public static func sendTerminalInput(transport: PenTransportManager, socketID: String, terminalID: String, data: String, threadID: String? = nil, machineNodeID: String? = nil, machineName: String? = nil) throws {
        try transport.sendTerminalInput(socketId: socketID, terminalId: terminalID, data: data, threadId: threadID, machineNodeId: machineNodeID, machineName: machineName)
    }
    #endif
}

/// Thread-safe broker delivering live `T1` binary & legacy JSON `terminal_output` / lifecycle frames
/// scoped strictly by `subId`, preserving empty `reset: true` clears and cursors across WS drops.
final class LiveTerminalOutputBroker: @unchecked Sendable {
    private enum Sink {
        case data(AsyncThrowingStream<Data, any Error>.Continuation)
        case event(AsyncThrowingStream<LiveTerminalStreamEvent, any Error>.Continuation)
        func finish(throwing error: (any Error)? = nil) {
            switch self {
            case .data(let c): error.map { c.finish(throwing: $0) } ?? c.finish()
            case .event(let c): error.map { c.finish(throwing: $0) } ?? c.finish()
            }
        }
    }

    private struct SubscriptionRecord {
        let subID: String, environmentID: String, remoteNodeID: String?, rawTerminalID: String, sink: Sink, onCancel: @Sendable () -> Void
        var compositeKey: String { LiveTerminalSessionID.compositeKey(environmentID: environmentID, remoteNodeID: remoteNodeID, rawTerminalID: rawTerminalID) }
    }

    private let lock = NSLock()
    private var subscriptionsBySubID: [String: SubscriptionRecord] = [:]
    private var cursorByCompositeKey: [String: TerminalCursor] = [:]

    func subscribe(environmentID: String, sessionID: String) -> AsyncThrowingStream<Data, any Error> {
        subscribeData(subID: "legacy-sub-\(UUID().uuidString)", environmentID: environmentID, remoteNodeID: nil, rawTerminalID: sessionID, onCancel: {})
    }

    func subscribeData(subID: String, environmentID: String, remoteNodeID: String?, rawTerminalID: String, onCancel: @escaping @Sendable () -> Void) -> AsyncThrowingStream<Data, any Error> {
        AsyncThrowingStream(bufferingPolicy: .bufferingNewest(256)) { cont in
            self.lock.withLock { self.subscriptionsBySubID[subID] = SubscriptionRecord(subID: subID, environmentID: environmentID, remoteNodeID: remoteNodeID, rawTerminalID: rawTerminalID, sink: .data(cont), onCancel: onCancel) }
            cont.onTermination = { [weak self] _ in self?.unsubscribe(subID: subID) }
        }
    }

    func subscribeEvents(subID: String, environmentID: String, remoteNodeID: String?, rawTerminalID: String, onCancel: @escaping @Sendable () -> Void) -> AsyncThrowingStream<LiveTerminalStreamEvent, any Error> {
        AsyncThrowingStream(bufferingPolicy: .bufferingNewest(256)) { cont in
            self.lock.withLock { self.subscriptionsBySubID[subID] = SubscriptionRecord(subID: subID, environmentID: environmentID, remoteNodeID: remoteNodeID, rawTerminalID: rawTerminalID, sink: .event(cont), onCancel: onCancel) }
            cont.onTermination = { [weak self] _ in self?.unsubscribe(subID: subID) }
        }
    }

    private func unsubscribe(subID: String) { lock.withLock { subscriptionsBySubID.removeValue(forKey: subID) }?.onCancel() }
    func remoteNodeID(forSubID subID: String?) -> String? { subID.flatMap { id in id.isEmpty ? nil : lock.withLock { subscriptionsBySubID[id]?.remoteNodeID } } }
    func recordCursor(environmentID: String, remoteNodeID: String?, rawTerminalID: String, cursor: TerminalCursor) { lock.withLock { cursorByCompositeKey[LiveTerminalSessionID.compositeKey(environmentID: environmentID, remoteNodeID: remoteNodeID, rawTerminalID: rawTerminalID)] = cursor } }
    func savedCursor(environmentID: String, remoteNodeID: String?, rawTerminalID: String) -> TerminalCursor? { lock.withLock { cursorByCompositeKey[LiveTerminalSessionID.compositeKey(environmentID: environmentID, remoteNodeID: remoteNodeID, rawTerminalID: rawTerminalID)] } }
    func forgetCursor(environmentID: String, remoteNodeID: String?, rawTerminalID: String) { lock.withLock { _ = cursorByCompositeKey.removeValue(forKey: LiveTerminalSessionID.compositeKey(environmentID: environmentID, remoteNodeID: remoteNodeID, rawTerminalID: rawTerminalID)) } }

    @discardableResult
    func publishBinaryFrame(environmentID: String, data: Data) throws -> TerminalDecodedOutputFrame {
        let f = try TerminalBinaryWireCodec.decodeBinaryFrame(data)
        publishOutput(subID: f.subID, environmentID: environmentID, sessionID: f.terminalID, data: f.data, reset: f.reset, gap: f.gap, cursor: f.cursor)
        return f
    }

    @discardableResult
    func publishLegacyOutputJSON(environmentID: String, json: String) throws -> TerminalDecodedOutputFrame {
        let f = try TerminalBinaryWireCodec.decodeLegacyOutputJSON(json)
        publishOutput(subID: f.subID, environmentID: environmentID, sessionID: f.terminalID, data: f.data, reset: f.reset, gap: f.gap, cursor: f.cursor)
        return f
    }

    func publishOutput(subID: String? = nil, environmentID: String, sessionID: String, data: Data, reset: Bool, gap: Bool = false, cursor: TerminalCursor? = nil) {
        let shouldReset = reset || (gap && !data.isEmpty)
        guard shouldReset || !data.isEmpty else { return }
        let targets = lock.withLock { () -> [SubscriptionRecord] in
            let matched = matchingLocked(subID: subID, environmentID: environmentID, rawTerminalID: sessionID)
            if let cursor {
                if matched.isEmpty { cursorByCompositeKey[LiveTerminalSessionID.compositeKey(environmentID: environmentID, remoteNodeID: nil, rawTerminalID: sessionID)] = cursor }
                else { for s in matched { cursorByCompositeKey[s.compositeKey] = cursor } }
            }
            return matched
        }
        for target in targets {
            switch target.sink {
            case .data(let c): if shouldReset { c.yield(Data()); if !data.isEmpty { c.yield(data) } } else { c.yield(data) }
            case .event(let c): c.yield(.output(data: data, reset: shouldReset))
            }
        }
    }

    func publishLifecycle(subID: String? = nil, environmentID: String, sessionID: String, event: LiveTerminalLifecycleEvent) {
        for t in lock.withLock({ matchingLocked(subID: subID, environmentID: environmentID, rawTerminalID: sessionID) }) {
            if case .event(let c) = t.sink { c.yield(.lifecycle(event)) }
        }
    }

    func cancelSubscriptionWithoutClearingCursor(subID: String) { lock.withLock { subscriptionsBySubID.removeValue(forKey: subID) }?.sink.finish() }

    /// A hub that lost the machine behind it ends the subscription with `remote_unreachable`. The terminal still runs there, so
    /// the stream ends as a lost connection and keeps its cursor for the next attach. Every other error is final.
    func failSubscription(subID: String, environmentID: String, message: String, code: String? = nil) {
        let (removed, isOutage) = lock.withLock { () -> (SubscriptionRecord?, Bool) in
            guard let ex = subscriptionsBySubID[subID], ex.environmentID == environmentID else { return (nil, false) }
            // A caller that does not pass the code leaves the host's fixed sentence for it (goat2-host-ws panel_stream.rs).
            let isOutage = code.map { $0 == "remote_unreachable" }
                ?? (ex.remoteNodeID != nil && message.hasSuffix("is offline or unreachable"))
            subscriptionsBySubID.removeValue(forKey: subID)
            if !isOutage { cursorByCompositeKey.removeValue(forKey: ex.compositeKey) }
            return (ex, isOutage)
        }
        removed?.sink.finish(throwing: isOutage ? LiveTerminalStreamDisconnectError.transportDisconnected : GoatCoreError.rpcFailure(message: message))
    }

    func finishSession(subID: String? = nil, environmentID: String, sessionID: String) {
        let targets = lock.withLock { () -> [SubscriptionRecord] in
            let matched = matchingLocked(subID: subID, environmentID: environmentID, rawTerminalID: sessionID)
            for s in matched { subscriptionsBySubID.removeValue(forKey: s.subID); cursorByCompositeKey.removeValue(forKey: s.compositeKey) }
            if subID == nil { cursorByCompositeKey.removeValue(forKey: LiveTerminalSessionID.compositeKey(environmentID: environmentID, remoteNodeID: nil, rawTerminalID: sessionID)) }
            return matched
        }
        for t in targets { t.sink.finish() }
    }

    func clearEnvironment(_ environmentID: String) {
        let targets = lock.withLock { Array(subscriptionsBySubID.keys).compactMap { subscriptionsBySubID[$0]?.environmentID == environmentID ? subscriptionsBySubID.removeValue(forKey: $0) : nil } }
        for t in targets {
            switch t.sink {
            case .data(let c): c.finish()
            case .event(let c): c.yield(.lifecycle(.transportDisconnected)); c.finish(throwing: LiveTerminalStreamDisconnectError.transportDisconnected)
            }
        }
    }

    func finishAll() {
        let targets = lock.withLock { let all = Array(subscriptionsBySubID.values); subscriptionsBySubID.removeAll(); cursorByCompositeKey.removeAll(); return all }
        for t in targets { t.sink.finish() }
    }

    private func matchingLocked(subID: String?, environmentID: String, rawTerminalID: String) -> [SubscriptionRecord] {
        if let subID, !subID.isEmpty { return subscriptionsBySubID[subID].flatMap { $0.environmentID == environmentID ? [$0] : nil } ?? [] }
        return subscriptionsBySubID.values.filter { $0.environmentID == environmentID && $0.rawTerminalID == rawTerminalID }
    }
}
