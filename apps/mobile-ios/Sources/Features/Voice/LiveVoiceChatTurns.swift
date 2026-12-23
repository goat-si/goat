import AVFoundation
import Foundation
import NaturalLanguage

/// Takes one spoken sentence to the chat and brings back the answer (RN sendUtterance, liveReply.ts).
@MainActor
protocol LiveVoiceChatTurning: AnyObject {
    /// Nil when the chat finished without an answer in words. onPartial gets the whole answer so far.
    func reply(to text: String, in target: LiveVoiceV2Target, onPartial: @escaping @MainActor (String) -> Void) async throws -> String?
}

/// A chat as a voice call needs it.
struct LiveVoiceChatView: Equatable, Sendable {
    struct Line: Equatable, Sendable {
        enum Author: Equatable, Sendable { case person, assistant }
        let id: String
        let author: Author
        let text: String
        var isStreaming = false
        /// The turn that wrote it, when the chat says so.
        var runID: String?
    }
    var lines: [Line]
    var isRunning: Bool
    /// The turn that runs now or ran last.
    var latestRunID: String?
    /// Messages the computer holds back until the running turn ends. They are listed already.
    var waitingIDs: Set<String> = []
}

/// Finds the answer to one message in a chat that others may use too. A message to a busy chat is listed at once and waits for its
/// turn, so its place in the list does not say what answers it.
struct LiveVoiceAnswerReading {
    var sentID: String?
    private(set) var answer: String?
    /// The computer holds the message back until the running turn ends.
    private(set) var isWaiting = false
    private let question: String
    private let before: Set<String>
    /// Turns and lines that belong to somebody else.
    private var otherRuns: Set<String>
    private var otherLines: Set<String> = []
    private var ownRun: String?
    /// The row of the text being written has the same name in every turn, so its name says nothing about whose it is.
    private static let liveRow = "streaming-tail"
    private var wasSeen = false
    private var wasRunning = false

    init(question: String, before: LiveVoiceChatView) {
        self.question = question
        self.before = Set(before.lines.map(\.id)).subtracting([Self.liveRow])
        otherRuns = Set(before.lines.compactMap(\.runID) + [before.latestRunID].compactMap { $0 })
    }

    /// True once the message had its turn and that turn is over.
    mutating func read(_ view: LiveVoiceChatView) -> Bool {
        let fresh = view.lines.filter { !before.contains($0.id) }
        let start = fresh.firstIndex { $0.author == .person && ($0.id == sentID || $0.text == question) }
        wasSeen = wasSeen || start != nil
        guard wasSeen else { return false }
        // A bot's send names no message. Its row does, and the name still counts when a long turn pushed the row off the page.
        if let start { sentID = fresh[start].id }
        isWaiting = sentID.map(view.waitingIDs.contains) ?? false
        guard !isWaiting else {
            // Whatever is written now answers an earlier message.
            otherLines.formUnion(fresh.lazy.filter { $0.author == .assistant && $0.id != Self.liveRow }.map(\.id))
            otherRuns.formUnion(fresh.lazy.filter { $0.author == .assistant }.compactMap(\.runID) + [view.latestRunID].compactMap { $0 })
            return false
        }
        wasRunning = wasRunning || view.isRunning
        // A long run can push the message off the page that is read. What is new then still follows it.
        let later = start.map { fresh[($0 + 1)...] } ?? fresh[...]
        let next = later.firstIndex { $0.author == .person && !view.waitingIDs.contains($0.id) }
        var own = (next.map { later[..<$0] } ?? later).filter(isOwn)
        if next != nil, own.isEmpty, let ownRun { own = later.filter { $0.runID == ownRun } }
        let last = own.last { !$0.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
        if let last {
            answer = last.text
            if next == nil { ownRun = last.runID ?? ownRun }
        }
        // The turn of a later message began, so this one's is over.
        if next != nil { return true }
        return !view.isRunning && (last.map { !$0.isStreaming } ?? wasRunning)
    }

    private func isOwn(_ line: LiveVoiceChatView.Line) -> Bool {
        line.author == .assistant && !otherLines.contains(line.id) && !(line.runID.map(otherRuns.contains) ?? false)
    }
}

/// Sends through the same calls as the composers of threads and bots, and reads the answer from the chat itself.
@MainActor
final class LiveVoiceChatTurns: LiveVoiceChatTurning {
    struct Chat {
        let load: @MainActor () async throws -> LiveVoiceChatView
        /// The host's id of the message, when it says one.
        let send: @MainActor (String) async throws -> String?
    }

