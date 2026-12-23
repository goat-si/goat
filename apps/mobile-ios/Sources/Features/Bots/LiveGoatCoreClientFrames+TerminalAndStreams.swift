import Foundation
import CoreFoundation

/// Terminal, board, git-progress, and provider stream frame handlers extracted from
/// `LiveGoatCoreClientFrames+BotSettings.swift` to keep every file well under 800 lines.
extension LiveGoatCoreClientBotSettingsStore {
    func handleStreamAndTerminalFrame(_ frameType: String, root: [String: Any], environmentID: String) -> Bool {
        switch frameType {
        case "thread_caught_up":
            botChats.noteStream(root, environmentID: environmentID)
            return false

        case "item_started":
            botChats.messages.note(root, environmentID: environmentID)
            return false

        case "terminal_output":
            guard let termID = Self.nonEmpty(root["terminalId"]) ?? Self.nonEmpty(root["id"]) else { return false }
            let subID = Self.nonEmpty(root["subId"])
            let reset = (root["reset"] as? Bool) ?? false
            let gap = (root["gap"] as? Bool) ?? false
            let cursor: TerminalCursor? = (root["cursor"] as? [String: Any]).flatMap { c in
                guard let epoch = LiveGoatCoreClientProjections.uint64Value(c["epoch"]),
                      let position = LiveGoatCoreClientProjections.uint64Value(c["position"]) else { return nil }
                return TerminalCursor(epoch: epoch, byteOffset: position)
            }
            let data: Data
            if let b64 = root["dataBase64"] as? String, let decoded = Data(base64Encoded: b64) {
                data = decoded
            } else if let text = (root["data"] as? String) ?? (root["chunk"] as? String) {
                data = Data(text.utf8)
            } else {
                data = Data()
            }
            let remoteNodeID = terminalOutput.remoteNodeID(forSubID: subID)
            if let cursor {
                _ = terminalSessions.updateCursor(transportEnvironmentID: environmentID, remoteNodeID: remoteNodeID, rawTerminalID: termID, cursor: cursor)
            }
            terminalOutput.publishOutput(subID: subID, environmentID: environmentID, sessionID: termID, data: data, reset: reset, gap: gap, cursor: cursor)
            if reset,
               let existing = terminalSessions.lookupByWire(transportEnvironmentID: environmentID, remoteNodeID: remoteNodeID, rawTerminalID: termID),
               existing.item.status == .reconnecting {
                let updated = terminalSessions.updateStatus(transportEnvironmentID: environmentID, remoteNodeID: remoteNodeID, rawTerminalID: termID, status: .running, exitCode: nil)
                terminalOutput.publishLifecycle(subID: subID, environmentID: environmentID, sessionID: termID, event: .statusChanged(status: .running, exitCode: nil))
                onTerminalStateChanged?(environmentID, updated?.item.sessionID ?? termID, .running, nil)
            }
            return false

        case "terminal_exited":
            guard let termID = Self.nonEmpty(root["terminalId"]) ?? Self.nonEmpty(root["id"]) else { return false }
            let subID = Self.nonEmpty(root["subId"])
            let reason = (root["reason"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? "exited"
            let exitCode = Self.nonBoolInt(root["exitCode"])
            let remoteNodeID = terminalOutput.remoteNodeID(forSubID: subID)
            if reason == "signaled" || reason == "core_disconnected" {
                terminalOutput.forgetCursor(environmentID: environmentID, remoteNodeID: remoteNodeID, rawTerminalID: termID)
                let updated = terminalSessions.updateStatus(transportEnvironmentID: environmentID, remoteNodeID: remoteNodeID, rawTerminalID: termID, status: .reconnecting, exitCode: nil)
                terminalOutput.publishLifecycle(subID: subID, environmentID: environmentID, sessionID: termID, event: .statusChanged(status: .reconnecting, exitCode: nil))
                onTerminalStateChanged?(environmentID, updated?.item.sessionID ?? termID, .reconnecting, nil)
            } else {
                let updated = terminalSessions.updateStatus(transportEnvironmentID: environmentID, remoteNodeID: remoteNodeID, rawTerminalID: termID, status: .exited, exitCode: exitCode)
                terminalOutput.publishLifecycle(subID: subID, environmentID: environmentID, sessionID: termID, event: .exited(reason: reason, exitCode: exitCode))
                terminalOutput.finishSession(subID: subID, environmentID: environmentID, sessionID: termID)
                onTerminalStateChanged?(environmentID, updated?.item.sessionID ?? termID, .exited, exitCode)
            }
            return false

        case "terminal_resized":
            guard let termID = Self.nonEmpty(root["terminalId"]) ?? Self.nonEmpty(root["id"]),
                  let cols = Self.nonBoolInt(root["cols"]), let rows = Self.nonBoolInt(root["rows"]),
                  cols > 0, rows > 0 else { return false }
            let subID = Self.nonEmpty(root["subId"])
            let remoteNodeID = terminalOutput.remoteNodeID(forSubID: subID)
            _ = terminalSessions.updateDimensions(transportEnvironmentID: environmentID, remoteNodeID: remoteNodeID, rawTerminalID: termID, cols: cols, rows: rows)
            terminalOutput.publishLifecycle(subID: subID, environmentID: environmentID, sessionID: termID, event: .resized(cols: cols, rows: rows, leads: root["leads"] as? Bool))
            return false

        case "terminal_resume":
            guard let termID = Self.nonEmpty(root["terminalId"]) ?? Self.nonEmpty(root["id"]),
                  let cursorObj = root["cursor"] as? [String: Any],
                  let epoch = LiveGoatCoreClientProjections.uint64Value(cursorObj["epoch"]),
                  let position = LiveGoatCoreClientProjections.uint64Value(cursorObj["position"]) else { return false }
            let subID = Self.nonEmpty(root["subId"])
            let remoteNodeID = terminalOutput.remoteNodeID(forSubID: subID)
            let cursor = TerminalCursor(epoch: epoch, byteOffset: position)
            terminalOutput.recordCursor(environmentID: environmentID, remoteNodeID: remoteNodeID, rawTerminalID: termID, cursor: cursor)
            _ = terminalSessions.updateCursor(transportEnvironmentID: environmentID, remoteNodeID: remoteNodeID, rawTerminalID: termID, cursor: cursor)
            if let existing = terminalSessions.lookupByWire(transportEnvironmentID: environmentID, remoteNodeID: remoteNodeID, rawTerminalID: termID),
               existing.item.status == .reconnecting {
                let updated = terminalSessions.updateStatus(transportEnvironmentID: environmentID, remoteNodeID: remoteNodeID, rawTerminalID: termID, status: .running, exitCode: nil)
                onTerminalStateChanged?(environmentID, updated?.item.sessionID ?? termID, .running, nil)
            }
            terminalOutput.publishLifecycle(subID: subID, environmentID: environmentID, sessionID: termID, event: .resumed(cursor: cursor, resumed: (root["resumed"] as? Bool) ?? false))
            return false

        case "terminal_status":
            guard let termID = Self.nonEmpty(root["terminalId"]) ?? Self.nonEmpty(root["id"]) else { return false }
            let subID = Self.nonEmpty(root["subId"])
            let status: TerminalStatus = switch (root["status"] as? String)?.lowercased() {
            case "error": .error
            case "exited": .exited
            case "starting": .starting
            case "running": .running
            default: (root["live"] as? Bool == false) ? .exited : .running
            }
            let exitCode = Self.nonBoolInt(root["exitCode"])
            let remoteNodeID = terminalOutput.remoteNodeID(forSubID: subID)
            if status == .exited {
                terminalOutput.forgetCursor(environmentID: environmentID, remoteNodeID: remoteNodeID, rawTerminalID: termID)
            }
            let updated = terminalSessions.updateStatus(transportEnvironmentID: environmentID, remoteNodeID: remoteNodeID, rawTerminalID: termID, status: status, exitCode: exitCode)
            terminalOutput.publishLifecycle(subID: subID, environmentID: environmentID, sessionID: termID, event: .statusChanged(status: status, exitCode: exitCode))
            onTerminalStateChanged?(environmentID, updated?.item.sessionID ?? termID, status, exitCode)
            return false

        case "error":
            if let subID = Self.nonEmpty(root["subId"]) {
                let errorObj = root["error"] as? [String: Any]
                let message = Self.nonEmpty(errorObj?["message"]) ?? Self.nonEmpty(root["message"]) ?? Self.nonEmpty(errorObj?["reason"]) ?? "Terminal subscription failed."
                let code = Self.nonEmpty(root["code"]) ?? Self.nonEmpty(errorObj?["code"])
                terminalOutput.failSubscription(subID: subID, environmentID: environmentID, message: message, code: code)
            }
            return false

        case "board_update":
            boardEvents.recordBoardUpdate(environmentID: environmentID, root: root)
            return false

        case "git_action_progress":
            gitProgress.publish(environmentID: environmentID, root: root)
            return false

        case "providers":
            guard let providers = root["providers"] as? [[String: Any]] else { return false }
            let targetEnv = Self.nonEmpty((root["machine"] as? [String: Any])?["nodeId"]) ?? environmentID
            let choices = Self.parseBotModelChoices(from: providers)
            updateModelChoices(for: targetEnv, choices: choices)
            return false

        default:
            return false
        }
    }

    private static func nonBoolInt(_ value: Any?) -> Int? {
        guard let num = value as? NSNumber, CFGetTypeID(num) != CFBooleanGetTypeID() else { return nil }
        return num.intValue
    }
}
