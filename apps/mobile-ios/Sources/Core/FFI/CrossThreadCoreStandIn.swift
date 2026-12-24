#if canImport(GoatClientCore)
import GoatClientCore
#else
import Foundation

// Stands in for `cross_thread_ffi.rs` where the Rust core is not linked, which is only `swift test` on a Mac. The app never
// compiles this part. It has the generated names, and covers what the app passes in: one item per call, no sender labels, and
// no redaction of a call's own text. The Rust tests own the full rules.

struct FfiTurnThreadItemInput {
    var runId: String?
    var itemId: String
    var itemType: String
    var status: String?
    var toolName: String?
    var inputJson: String?
    var outputJson: String?
    var outputOmitted: Bool
    var targetThreadId: String?
    var title: String?
    var targetModel: String?
    var targetProviderInstanceId: String?
    var targetMachineName: String?
    var targetMachineNodeId: String?
    var launchedVia: String?
}

enum FfiTurnThreadCardVia { case launch, send }

struct FfiTurnThreadTarget {
    var threadId: String
    var title: String?
    var via = FfiTurnThreadCardVia.launch
    var isSubagent = false
    var host: String?
    var nodeId: String?
    var placed: Bool
    var sourceItemId: String?
    var modelLabel: String?
    var targetBotId: String?
    var targetBotName: String?
    var targetIsBot = false
    var messagePreview: String?
}

struct FfiFeedThreadName {
    var threadId: String
    var title: String?
    var host: String?
    var nodeId: String?
}

enum FfiCrossThreadFeedEntry {
    case item(item: FfiTurnThreadItemInput)
    case name(name: FfiFeedThreadName)
}

struct FfiAddressableBot { var botId, name: String }
struct FfiKoreanAddress { var name, particle: String }
struct FfiComposerContextRecordInput {
    var mentionId, primaryId: String
    var label, botId, botName: String?
}

enum FfiTypedBotAddress {
    case stayInChat
    case bot(botId: String, name: String, text: String)
    case unknown(handle: String)
    case ambiguous(handle: String)
}

private typealias Object = [String: Any]

