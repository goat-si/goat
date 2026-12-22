import Foundation

extension ThreadDetailView {
    nonisolated static func resolvedSentAttachmentThreadRef(
        threadID: String,
        machineID: String?,
        loadedMachineID: String
    ) -> GoatThreadRef {
        let trimmedThreadID = threadID.trimmingCharacters(in: .whitespacesAndNewlines)
        let parsedScope = HostScopedThreadID.parse(trimmedThreadID)
        let rawID = parsedScope?.threadID ?? trimmedThreadID
        if rawID.hasPrefix("goat2-remote:") {
            let rest = rawID.dropFirst("goat2-remote:".count)
            if let colon = rest.firstIndex(of: ":") {
                let rawNode = String(rest[..<colon])
                let nodeID = (rawNode.removingPercentEncoding ?? rawNode).trimmingCharacters(in: .whitespacesAndNewlines)
                let innerID = String(rest[rest.index(after: colon)...]).trimmingCharacters(in: .whitespacesAndNewlines)
                if !nodeID.isEmpty, !innerID.isEmpty {
                    return GoatThreadRef(environmentId: nodeID, threadId: innerID)
                }
            }
        }
        if let scopedEnv = parsedScope?.environmentID, !scopedEnv.isEmpty {
            return GoatThreadRef(environmentId: scopedEnv, threadId: trimmedThreadID)
        }
        let explicitEnv = machineID?.trimmingCharacters(in: .whitespacesAndNewlines)
        let resolvedEnv = (explicitEnv?.isEmpty == false ? explicitEnv! : loadedMachineID.trimmingCharacters(in: .whitespacesAndNewlines))
        return GoatThreadRef(environmentId: resolvedEnv, threadId: trimmedThreadID)
    }
}
