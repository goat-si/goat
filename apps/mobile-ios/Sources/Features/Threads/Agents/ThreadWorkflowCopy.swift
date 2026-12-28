import SwiftUI
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// A state as a shape and a word. The color only repeats what they say.
struct ThreadWorkflowMark: Equatable {
    enum Tone { case neutral, active, failed }

    let symbol: String
    let label: String
    let tone: Tone

    func ink(_ palette: GoatColorPalette) -> Color {
        switch tone {
        case .neutral: palette.foregroundMuted.color
        case .active: palette.foreground.color
        case .failed: palette.danger.color
        }
    }
}

/// The words of the workflow card. The core sends states and counts only.
enum ThreadWorkflowCopy {
    private static func text(_ en: GoatL10nSourceText, _ ko: String, _ locale: Locale) -> String {
        GoatL10n.sourceText(en, ko: ko, locale: locale)
    }

    static func mark(_ status: FfiWorkflowRunStatus, _ locale: Locale) -> ThreadWorkflowMark {
        switch status {
        case .queued: ThreadWorkflowMark(symbol: "clock", label: text("Queued", "대기 중", locale), tone: .neutral)
        case .running: ThreadWorkflowMark(symbol: "ellipsis.circle", label: text("Running", "실행 중", locale), tone: .active)
        case .completed: ThreadWorkflowMark(symbol: "checkmark.circle", label: text("Completed", "완료", locale), tone: .neutral)
        case .failed: ThreadWorkflowMark(symbol: "exclamationmark.circle", label: text("Failed", "실패", locale), tone: .failed)
        case .interrupted: ThreadWorkflowMark(symbol: "pause.circle", label: text("Interrupted", "중단됨", locale), tone: .neutral)
        case .cancelled: ThreadWorkflowMark(
            symbol: "stop.circle", label: GoatL10n.sourceTextInContext("child-agent", "Stopped", locale: locale), tone: .neutral
        )
        case .unknown: ThreadWorkflowMark(symbol: "questionmark.circle", label: text("Unknown", "알 수 없음", locale), tone: .neutral)
        }
    }

    /// Once the run ended nobody works, so an agent last heard of as working or waiting reads as stopped.
    static func mark(_ state: FfiWorkflowAgentState, runIsActive: Bool, _ locale: Locale) -> ThreadWorkflowMark {
        let status: FfiWorkflowRunStatus = switch state {
        case .queued: runIsActive ? .queued : .cancelled
        case .running: runIsActive ? .running : .cancelled
        case .completed: .completed
        case .failed: .failed
        case .stopped: .cancelled
        case .unknown: .unknown
        }
        return mark(status, locale)
    }

    static func workflow(_ locale: Locale) -> String { text("Workflow", "워크플로", locale) }
    static func subagent(_ locale: Locale) -> String { text("Subagent", "하위 에이전트", locale) }
    static func backgroundWork(_ locale: Locale) -> String { text("background work", "백그라운드 작업", locale) }
    static func continuedAfter(_ name: String, _ locale: Locale) -> String { text("Continued after \(name)", "\(name) 후 이어서 진행", locale) }
    static func agentsDone(_ done: UInt32, _ total: UInt32, _ locale: Locale) -> String {
        text("\(Int(done)) of \(Int(total)) agents done", "에이전트 \(total)개 중 \(done)개 완료", locale)
    }
    static func failed(_ count: UInt32, _ locale: Locale) -> String { text("\(Int(count)) failed", "\(count)개 실패", locale) }
    static func phase(_ position: UInt32, _ count: UInt32, _ locale: Locale) -> String {
        text("Phase \(Int(position)) of \(Int(count))", "\(count)단계 중 \(position)단계", locale)
    }
    static func showMore(_ count: Int, _ locale: Locale) -> String { text("Show \(count) more", "\(count)개 더 보기", locale) }
    static func showLess(_ locale: Locale) -> String { text("Show less", "접기", locale) }
    static func notListed(_ count: Int, _ locale: Locale) -> String {
        text("Agents not listed: \(count)", "목록에 없는 에이전트 \(count)개", locale)
    }
    static func otherTasks(_ count: UInt32, _ locale: Locale) -> String {
        text("Other running tasks: \(Int(count))", "그 밖에 실행 중인 작업 \(count)개", locale)
    }
    static func stopNamed(_ name: String, _ locale: Locale) -> String { text("Stop \(name)", "\(name) 중지", locale) }
    /// The question before a whole run stops.
    static func stopAll(_ agents: UInt32, _ name: String, _ locale: Locale) -> String {
        if agents == 0 { return stopNamed(name, locale) }
        return text("Stop the work of all agents (\(Int(agents)))?", "에이전트 \(agents)개 작업을 중지할까요?", locale)
    }
    static func noReason(_ locale: Locale) -> String { text("No reason given", "이유를 알 수 없음", locale) }
    static func limitResets(_ time: String, _ locale: Locale) -> String {
        text("Usage limit resets \(time)", "사용 한도 초기화 \(time)", locale)
    }
    static func notStarted(_ locale: Locale) -> String {
        text("This agent has not started yet.", "이 에이전트는 아직 시작하지 않았어요.", locale)
    }
    /// Counts the listed agents only. The card counts all of them.
    static func agent(_ position: Int, _ count: Int, _ locale: Locale) -> String {
        text("Agent \(position) of \(count) listed", "목록 \(count)개 중 \(position)번째", locale)
    }
    static func previous(_ locale: Locale) -> String { text("Previous agent", "이전 에이전트", locale) }
    static func next(_ locale: Locale) -> String { text("Next agent", "다음 에이전트", locale) }
    static func opensWork(_ locale: Locale) -> String { text("Opens the agent's work", "에이전트가 한 일을 열어요", locale) }
    static func tokens(_ locale: Locale) -> String { text("Tokens", "토큰", locale) }
    static func toolCalls(_ locale: Locale) -> String { text("Tool calls", "도구 호출", locale) }
    static func duration(_ locale: Locale) -> String { text("Time", "시간", locale) }
    static func model(_ locale: Locale) -> String { text("Model", "모델", locale) }
    static func phaseTitle(_ locale: Locale) -> String { text("Phase", "단계", locale) }
}