private func trimmed(_ value: Any?) -> String? {
    guard let text = (value as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else { return nil }
    return text
}

// MARK: - The threads a turn reached

func collectCrossThreadTargets(entries: [FfiCrossThreadFeedEntry]) -> [FfiTurnThreadTarget] {
    entries.flatMap { entry -> [FfiTurnThreadTarget] in
        guard case .item(let item) = entry else { return [] }
        return item.itemType == "thread_created" ? createdTarget(item) : calledTargets(item)
    }
}

private func createdTarget(_ item: FfiTurnThreadItemInput) -> [FfiTurnThreadTarget] {
    guard let id = trimmed(item.targetThreadId) else { return [] }
    let host = trimmed(item.targetMachineName), node = trimmed(item.targetMachineNodeId)
    return [FfiTurnThreadTarget(
        threadId: id, title: trimmed(item.title), isSubagent: trimmed(item.launchedVia) == "delegate_task", host: host, nodeId: node,
        placed: host != nil || node != nil, modelLabel: trimmed(item.targetModel)
    )]
}

private func object(_ value: Any?, depth: Int = 0) -> Object? {
    guard depth <= 4 else { return nil }
    if let text = value as? String {
        return object(try? JSONSerialization.jsonObject(with: Data(text.utf8), options: .fragmentsAllowed), depth: depth + 1)
    }
    guard let map = value as? Object else { return nil }
    if let inner = map["structuredContent"] as? Object { return object(inner, depth: depth + 1) }
    if map["status"] as? String == "ok", let inner = map["value"] { return object(inner, depth: depth + 1) }
    if let content = map["content"] as? [Object] { return object(content.first?["text"], depth: depth + 1) }
    return map
}

private func tool(_ raw: String) -> String? {
    var name = raw.lowercased().replacingOccurrences(of: ".", with: "_")
    if name.hasPrefix("run ") { name.removeFirst(4) }
    let tools = ["thread_launch", "create_threads", "thread_create_many", "ssh_thread_launch", "delegate_task", "task_create",
                 "thread_start", "thread_send", "call"]
    while !tools.contains(name) {
        guard let server = name.range(
            of: #"^(mcp__|mcp_|mcp-)?(goat[_-]?direct|goat|t3[_-]?code|t3)(__| · |[_:/ -])"#, options: .regularExpression
        ) else { return nil }
        name.removeSubrange(server)
    }
    return name
}

private func calledTargets(_ item: FfiTurnThreadItemInput) -> [FfiTurnThreadTarget] {
    guard var name = item.toolName.flatMap(tool), let result = object(item.outputJson) else { return [] }
    var args = item.inputJson.flatMap { try? JSONSerialization.jsonObject(with: Data($0.utf8)) as? Object } ?? [:]
    if name == "call" {
        guard let path = trimmed(args["path"]) ?? trimmed(args["name"]) ?? trimmed(args["tool"]), let inner = tool(path) else { return [] }
        name = inner
        let own = args["args"] ?? args["arguments"]
        args = own as? Object ?? (own as? String).flatMap { try? JSONSerialization.jsonObject(with: Data($0.utf8)) as? Object } ?? [:]
    }
    let isSend = name == "thread_send"
    let records = result["threads"] as? [Object] ?? [result]
    let asked = args["target"] as? Object
    return records.compactMap { record in
        guard let id = trimmed(record["threadId"]) ?? trimmed((record["thread"] as? Object)?["threadId"]) else { return nil }
        let node = trimmed(record["peerNodeId"])
        let own = trimmed(record["title"])
        var target = FfiTurnThreadTarget(
            threadId: id, title: isSend || records.count > 1 ? own : trimmed(args["title"]) ?? own, via: isSend ? .send : .launch,
            isSubagent: ["delegate_task", "task_create", "thread_start"].contains(name),
            host: isSend || node != nil ? trimmed(record["host"]) ?? trimmed(args["host"]) ?? trimmed(asked?["host"]) : nil,
            nodeId: node, placed: !item.outputOmitted, sourceItemId: item.outputOmitted ? item.itemId : nil,
            modelLabel: trimmed(record["model"]) ?? trimmed(args["model"])
                ?? trimmed((args["modelSelection"] as? Object)?["model"]) ?? trimmed(asked?["model"])
        )
        guard isSend else { return target }
        target.messagePreview = (trimmed(record["messagePreview"]) ?? trimmed(args["text"]) ?? trimmed(args["message"])).flatMap(preview)
        let kind = trimmed(record["threadKind"]) ?? trimmed(record["targetKind"])
        guard kind == nil || kind == "bot" else { return target }
        target.targetBotId = trimmed(record["botId"]) ?? trimmed(record["targetBotId"])
        target.targetBotName = trimmed(record["botName"]) ?? trimmed(record["targetBotName"])
        target.targetIsBot = kind != nil || target.targetBotId != nil
        return target
    }
}

private func preview(_ text: String) -> String? {
    let line = text.unicodeScalars.split { $0.properties.isWhitespace || CharacterSet.controlCharacters.contains($0) }
        .map(String.init).joined(separator: " ")
    guard line.unicodeScalars.count > 160 else { return line.isEmpty ? nil : line }
    return String(line.unicodeScalars.prefix(159)).trimmingCharacters(in: CharacterSet(charactersIn: " \u{200D}")) + "…"
}

// MARK: - Titles by machine and thread

final class FeedThreadTitleIndexHandle: Sendable {
    private struct Place: Equatable {
        let host, node: String?

        /// Nil when it cannot be told.
        func isSame(as other: Place) -> Bool? {
            if let node, let theirs = other.node { return node == theirs }
            if let host, let theirs = other.host { return host == theirs }
            return nil
        }
    }

    private let names: [String: [(place: Place, title: String)]]

    init(entries: [FfiCrossThreadFeedEntry]) {
        var names: [String: [(place: Place, title: String)]] = [:]
        for case .name(let name) in entries {
            guard let title = trimmed(name.title), title != name.threadId else { continue }
            names[name.threadId, default: []].append((Place(host: name.host?.lowercased(), node: name.nodeId), title))
        }
        self.names = names
    }

    func titleOf(threadId: String, host: String?, nodeId: String?) -> String? {
        let asked = Place(host: host?.lowercased(), node: nodeId), held = names[threadId] ?? []
        let isMixed = held.contains { one in
            one.place.isSame(as: asked) == false || held.contains { one.place.isSame(as: $0.place) == false }
        }
        return held.last { !isMixed || $0.place.isSame(as: asked) == true }?.title
    }
}

// MARK: - The bot a typed name means

private func split(_ text: String, _ particles: [String], _ contractions: [String]) -> FfiKoreanAddress? {
    let endings = particles.flatMap { base in ["만", "도", "는"].map { base + $0 } } + particles + contractions
    guard let ending = endings.first(where: text.hasSuffix), trimmed(String(text.dropLast(ending.count))) != nil else { return nil }
    return FfiKoreanAddress(name: String(text.dropLast(ending.count)), particle: ending)
}

func koreanAddress(text: String) -> FfiKoreanAddress? {
    split(text.precomposedStringWithCanonicalMapping, ["에게", "한테", "께"], ["에겐", "한텐"])
}

func formatBotHandle(name: String, botId: String) -> String {
    func clean(_ text: String) -> String {
        text.precomposedStringWithCanonicalMapping.split(whereSeparator: \.isWhitespace).joined(separator: "-")
            .filter { $0.isLetter || $0.isNumber || $0 == "_" || $0 == "-" }.split(separator: "-").joined(separator: "-")
    }
    return [clean(name), clean(rawID(botId)), "bot"].first { !$0.isEmpty } ?? "bot"
}

private func rawID(_ id: String) -> String { id.range(of: "::").map { String(id[$0.upperBound...]) } ?? id }

private func key(_ text: String) -> String {
    String(text.precomposedStringWithCanonicalMapping.trimmingCharacters(in: .whitespacesAndNewlines).drop { $0 == "@" })
        .lowercased().split(whereSeparator: \.isWhitespace).joined(separator: " ")
}

/// The bots of the first tier that has any: by name, by handle, by id, by id without the machine.
private func called(_ name: String, _ bots: [FfiAddressableBot]) -> [FfiAddressableBot] {
    let tiers: [(FfiAddressableBot) -> String] = [
        { $0.name }, { formatBotHandle(name: $0.name, botId: $0.botId) }, { $0.botId }, { rawID($0.botId) },
    ]
    return name.isEmpty ? [] : tiers.lazy.map { tier in bots.filter { key(tier($0)) == name } }.first { !$0.isEmpty } ?? []
}

private func addressed(_ name: String, _ bots: [FfiAddressableBot]) -> [FfiAddressableBot] {
    let own = called(name, bots)
    return own.isEmpty ? koreanAddress(text: name).map { called(key($0.name), bots) } ?? [] : own
}

func findAddressedBot(handle: String, bots: [FfiAddressableBot]) -> FfiAddressableBot? {
    let found = addressed(key(handle), bots)
    return found.count == 1 ? found[0] : nil
}

func readTypedBotAddress(text: String, bots: [FfiAddressableBot], currentBotId: String?, otherNames: [String]) -> FfiTypedBotAddress {
    func isHandle(_ char: Character) -> Bool { char.isLetter || char.isNumber || char == "_" || char == "-" }
    let start = text.drop(while: \.isWhitespace)
    guard start.first == "@", let first = start.dropFirst().first, isHandle(first) else { return .stayInChat }
    let rest = start.dropFirst(), line = rest.prefix { !$0.isNewline }.prefix(256)
    let marks: Set<Character> = [",", ":", ";", "!", "?", "、", "。", "，", "：", "；", "！", "？", "…"]
    let ends = line.indices.filter { at in
        let next = rest.index(after: at)
        return line[at].isWhitespace || marks.contains(line[at]) || line[at] == "." && (next == rest.endIndex || rest[next].isWhitespace)
    } + [line.endIndex]
    for end in ends.reversed() {
        let name = key(String(rest[..<end])), found = addressed(name, bots)
        if found.count > 1 { return .ambiguous(handle: "@" + rest[..<end].trimmingCharacters(in: .whitespaces)) }
        if let bot = found.first {
            if let currentBotId, rawID(currentBotId) == rawID(bot.botId) { return .stayInChat }
            let body = rest[end...].drop { marks.contains($0) || $0 == "." }.drop { $0.isWhitespace || $0 == "," || $0 == ":" }
            return .bot(botId: bot.botId, name: trimmed(bot.name) ?? bot.botId, text: String(body))
        }
        // "@GOAT에게서 받은 파일" talks about the bot.
        if let from = split(name, ["에게서", "한테서"], ["에게선", "한테선"]), !called(from.name, bots).isEmpty { return .stayInChat }
    }
    let handle = rest.prefix(while: isHandle)
    if let next = rest[handle.endIndex...].first, !next.isWhitespace, next != ",", next != ":" { return .stayInChat }
    if otherNames.contains(where: { key($0).replacingOccurrences(of: " ", with: "-") == key(String(handle)) }) { return .stayInChat }
    return .unknown(handle: "@" + handle)
}

func botMentionAliases(query: String, name: String, botId: String) -> [String] {
    let handle = formatBotHandle(name: name, botId: botId)
    let particle = koreanAddress(text: query.trimmingCharacters(in: .whitespacesAndNewlines))?.particle
    let forms = [handle] + (particle.map { [name + $0, handle + $0] } ?? [])
    return forms.enumerated().filter { $0.element != name && forms.firstIndex(of: $0.element) == $0.offset }.map(\.element)
}

func botChatContextRecord(botId: String, name: String, chatThreadId: String) -> FfiComposerContextRecordInput {
    let bot = rawID(botId), label = trimmed(name) ?? bot
    return FfiComposerContextRecordInput(mentionId: "thr_\(chatThreadId)", primaryId: chatThreadId, label: label, botId: bot, botName: label)
}

func botRecipientContextRecord(botId: String, name: String) -> FfiComposerContextRecordInput {
    FfiComposerContextRecordInput(mentionId: "bot-target", primaryId: rawID(botId), label: trimmed(name) ?? rawID(botId))
}
#endif
