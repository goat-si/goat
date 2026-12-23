import Foundation

/// Extracts remote origin host and display label from `HostFrame::Inbox` item fields,
/// honoring ONLY `machine.nodeId` (Hub card projection) and `from.host` (RN `#6417` durable/forwarded
/// decision attribution). Never treats `from.environmentId` as a remote host (`decisionInbox.ts:212-217`).
func inboxExtractRemoteHost(
    fromObj: [String: Any]?,
    machineObj: [String: Any]?,
    environmentID: String
) -> (remoteHost: String?, remoteName: String?) {
    let machineNode = (machineObj?["nodeId"] as? String)?
        .trimmingCharacters(in: .whitespacesAndNewlines)
        .nilIfEmptyRelay
    let machineName = (machineObj?["name"] as? String)?
        .trimmingCharacters(in: .whitespacesAndNewlines)
        .nilIfEmptyRelay
    let fromHost = (fromObj?["host"] as? String)?
        .trimmingCharacters(in: .whitespacesAndNewlines)
        .nilIfEmptyRelay
    let fromHostLabel = (fromObj?["hostLabel"] as? String)?
        .trimmingCharacters(in: .whitespacesAndNewlines)
        .nilIfEmptyRelay

    let candidate = machineNode ?? fromHost
    guard let candidate, candidate != environmentID else {
        return (nil, machineName)
    }
    let name = machineName ?? fromHostLabel ?? fromHost ?? candidate
    return (candidate, name)
}

/// Encodes a hub-scoped `goat2-remote:<encodedNode>:<rawThreadId>` thread identifier matching
/// RN `encodeRemoteMachineThreadId` (`packages/shared/src/threadIdentity.ts:11`) and iOS
/// `parseRemoteThreadPrefix` (`LiveGoatCoreClient+ThreadHistoryPagination.swift:32`).
public func inboxEncodeRemoteMachineThreadID(nodeID: String, rawThreadID: String) -> String {
    let encodedNode = nodeID.replacingOccurrences(of: "%", with: "%25")
        .replacingOccurrences(of: ":", with: "%3A")
    return "goat2-remote:\(encodedNode):\(rawThreadID)"
}

/// Decodes `goat2-remote:<encodedNode>:<rawThreadId>`, `remote:<node>:<raw>`, or `machine:<node>:<raw>`
/// from a raw or host-scoped thread ID.
public func inboxDecodeRemoteThreadComponents(from threadID: String) -> (nodeID: String, rawThreadID: String)? {
    let raw = HostScopedThreadID.rawThreadID(from: threadID)
        .trimmingCharacters(in: .whitespacesAndNewlines)
    if raw.hasPrefix("goat2-remote:") {
        let rest = raw.dropFirst("goat2-remote:".count)
        if let sep = rest.firstIndex(of: ":"), rest.index(after: sep) < rest.endIndex {
            let encodedNode = String(rest[..<sep])
            let decodedNode = (encodedNode.removingPercentEncoding ?? encodedNode)
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let inner = String(rest[rest.index(after: sep)...])
                .trimmingCharacters(in: .whitespacesAndNewlines)
            if !decodedNode.isEmpty, !inner.isEmpty {
                return (decodedNode, inner)
            }
        }
    }
    for prefix in ["remote:", "machine:"] where raw.hasPrefix(prefix) {
        let rest = raw.dropFirst(prefix.count)
        if let sep = rest.firstIndex(of: ":"), rest.index(after: sep) < rest.endIndex {
            let node = String(rest[..<sep]).trimmingCharacters(in: .whitespacesAndNewlines)
            let inner = String(rest[rest.index(after: sep)...]).trimmingCharacters(in: .whitespacesAndNewlines)
            if !node.isEmpty, !inner.isEmpty {
                return (node, inner)
            }
        }
    }
    return nil
}

private extension String {
    var nilIfEmptyRelay: String? { isEmpty ? nil : self }
}