    private let chat: @MainActor (LiveVoiceV2Target) -> Chat?
    private let pause: @MainActor (LiveVoiceV2Target) async throws -> Void
    private let now: @MainActor () -> Date
    /// How long a sent message may stay without any sign of work. A running turn has no limit (RN waitForProjection).
    static let patience: TimeInterval = 180

    init(
        chat: @escaping @MainActor (LiveVoiceV2Target) -> Chat?,
        pause: @escaping @MainActor (LiveVoiceV2Target) async throws -> Void = LiveVoiceChatTurns.untilTheChatChanges,
        now: @escaping @MainActor () -> Date = { Date() }
    ) {
        self.chat = chat
        self.pause = pause
        self.now = now
    }

    /// Nil for a client without chats. Every client of the shipping app has them.
    convenience init?(
        client: any GoatCoreLiveVoiceProviding,
        pause: @escaping @MainActor (LiveVoiceV2Target) async throws -> Void = LiveVoiceChatTurns.untilTheChatChanges
    ) {
        guard let core = client as? any GoatCoreClientProtocol else { return nil }
        self.init(chat: { target in
            guard let bot = target.botID else { return Self.thread(target, core) }
            return (core as? any GoatBotClientCalls).map { Self.bot(bot, target, $0, core) }
        }, pause: pause)
    }

    func reply(
        to text: String, in target: LiveVoiceV2Target, onPartial: @escaping @MainActor (String) -> Void
    ) async throws -> String? {
        guard let chat = chat(target) else { throw LiveVoiceV2Error.environmentOffline }
        let before = try await chat.load()
        try Task.checkCancellation()
        var reading = LiveVoiceAnswerReading(question: text, before: before)
        reading.sentID = try await chat.send(text)
        var idleSince = now()
        var shown = ""
        while true {
            try Task.checkCancellation()
            // One missed read is no reason to hang up: the connection may be coming back.
            if let view = try? await chat.load() {
                let isOver = reading.read(view)
                if view.isRunning || reading.isWaiting { idleSince = now() }
                if let answer = reading.answer, answer != shown {
                    shown = answer
                    onPartial(answer)
                }
                if isOver { return reading.answer }
            }
            if now().timeIntervalSince(idleSince) > Self.patience { return nil }
            try await pause(target)
        }
    }

    private static func thread(_ target: LiveVoiceV2Target, _ core: any GoatCoreClientProtocol) -> Chat {
        let id = HostScopedThreadID.format(environmentID: target.environmentID, threadID: target.threadID)
        return Chat(
            load: { view(of: try await core.loadThreadDetail(threadID: id, machineID: target.environmentID)) },
            send: { text in
                try await core.dispatchMessage(
                    threadID: id, text: text, attachments: [], configuration: nil, dispatchMode: .queue
                ).message.id
            }
        )
    }

    private static func view(of detail: ThreadDetailSnapshot) -> LiveVoiceChatView {
        let isRunning = switch detail.runState.phase {
        case .preparing, .starting, .running: true
        default: detail.isStreamingActive || detail.feed?.latestRun?.isUnsettled == true
        }
        let runs = Dictionary((detail.feed?.entries ?? []).compactMap { entry -> (String, String)? in
            guard case .message(let message) = entry, let runID = message.runID else { return nil }
            return (message.id, runID)
        }, uniquingKeysWith: { first, _ in first })
        return LiveVoiceChatView(lines: detail.messages.compactMap { message in
            switch message.role {
            case .user: .init(id: message.id, author: .person, text: message.body, runID: runs[message.id])
            case .assistant: .init(
                id: message.id, author: .assistant, text: message.body, isStreaming: message.isStreaming, runID: runs[message.id]
            )
            case .tool, .system: nil
            }
        }, isRunning: isRunning, latestRunID: detail.feed?.latestRun?.runID, waitingIDs: Set(detail.hostQueuedInputs.map(\.inputID)))
    }

