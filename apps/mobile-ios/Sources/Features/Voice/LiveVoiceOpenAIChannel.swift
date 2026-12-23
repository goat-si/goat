import Foundation

/// A provider event the phone reports to the computer (LiveV2ProviderEvent, crates/goat2-contracts/src/live_voice_v2.rs).
/// On the openai_webrtc connection only the phone sees them, and the computer records the call from these.
public enum LiveVoiceV2ProviderEvent: Sendable, Equatable {
    case speechStart(itemID: String)
    case speechEnd(itemID: String)
    case delta(itemID: String, responseID: String?, role: LiveVoiceV2Role, text: String)
    case final(itemID: String, responseID: String?, role: LiveVoiceV2Role, text: String)
    case toolProposal(callID: String, targetRef: String, goal: String)

    var wireArgs: [String: Any] {
        func words(_ type: String, _ item: String, _ response: String?, _ role: LiveVoiceV2Role, _ key: String, _ text: String) -> [String: Any] {
            var out: [String: Any] = ["type": type, "itemId": item, "role": role.rawValue, key: text]
            if let response { out["responseId"] = response }
            return out
        }
        switch self {
        case .speechStart(let item): return ["type": "speech_start", "itemId": item]
        case .speechEnd(let item): return ["type": "speech_end", "itemId": item]
        case .delta(let item, let response, let role, let text): return words("delta", item, response, role, "delta", text)
        case .final(let item, let response, let role, let text): return words("final", item, response, role, "text", text)
        case .toolProposal(let call, let target, let goal):
            return ["type": "tool_proposal", "callId": call, "targetRef": target, "goal": goal]
        }
    }
}

/// Reads the oai-events channel of an OpenAI Realtime call (web liveVoiceByokChannel.ts). The computer set the instructions and
/// the history. This side adds the tools, reports what was said, and turns a request for work into a proposal the person approves.
struct LiveVoiceOpenAIChannel {
    enum Action: Equatable {
        case report(LiveVoiceV2ProviderEvent)
        /// Reported too, and the model hears whether it arrived.
        case propose(callID: String, LiveVoiceV2ProviderEvent)
        case send(String)
        case replyStarted
        case replyEnded
        case endCall
    }

    let targetRef: String
    let isBot: Bool
    let canPropose: Bool
    private var currentReply: String?
    private var cancelled: [String] = []
    private var seenCalls: Set<String> = []

    init(targetRef: String, isBot: Bool, canPropose: Bool) {
        self.targetRef = targetRef
        self.isBot = isBot
        self.canPropose = canPropose
    }

    private static let maxCancelled = 64
    private var sendTool: String { isBot ? "delegate_to_thread" : "steer_current_thread" }

    func opened() -> [Action] {
        func tool(_ name: String, _ description: String, _ properties: [String: Any] = [:], required: [String] = []) -> [String: Any] {
            var parameters: [String: Any] = ["type": "object", "properties": properties]
            if !required.isEmpty { parameters["required"] = required }
            return ["type": "function", "name": name, "description": description, "parameters": parameters]
        }
        var tools: [[String: Any]] = []
        if canPropose {
            tools.append(tool(
                sendTool,
                isBot
                    ? "Propose sending a message only to this bot's own chat; the bot delegates other work from there (requires explicit user confirmation)."
                    : "Propose sending a follow-up instruction to the current thread (requires explicit user confirmation card before dispatch).",
                ["text": ["type": "string"]], required: ["text"]
            ))
        }
        if isBot { tools.append(tool("stay_silent", "Remain silent when an async workspace update requires no spoken reply.")) }
        tools.append(tool("end_call", "End the active Live Voice call after saying goodbye.", ["reason": ["type": "string"]]))
        return [Self.event(["type": "session.update", "session": ["type": "realtime", "tools": tools, "tool_choice": "auto"]])]
    }

    mutating func receive(_ raw: String) -> [Action] {
        guard let event = LiveGoatCoreClientProjections.parseJSONObject(raw), let type = event["type"] as? String else { return [] }
        switch type {
        case "response.audio_transcript.delta", "response.output_audio_transcript.delta": return words(event, .assistant, isFinal: false)
        case "response.audio_transcript.done", "response.output_audio_transcript.done": return words(event, .assistant, isFinal: true)
        case "conversation.item.input_audio_transcription.delta": return words(event, .user, isFinal: false)
        case "conversation.item.input_audio_transcription.completed": return words(event, .user, isFinal: true)
        case "input_audio_buffer.speech_started": return Self.id(event["item_id"]).map { [.report(.speechStart(itemID: $0))] } ?? []
        case "input_audio_buffer.speech_stopped": return Self.id(event["item_id"]).map { [.report(.speechEnd(itemID: $0))] } ?? []
        case "response.created":
            if let id = Self.id((event["response"] as? [String: Any])?["id"]) { currentReply = id }
            return [.replyStarted]
        case "output_audio_buffer.cleared":
            if let id = Self.id(event["response_id"]) ?? currentReply { markCancelled(id) }
            return []
        case "response.done":
            let response = event["response"] as? [String: Any]
            let id = Self.id(response?["id"])
            if let id, ["cancelled", "failed"].contains(response?["status"] as? String) { markCancelled(id) }
            // The end of an earlier reply says nothing about the one that plays now.
            guard id == nil || id == currentReply else { return [] }
            currentReply = nil
            return [.replyEnded]
        case "response.function_call_arguments.done": return call(event)
        default: return []
        }
    }

