import Foundation

/// Text of a routine's destination, last run and app event rows (RN ScheduledTaskThreadMode, web settings.routines.*).
enum SettingsScheduledTaskL10n {
    static var runsGoTo: String { SettingsL10n.pair(en: "Runs go to", ko: "실행 대상") }
    static var newThread: String { SettingsL10n.pair(en: "New thread each run", ko: "실행마다 새 스레드") }
    static var sameConversation: String { SettingsL10n.pair(en: "One thread, same conversation", ko: "한 스레드, 같은 대화 이어가기") }
    static var freshSession: String { SettingsL10n.pair(en: "One thread, fresh session", ko: "한 스레드, 매번 새 세션") }
    static var bot: String { SettingsL10n.pair(en: "Bot", ko: "봇") }
    static var noBot: String { SettingsL10n.pair(en: "No bot", ko: "봇 없음") }
    static var conversation: String { SettingsL10n.pair(en: "Conversation", ko: "대화") }
    static var chooseConversation: String { SettingsL10n.pair(en: "Choose a conversation", ko: "대화 선택") }
    static var chooseConversationDetail: String { SettingsL10n.pair(en: "Runs continue the conversation you choose.", ko: "실행이 선택한 대화에서 이어집니다.") }
    static var newThreadDetail: String { SettingsL10n.pair(en: "Each run starts a new thread.", ko: "실행할 때마다 새 스레드를 시작해요.") }
    static var sameConversationDetail: String { SettingsL10n.pair(en: "Each run continues this conversation. Deleting the thread also deletes this task.", ko: "실행할 때마다 이 대화를 이어갑니다. 스레드를 삭제하면 이 작업도 삭제됩니다.") }
    static var freshSessionDetail: String { SettingsL10n.pair(en: "Every run posts in one thread and starts with a new session.", ko: "모든 실행이 한 스레드에 올라오고 매번 새 세션으로 시작해요.") }
    static var botDetail: String { SettingsL10n.pair(en: "Runs post in the bot's chat.", ko: "실행 결과가 봇의 채팅에 올라와요.") }
    static var changeOnComputer: String { SettingsL10n.pair(en: "Change the bot or conversation of a saved task in GOAT on the computer.", ko: "저장된 작업의 봇이나 대화는 컴퓨터의 GOAT에서 변경하세요.") }
    static var openLastRun: String { SettingsL10n.pair(en: "Open last run", ko: "마지막 실행 열기") }
    static var appEventReadOnly: String { SettingsL10n.pair(en: "Started by an app event. Edit it in GOAT on the computer.", ko: "앱 이벤트로 시작돼요. 컴퓨터의 GOAT에서 편집하세요.") }

    static func name(_ mode: GoatScheduledTaskThreadMode) -> String {
        switch mode {
        case .newThread: newThread
        case .sameConversation: sameConversation
        case .freshSession: freshSession
        }
    }

    static func detail(_ mode: GoatScheduledTaskThreadMode) -> String {
        switch mode {
        case .newThread: newThreadDetail
        case .sameConversation: sameConversationDetail
        case .freshSession: freshSessionDetail
        }
    }
}