    /// The bot's page says what the bot told the person. It holds the newest lines only, so in a long turn it no longer knows that
    /// the turn runs, or whose words are whose. The same chat read as a thread does.
    private static func bot(
        _ botID: String, _ target: LiveVoiceV2Target, _ calls: any GoatBotClientCalls, _ core: any GoatCoreClientProtocol
    ) -> Chat {
        let id = HostScopedThreadID.format(environmentID: target.environmentID, threadID: botID)
        let threadID = HostScopedThreadID.format(environmentID: target.environmentID, threadID: target.threadID)
        return Chat(
            load: {
                // The turn first: words that arrive between the two reads are then never missing from a turn that is over.
                let turn = view(of: try await core.loadThreadDetail(threadID: threadID, machineID: target.environmentID))
                let chat = try await calls.goatBotLoadChat(botID: id, chatID: target.threadID)
                let runs = Dictionary(turn.lines.compactMap { line in
                    line.runID.map { (line.id.replacingOccurrences(of: "user-notified-", with: "user-notified:"), $0) }
                }, uniquingKeysWith: { first, _ in first })
                // A listed message that the newer read no longer holds back has begun its turn.
                let begun = Set(chat.rows.filter { $0.kind == .user && $0.delivery != .queued }.map(\.id))
                return LiveVoiceChatView(lines: chat.rows.compactMap { row in
                    switch row.kind {
                    case .user: .init(id: row.id, author: .person, text: row.text, runID: runs[row.id])
                    // What the bot says on its own is no answer to this call.
                    case .bot where !row.isProactive: .init(
                        id: row.id, author: .assistant, text: row.text, isStreaming: row.isStreaming, runID: runs[row.id]
                    )
                    default: nil
                    }
                }, isRunning: turn.isRunning || chat.turnRunning, latestRunID: turn.latestRunID, waitingIDs: turn.waitingIDs.subtracting(begun))
            },
            send: { text in
                try await calls.goatBotSend(
                    botID: id, chatID: target.threadID, text: text, attachments: [], clientKey: UUID().uuidString
                )
                return nil
            }
        )
    }

    /// The client says when a thread changed. The time limit covers a change it missed.
    static func untilTheChatChanges(_ target: LiveVoiceV2Target) async throws {
        let threadID = target.threadID
        await withTaskGroup(of: Void.self) { group in
            group.addTask {
                for await changed in NotificationCenter.default.notifications(named: .goatLiveThreadDidChange)
                    .map({ $0.userInfo?["rawThreadId"] as? String }) where changed == threadID { return }
            }
            group.addTask { try? await Task.sleep(for: .seconds(3)) }
            await group.next()
            group.cancelAll()
        }
        // Words arrive many times a second, and each read asks the computer for a page.
        try await Task.sleep(for: .milliseconds(300))
    }
}

/// Speaks one answer of a call.
@MainActor
protocol LiveVoiceReplySpeaking: AnyObject {
    /// Returns when the words were spoken or stopped.
    func speak(_ text: String) async
    func stop()
}

/// The phone's own voice, played through the call's audio session so that it follows the call's speaker or earpiece.
@MainActor
final class SystemLiveVoiceReplySpeaker: NSObject, LiveVoiceReplySpeaking, AVSpeechSynthesizerDelegate {
    private lazy var synthesizer: AVSpeechSynthesizer = {
        let made = AVSpeechSynthesizer()
        made.delegate = self
        return made
    }()
    private var speaking: (id: ObjectIdentifier, done: CheckedContinuation<Void, Never>)?

    func speak(_ text: String) async {
        stop()
        let utterance = AVSpeechUtterance(string: text)
        utterance.voice = Self.voice(for: text)
        await withCheckedContinuation { done in
            speaking = (ObjectIdentifier(utterance), done)
            synthesizer.speak(utterance)
        }
    }

    func stop() {
        guard let current = speaking else { return }
        speaking = nil
        synthesizer.stopSpeaking(at: .immediate)
        current.done.resume()
    }

    /// A voice of the text's own language, as Read aloud picks it.
    private static func voice(for text: String) -> AVSpeechSynthesisVoice? {
        guard let language = NLLanguageRecognizer.dominantLanguage(for: String(text.prefix(1_000)))?.rawValue.prefix(2) else { return nil }
        let preferred = AVSpeechSynthesisVoice.currentLanguageCode()
        if preferred.hasPrefix(language) { return AVSpeechSynthesisVoice(language: preferred) }
        return AVSpeechSynthesisVoice.speechVoices().filter { $0.language.hasPrefix(language) }.max { $0.quality.rawValue < $1.quality.rawValue }
    }

    nonisolated func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didFinish utterance: AVSpeechUtterance) { ended(utterance) }
    nonisolated func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didCancel utterance: AVSpeechUtterance) { ended(utterance) }

    private nonisolated func ended(_ utterance: AVSpeechUtterance) {
        let id = ObjectIdentifier(utterance)
        Task { @MainActor in
            guard let current = self.speaking, current.id == id else { return }
            self.speaking = nil
            current.done.resume()
        }
    }
}
