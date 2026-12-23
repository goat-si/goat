import Foundation

/// Words of the conversation feed's own actions.
enum ThreadConversationL10n {
    private static func text(_ en: GoatL10nSourceText, _ ko: String, _ locale: Locale?) -> String {
        GoatL10n.sourceText(en, ko: ko, locale: locale)
    }

    static func retry(_ locale: Locale) -> String { text("Retry", "다시 시도", locale) }
    static func continueWithoutSetup(_ locale: Locale) -> String { text("Continue without setup", "설정 없이 계속", locale) }
    static func workLocally(_ locale: Locale) -> String { text("Work locally", "로컬에서 작업", locale) }
    static func workLocallyHint(_ locale: Locale) -> String {
        text("Stops the setup and starts a new thread in the project folder", "설정을 멈추고 프로젝트 폴더에서 새 스레드를 시작합니다", locale)
    }
    static var setupNotRetried: String { text("The computer did not start the setup again.", "컴퓨터가 설정을 다시 시작하지 않았습니다.", nil) }
    static var localThreadNotStarted: String {
        text("Could not start a thread in the project folder.", "프로젝트 폴더에서 스레드를 시작하지 못했습니다.", nil)
    }
    static var cardCannotSend: String {
        text("This card cannot send a message right now.", "지금은 이 카드에서 메시지를 보낼 수 없습니다.", nil)
    }

    static func readAloud(_ locale: Locale) -> String { text("Read aloud", "소리 내어 읽기", locale) }
    static func stopReading(_ locale: Locale) -> String { text("Stop reading", "읽기 중지", locale) }

    static func agentTask(_ locale: Locale) -> String { text("Task", "작업", locale) }
    static func agentResult(_ locale: Locale) -> String { text("Result", "결과", locale) }
    static func agentOpens(_ locale: Locale) -> String { text("Opens this agent's work", "이 에이전트의 작업을 엽니다", locale) }
    static func agentNoActivity(_ locale: Locale) -> String { text("No recorded steps yet.", "아직 기록된 단계가 없습니다.", locale) }
    static func agentStepsCut(_ locale: Locale) -> String {
        text("Earlier steps are not shown.", "이전 단계는 표시되지 않습니다.", locale)
    }
    static func agentLoadFailed(_ locale: Locale) -> String {
        text("Could not load this agent's work", "이 에이전트의 작업을 불러오지 못했습니다", locale)
    }
    static func agentToolOutput(_ locale: Locale) -> String { text("Tool output", "도구 출력", locale) }

    static var agentNotRunning: String { text("That agent is no longer running.", "해당 에이전트는 더 이상 실행 중이 아닙니다.", nil) }
    static var agentStopUnsupported: String {
        text("This agent's provider cannot stop a single agent.", "이 에이전트의 제공자는 에이전트를 하나씩 중지할 수 없습니다.", nil)
    }
    static var agentStopFailed: String {
        text("The computer could not stop this agent. Try again.", "컴퓨터가 이 에이전트를 중지하지 못했습니다. 다시 시도하세요.", nil)
    }

    static func showMoreLines(_ count: Int, _ locale: Locale) -> String {
        text("Show \(count) more lines", "\(count)줄 더 보기", locale)
    }
    static func linesLeft(_ count: Int, _ locale: Locale) -> String { text("\(count) lines not shown", "\(count)줄 숨김", locale) }
}