    /// Stops the reply that is playing. Its late words never reach the screen.
    mutating func cancelReply() -> [Action] {
        currentReply.map { markCancelled($0) }
        return [Self.event(["type": "response.cancel"]), Self.event(["type": "output_audio_buffer.clear"])]
    }

    /// Typed text as the person's own message. The provider does not transcribe it, so it is reported here.
    static func typed(_ text: String, itemID: String) -> [Action] {
        [
            event(["type": "conversation.item.create", "item": [
                "type": "message", "role": "user", "content": [["type": "input_text", "text": text]],
            ]]),
            event(["type": "response.create"]),
            .report(.final(itemID: itemID, responseID: nil, role: .user, text: text)),
        ]
    }

    static func toolOutput(callID: String, _ output: [String: Any], asksForReply: Bool = true) -> [Action] {
        let result = event(["type": "conversation.item.create", "item": [
            "type": "function_call_output", "call_id": callID, "output": LiveGoatCoreClientProjections.encodeJSON(output),
        ]])
        return asksForReply ? [result, event(["type": "response.create"])] : [result]
    }

    static func proposalOutput(callID: String, arrived: Bool) -> [Action] {
        toolOutput(callID: callID, arrived ? ["ok": true, "status": "waiting_for_on_screen_approval"] : ["ok": false, "error": "not_connected"])
    }

    private func words(_ event: [String: Any], _ role: LiveVoiceV2Role, isFinal: Bool) -> [Action] {
        let response = Self.id(event["response_id"])
        if let response, cancelled.contains(response) { return [] }
        // The computer refuses assistant words without the reply they belong to.
        guard let item = Self.id(event["item_id"]) ?? response, role == .user || response != nil else { return [] }
        let text = Self.bounded(event[isFinal ? "transcript" : "delta"] as? String ?? "")
        if isFinal { return [.report(.final(itemID: item, responseID: response, role: role, text: text))] }
        return text.isEmpty ? [] : [.report(.delta(itemID: item, responseID: response, role: role, text: text))]
    }

    private mutating func call(_ event: [String: Any]) -> [Action] {
        guard let callID = Self.id(event["call_id"]), let name = event["name"] as? String, seenCalls.insert(callID).inserted else { return [] }
        let arguments = (event["arguments"] as? String).flatMap(LiveGoatCoreClientProjections.parseJSONObject) ?? [:]
        switch name {
        case "end_call": return Self.toolOutput(callID: callID, ["ok": true], asksForReply: false) + [.endCall]
        case "stay_silent": return Self.toolOutput(callID: callID, ["ok": true], asksForReply: false)
        case sendTool where canPropose:
            let goal = (arguments["text"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            guard !goal.isEmpty else { return Self.toolOutput(callID: callID, ["ok": false, "error": "text_required"]) }
            // The computer refuses a longer request (dispatch.rs prepare).
            guard goal.unicodeScalars.count <= 240, goal.split(separator: "\n", omittingEmptySubsequences: false).count <= 5,
                  !goal.unicodeScalars.contains("\r") else {
                return Self.toolOutput(callID: callID, [
                    "ok": false, "error": "request_too_long", "detail": "Keep the request to at most 240 characters and five lines.",
                ])
            }
            return [.propose(callID: callID, .toolProposal(callID: callID, targetRef: targetRef, goal: goal))]
        default: return Self.toolOutput(callID: callID, ["ok": false, "error": "not_available_in_this_call"])
        }
    }

    private mutating func markCancelled(_ id: String) {
        guard !cancelled.contains(id) else { return }
        cancelled.append(id)
        if cancelled.count > Self.maxCancelled { cancelled.removeFirst() }
    }

    private static func event(_ payload: [String: Any]) -> Action { .send(LiveGoatCoreClientProjections.encodeJSON(payload)) }
    /// The computer takes at most this many characters of one text.
    static func bounded(_ text: String) -> String {
        text.unicodeScalars.count <= LiveVoiceV2Wire.maxTextScalars
            ? text : String(String.UnicodeScalarView(text.unicodeScalars.prefix(LiveVoiceV2Wire.maxTextScalars)))
    }
    private static func id(_ value: Any?) -> String? {
        guard let text = value as? String, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              text.unicodeScalars.count <= LiveVoiceV2Wire.maxIdScalars else { return nil }
        return text
    }
}
