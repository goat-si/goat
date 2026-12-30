import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The references of a message on their way to the host. The rules are in the shared core (`composer_subagent_ffi/context_wire.rs`).
/// This adds what a link cannot carry and only the app knows: the machine and bot of a thread, and the address of a tab.
enum ComposerContextWire {
    struct Prepared {
        let text: String
        let contextRecords: [[String: Any]]
    }

    typealias MachineOfThread = (_ rawThreadID: String) -> FfiWireMachineRef?

    /// The text and records the host gets for a draft. `target` is the machine the message goes to. `records` go out when a link names
    /// them, or always when they say so. Throws instead of sending a link the agent cannot read.
    static func prepare(
        _ text: String, for path: FfiComposerSendPath = .sendInput, target: String? = nil, records: [FfiComposerContextRecordInput] = [],
        threads: ComposerThreadMentionRegistry = .shared, tabs: ComposerTabMentionRegistry = .shared, machineOfThread: MachineOfThread? = nil
    ) throws -> Prepared {
        let target = target?.trimmedNonEmpty
        let machineOf = machineOfThread ?? { id in
            threads.lookup(rawThreadID: id).flatMap { known in known.machineID.flatMap { machine($0, name: known.machineName, target: target) } }
        }
        let linked = !text.contains("](") ? [] : composerContextLinks(text: text).compactMap(\.record).compactMap { link in
            known(link, target: target, threads: threads, tabs: tabs, machineOf: machineOf)
        }
        do {
            let message = try composerPrepareMessageForSend(
                sendPath: path, text: text, records: records + linked,
                options: FfiComposerSendSerializeOptions(
                    structuredRecords: true, keepThreadLinks: path == .startThread || path == .goatBotSend, targetEnvironmentId: target
                )
            )
            return Prepared(text: message.text, contextRecords: LiveGoatCoreClientProjections.parseJSONArray(message.contextRecordsJson))
        } catch is FfiComposerContextError {
            #if canImport(GoatClientCore)
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText(
                "The references in this message could not be prepared, so it was not sent.", ko: "메시지의 참조를 준비하지 못해 보내지 않았습니다."
            ))
            #else
            throw GoatCoreError.coreBindingNotAttached(operation: "composer_prepare_message_for_send")
            #endif
        }
    }

    /// The machine to name for a thread. Nil when that is the target, or when the host would refuse its id.
    static func machine(_ nodeID: String, name: String?, target: String?) -> FfiWireMachineRef? {
        guard MobileWireRoutingBridge.isValidHostEnvironmentID(nodeID.trimmingCharacters(in: .whitespacesAndNewlines)) else { return nil }
        return composerRemoteMachineRef(nodeId: nodeID, name: name, targetEnvironmentId: target)
    }

    /// The records a queued message was prepared with.
    static func records(_ wire: Any?) throws -> [FfiComposerContextRecordInput] {
        guard let rows = wire as? [[String: Any]], !rows.isEmpty else { return [] }
        let data = try JSONSerialization.data(withJSONObject: rows)
        return try composerDecodeContextRecords(json: String(decoding: data, as: UTF8.self))
    }

    /// A message as a title: every reference by its name.
    static func titleText(_ text: String) -> String {
        composerContextPlainText(text: ThreadUserMessageText.replacingApps(in: ThreadUserMessageText.draft(text)) { $0 })
    }

    struct UTF16Span { let start: Int; let end: Int }

    /// The closed code fences and code spans of a text, in which a link is an example.
    static func codeRanges(in text: String) -> [UTF16Span] {
        guard text.contains("`") || text.contains("~~~") else { return [] }
        return composerClosedCodeRanges(text: text).map { UTF16Span(start: Int($0.start), end: Int($0.end)) }
    }

    /// The record of a link with what the app knows about its target. Nil for a tab whose address is gone.
    private static func known(
        _ link: FfiComposerContextRecordInput, target: String?, threads: ComposerThreadMentionRegistry, tabs: ComposerTabMentionRegistry,
        machineOf: MachineOfThread
    ) -> FfiComposerContextRecordInput? {
        var record = link
        switch link.kind {
        case .thread:
            let entry = threads.lookup(rawThreadID: link.primaryId)
            if let node = link.machineNodeId {
                record.machineName = entry?.machineID == node ? entry?.machineName : nil
            } else if target != nil, let machine = machineOf(link.primaryId) {
                record.machineNodeId = machine.nodeId
                record.machineName = machine.name
            }
            if link.label?.trimmedNonEmpty == nil { record.label = entry?.title.trimmedNonEmpty ?? GoatThreadTitle.untitled }
            if let bot = entry?.bot {
                let named = botChatContextRecord(botId: bot.botID, name: bot.name, chatThreadId: link.primaryId)
                (record.botId, record.botName) = (named.botId, named.botName)
            }
            return record
        case .tab:
            guard let tab = tabs.lookup(link.mentionId) else { return nil }
            (record.primaryId, record.label, record.url) = (tab.tabID, tab.title.trimmedNonEmpty ?? tab.url, tab.url)
            return record
        default:
            return record
        }
    }
}
