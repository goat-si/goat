import SwiftUI

/// The call's states keep speaking English and the views translate what they draw.
struct LiveVoiceL10n {
    private let locale: Locale
    private let isKorean: Bool

    init(_ locale: Locale) {
        self.locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        isKorean = GoatL10n.isKoreanLocale(self.locale)
    }

    func callAsFunction(_ english: String) -> String {
        if english == LiveVoiceErrorCause.connectionUnsupported.userMessage { return BotL10n.callNeedsOtherProvider(locale) }
        if english == Self.cannotCallYet { return BotL10n.cannotCallYet(locale) }
        guard Self.words[english] != nil || Self.catalogWords.contains(english) else { return english }
        if isKorean, let korean = Self.words[english] { return korean }
        return GoatL10n.string(forKey: "source:" + english, defaultValue: english, locale: locale)
    }

    /// Stands in for "Call interrupted" when a call could not start at all.
    static let cannotCallYet = BotL10n.cannotCallYet(Locale(identifier: "en"))

    func callEnded(after elapsed: String) -> String {
        GoatL10n.sourceText("Call ended · \(elapsed)", ko: "통화 종료 · \(elapsed)", locale: locale)
    }
    func replyAbout(_ subject: String) -> String {
        GoatL10n.sourceText("Type a reply about \(subject)", ko: "‘\(subject)’에 답장 입력", locale: locale)
    }
    func orb(_ state: String) -> String {
        let translated = self(state)
        let spokenState = GoatSupportedLocale.resolve(from: locale) == .en ? state.lowercased() : translated
        return GoatL10n.sourceText("Live Voice \(spokenState)", ko: "라이브 음성, \(translated)", locale: locale)
    }

    /// Words that the string catalog has in every language.
    private static let catalogWords: Set<String> = ["Silence replies", "Speak replies", "Replies silenced"]

    private static let words: [String: String] = [
        // States
        "Ready": "준비됨", "Connecting": "연결 중", "Listening": "듣고 있어요", "Thinking": "생각 중", "Speaking": "말하는 중",
        "Reconnecting": "다시 연결 중", "Call interrupted": "통화가 끊겼어요", "Muted": "음소거", "Waiting for your OK": "승인을 기다려요",
        "Tap to start here": "탭해서 여기서 시작",
        // The pill and the dock
        "Live Voice": "라이브 음성", "Return to call": "통화로 돌아가기", "Mute": "음소거", "Unmute": "음소거 해제", "End call": "통화 종료",
        "End": "종료", "Stop": "중지", "Stop speaking": "말하기 중지", "Speaker": "스피커", "Earpiece": "수화기",
        "Speaker on, switch to earpiece": "스피커 켜짐, 수화기로 바꾸기", "Earpiece on, switch to speaker": "수화기 켜짐, 스피커로 바꾸기",
        "Type a message": "메시지 입력", "Minimize Live Voice": "통화 화면 접기", "Close Live Voice": "라이브 음성 닫기",
        "Live Voice provider settings": "라이브 음성 제공업체 설정", "Done": "완료",
        // Work cards
        "Approve": "승인", "Decline": "거절", "Type": "입력", "Open thread": "스레드 열기", "Show all": "모두 보기", "Show less": "간단히 보기",
        "Needs you": "확인이 필요해요", "Keeps the call running": "통화는 계속돼요",
        // The transcript
        "You": "나", "Assistant": "어시스턴트", "Stopped": "중단됨",
        "Speak naturally — live captions appear here.": "편하게 말하세요. 자막이 여기에 표시돼요.",
        "Start a live voice session to speak with your host.": "라이브 음성을 시작하면 컴퓨터와 이야기할 수 있어요.",
        // The notice and the ended call
        "Start call": "통화 시작", "Cancel": "취소", "Call again": "다시 통화", "Close": "닫기", "Nothing was said in this call.": "이 통화에서 나눈 말이 없어요.",
        "Live voice shares recent chat context with the voice provider. Your speech may be sent directly to this chat.":
            "라이브 음성은 최근 채팅 맥락을 음성 제공업체와 공유해요. 말한 내용이 이 채팅으로 바로 전송될 수 있어요.",
        "On this computer, voice follows the thread you open. Recent messages go to the voice provider. Speech can be sent as chat messages.":
            "이 컴퓨터에서는 음성이 여는 스레드를 따라가요. 최근 메시지가 음성 제공업체로 전송되고, 말한 내용이 채팅 메시지로 전송될 수 있어요.",
        // Problems
        "Reconnect": "다시 연결", "Try Again": "다시 시도", "Open Settings": "설정 열기", "Configure Providers": "제공업체 설정",
        "Microphone access is off.": "마이크 접근이 꺼져 있어요.",
        "The microphone is in use somewhere else.": "마이크를 다른 곳에서 쓰고 있어요.",
        "Can't reach this computer.": "이 컴퓨터에 연결할 수 없어요.",
        "The call dropped. Your conversation is still here.": "통화가 끊겼어요. 대화 내용은 그대로 있어요.",
        "The call reached its time limit and ended.": "통화 시간 한도에 닿아 종료됐어요.",
        "That computer needs a GOAT update to use Live Voice.": "그 컴퓨터에서 라이브 음성을 쓰려면 GOAT를 업데이트해야 해요.",
        "This device isn't allowed to use voice on that computer.": "이 기기는 그 컴퓨터에서 음성을 쓸 수 없어요.",
        "No Live Voice provider is configured on this computer. Add an API key (ElevenLabs, OpenAI, Gemini, or Grok) or install a local speech model.":
            "이 컴퓨터에 설정된 라이브 음성 제공업체가 없어요. API 키(ElevenLabs, OpenAI, Gemini, Grok)를 추가하거나 로컬 음성 모델을 설치하세요.",
        "Couldn't start the live voice session.": "라이브 음성을 시작하지 못했어요.",
    ]
}
