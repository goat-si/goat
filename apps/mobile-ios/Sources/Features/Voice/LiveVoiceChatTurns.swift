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
    }
    var lines: [Line]
    var isRunning: Bool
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
    convenience init?(client: any GoatCoreLiveVoiceProviding) {
        guard let core = client as? any GoatCoreClientProtocol else { return nil }
        self.init(chat: { target in
            guard let bot = target.botID else { return Self.thread(target, core) }
            return (core as? any GoatBotClientCalls).map { Self.bot(bot, target, $0) }
        })
    }

    func reply(
        to text: String, in target: LiveVoiceV2Target, onPartial: @escaping @MainActor (String) -> Void
    ) async throws -> String? {
        guard let chat = chat(target) else { throw LiveVoiceV2Error.environmentOffline }
        let before = Set(try await chat.load().lines.map(\.id))
        try Task.checkCancellation()
        let sentID = try await chat.send(text)
        var idleSince = now()
        var wasSeen = false, wasRunning = false
        var shown = ""
        while true {
            try Task.checkCancellation()
            // One missed read is no reason to hang up: the connection may be coming back.
            if let view = try? await chat.load() {
                let fresh = view.lines.filter { !before.contains($0.id) }
                let start = fresh.firstIndex { $0.author == .person && ($0.id == sentID || $0.text == text) }
                wasSeen = wasSeen || start != nil
                if view.isRunning { idleSince = now() }
                if wasSeen {
                    // A long run can push the message off the page that is read. What is new then still follows it.
                    let after = start.map { fresh[($0 + 1)...] } ?? fresh[...]
                    let mine = after.prefix { $0.author == .assistant }
                    let isOver = mine.count < after.count
                    let answer = mine.last { !$0.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
                    if let answer, answer.text != shown {
                        shown = answer.text
                        onPartial(shown)
                    }
                    wasRunning = wasRunning || view.isRunning
                    if isOver || !view.isRunning {
                        if let answer, isOver || !answer.isStreaming { return answer.text }
                        if wasRunning || isOver { return nil }
                    }
                }
            }
            if now().timeIntervalSince(idleSince) > Self.patience { return nil }
            try await pause(target)
        }
    }

    private static func thread(_ target: LiveVoiceV2Target, _ core: any GoatCoreClientProtocol) -> Chat {
        let id = HostScopedThreadID.format(environmentID: target.environmentID, threadID: target.threadID)
        return Chat(
            load: {
                let detail = try await core.loadThreadDetail(threadID: id, machineID: target.environmentID)
                let isRunning = switch detail.runState.phase {
                case .preparing, .starting, .running: true
                default: detail.isStreamingActive || detail.feed?.latestRun?.isUnsettled == true
                }
                return LiveVoiceChatView(lines: detail.messages.compactMap { message in
                    switch message.role {
                    case .user: .init(id: message.id, author: .person, text: message.body)
                    case .assistant: .init(id: message.id, author: .assistant, text: message.body, isStreaming: message.isStreaming)
                    case .tool, .system: nil
                    }
                }, isRunning: isRunning)
            },
            send: { text in
                try await core.dispatchMessage(
                    threadID: id, text: text, attachments: [], configuration: nil, dispatchMode: .queue
                ).message.id
            }
        )
    }

    private static func bot(_ botID: String, _ target: LiveVoiceV2Target, _ calls: any GoatBotClientCalls) -> Chat {
        let id = HostScopedThreadID.format(environmentID: target.environmentID, threadID: botID)
        return Chat(
            load: {
                let chat = try await calls.goatBotLoadChat(botID: id, chatID: target.threadID)
                return LiveVoiceChatView(lines: chat.rows.compactMap { row in
                    switch row.kind {
                    case .user: .init(id: row.id, author: .person, text: row.text)
                    // What the bot says on its own is no answer to this call.
                    case .bot where !row.isProactive: .init(id: row.id, author: .assistant, text: row.text, isStreaming: row.isStreaming)
                    default: nil
                    }
                }, isRunning: chat.turnRunning)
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
