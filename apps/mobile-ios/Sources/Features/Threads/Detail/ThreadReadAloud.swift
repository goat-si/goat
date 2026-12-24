import AVFoundation
import NaturalLanguage
import Observation
import SwiftUI

/// Speaks one text. The seam lets tests run without a voice.
@MainActor
protocol ThreadSpeaking: AnyObject {
    var onEnd: (() -> Void)? { get set }
    func speak(_ text: String)
    func stop()
}

@MainActor
final class SystemThreadSpeaker: NSObject, ThreadSpeaking, AVSpeechSynthesizerDelegate {
    var onEnd: (() -> Void)?
    private let synthesizer = AVSpeechSynthesizer()
    private var current: ObjectIdentifier?

    override init() {
        super.init()
        #if os(iOS)
        // The system runs its own audio session, so a voice call or dictation keeps the app's.
        synthesizer.usesApplicationAudioSession = false
        #endif
        synthesizer.delegate = self
    }

    func speak(_ text: String) {
        synthesizer.stopSpeaking(at: .immediate)
        let utterance = AVSpeechUtterance(string: text)
        utterance.voice = Self.voice(for: text)
        current = ObjectIdentifier(utterance)
        synthesizer.speak(utterance)
    }

    func stop() {
        current = nil
        synthesizer.stopSpeaking(at: .immediate)
    }

    /// A voice of the text's own language. The phone's voice reads Korean text badly when the phone is in English.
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
            // The end of a text that another one replaced says nothing about the new one.
            guard self.current == id else { return }
            self.current = nil
            self.onEnd?()
        }
    }
}

/// Reads a reply aloud (web `ReadAloudButton.tsx`). One at a time in the whole app.
@Observable
@MainActor
final class ThreadReadAloud {
    static let shared = ThreadReadAloud(speaker: SystemThreadSpeaker())

    private(set) var messageID: String?
    @ObservationIgnored private var threadID: String?
    @ObservationIgnored private let speaker: any ThreadSpeaking

    init(speaker: any ThreadSpeaking) {
        self.speaker = speaker
        speaker.onEnd = { [weak self] in self?.clear() }
    }

    /// Starts this message, or stops it when it is the one being read.
    func toggle(messageID: String, threadID: String?, text: String) {
        if self.messageID == messageID, self.threadID == threadID { return stop() }
        let spoken = Self.spokenText(text)
        guard !spoken.isEmpty else { return }
        self.messageID = messageID
        self.threadID = threadID
        speaker.speak(spoken)
    }

    func stop() {
        guard messageID != nil else { return }
        clear()
        speaker.stop()
    }

    /// Leaving a thread ends its reading, and never that of the thread opened after it.
    func stop(threadID: String) {
        if self.threadID == threadID { stop() }
    }

    private func clear() {
        messageID = nil
        threadID = nil
    }

    // MARK: Text

    /// The reply as it is read: no markup, no code, no diagrams and no web addresses.
    static func spokenText(_ markdown: String) -> String {
        MarkdownBlockParser.parseCached(InlineMarkScanner.strip(markdown)).compactMap(spoken).filter { !$0.isEmpty }.joined(separator: "\n")
    }

    private static func spoken(_ block: MarkdownBlock) -> String? {
        switch block {
        case .heading(_, _, let text), .paragraph(_, let text), .blockquote(_, let text): plain(text)
        case .bulletList(_, let items), .orderedList(_, _, let items): items.map(plain).joined(separator: "\n")
        case .nestedBulletList(_, let items): items.map { plain($0.text) }.joined(separator: "\n")
        case .nestedOrderedList(_, let items): items.map { plain($0.text) }.joined(separator: "\n")
        case .table(_, let headers, let rows): ([headers] + rows).map { $0.map(plain).joined(separator: ", ") }.joined(separator: "\n")
        case .details(_, let summary, let body, _): [plain(summary), spokenText(body)].joined(separator: "\n")
        case .codeBlock, .mathBlock, .horizontalRule: nil
        }
    }

    private static func plain(_ text: String) -> String {
        let options = AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        let read = (try? AttributedString(markdown: text, options: options)).map { String($0.characters) } ?? text
        return read.replacing(/https?:\/\/\S+/, with: "").trimmingCharacters(in: .whitespacesAndNewlines)
    }
}

/// Under the reply being read, so that stopping needs no menu.
struct ThreadReadAloudStatus: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let messageID: String
    var reader = ThreadReadAloud.shared

    var body: some View {
        if reader.messageID == messageID {
            Button { reader.stop() } label: {
                Label(ThreadConversationL10n.stopReading(GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), systemImage: "stop.fill")
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        }
    }
}

/// The menu entry of a reply. It reads the state itself, so starting one redraws no message.
struct ThreadReadAloudMenuButton: View {
    @Environment(\.locale) private var locale
    let messageID: String
    let threadID: String?
    let text: String
    var reader = ThreadReadAloud.shared

    var body: some View {
        let isReading = reader.messageID == messageID
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        Button(
            isReading ? ThreadConversationL10n.stopReading(effectiveLocale) : ThreadConversationL10n.readAloud(effectiveLocale),
            systemImage: isReading ? "stop.fill" : "speaker.wave.2"
        ) { reader.toggle(messageID: messageID, threadID: threadID, text: text) }
    }
}

extension View {
    /// Ends reading when the thread's screen goes away or shows another thread.
    func stopsReadingAloud(leaving threadID: String) -> some View {
        onDisappear { ThreadReadAloud.shared.stop(threadID: threadID) }
            .onChange(of: threadID) { old, _ in ThreadReadAloud.shared.stop(threadID: old) }
    }
}
