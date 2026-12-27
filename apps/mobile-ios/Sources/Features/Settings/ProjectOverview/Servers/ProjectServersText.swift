import Foundation

/// The words for the codes of the shared core.
enum ProjectServersText {
    private static func pair(_ en: GoatL10nSourceText, _ ko: GoatL10nSourceText) -> String { SettingsL10n.pair(en: en, ko: ko) }

    static func title(place: String?) -> String {
        [pair("Local servers", "로컬 서버"), place].compactMap { $0 }.joined(separator: " · ")
    }
    static func loading() -> String { pair("Loading the servers", "서버를 불러오는 중") }
    static func empty() -> String {
        pair("Servers that agents start for this project appear here.", "에이전트가 이 프로젝트에서 시작한 서버가 여기에 표시돼요.")
    }
    static func retry() -> String { pair("Try again", "다시 시도") }
    static func refresh() -> String { pair("Refresh the servers", "서버 새로 고침") }
    static func stopAll() -> String { pair("Stop all", "모두 중지") }
    static func cancel() -> String { pair("Cancel", "취소") }
    static func close() -> String { pair("Close", "닫기") }
    static func kept() -> String { pair("Kept running", "계속 실행") }
    static func copyURL() -> String { pair("Copy URL", "URL 복사") }
    static func copied() -> String { pair("Copied", "복사했어요") }
    static func restart() -> String { pair("Restart", "다시 시작") }
    static func stop() -> String { pair("Stop", "중지") }
    static func remove() -> String { pair("Remove", "제거") }
    static func keepRunning() -> String { pair("Keep running", "계속 실행") }
    static func keepDetail() -> String {
        pair("It stays on past the idle limit. Only a person can set this.", "유휴 한도가 지나도 켜져 있어요. 사람만 설정할 수 있어요.")
    }
    static func resetIdle() -> String { pair("Reset idle timer", "유휴 타이머 초기화") }
    static func resetIdleDetail() -> String {
        pair("Counts as use, so the idle limit starts over.", "사용한 것으로 처리되어 유휴 한도를 처음부터 다시 세요.")
    }
    static func idleWasReset() -> String { pair("The idle limit started over.", "유휴 한도를 처음부터 다시 세고 있어요.") }
    static func output() -> String { pair("Output", "출력") }
    static func readingOutput() -> String { pair("Reading the output", "출력을 읽는 중") }
    static func noOutput() -> String { pair("No output yet.", "아직 출력이 없어요.") }
    static func outputCut() -> String { pair("Only the end is shown.", "마지막 부분만 표시돼요.") }
    static func refreshOutput() -> String { pair("Refresh the output", "출력 새로 고침") }
    static func copyOutput() -> String { pair("Copy the output", "출력 복사") }
    static func readOnly() -> String {
        pair("This phone may only look at the servers of this computer.", "이 휴대폰에서는 이 컴퓨터의 서버를 보기만 할 수 있어요.")
    }
    static func keepNotAllowed() -> String {
        pair("This phone may not change settings on this computer.", "이 휴대폰에서는 이 컴퓨터의 설정을 바꿀 수 없어요.")
    }
    static func onlyThere(_ computer: String) -> String {
        pair("This address opens only on \(computer).", "이 주소는 \(computer) 컴퓨터에서만 열려요.")
    }
    static func memory(_ mib: Int) -> String { pair("\(mib) MB of memory", "메모리 \(mib)MB") }

    static func status(_ key: String) -> String {
        switch key {
        case "starting": pair("Starting", "시작하는 중")
        case "running": pair("Running", "실행 중")
        case "stopped": pair("Stopped", "중지됨")
        case "crashed": pair("Crashed", "비정상 종료")
        default: pair("Unknown state", "알 수 없는 상태")
        }
    }

    static func reason(_ key: String?, exitCode: Int?) -> String? {
        switch key {
        case nil: nil
        case "exited":
            if let exitCode, exitCode != 0 {
                pair("It ended with exit code \(exitCode).", "종료 코드 \(exitCode)(으)로 끝났어요.")
            } else {
                pair("It ended by itself.", "스스로 종료됐어요.")
            }
        case "idle_timeout": pair("Nobody used it, so it was stopped.", "사용하지 않아 중지됐어요.")
        case "loopback_unverified":
            pair("GOAT could not check where it listens, so it was stopped.", "어디에서 접속을 받는지 확인할 수 없어 중지됐어요.")
        case "loopback_violation":
            pair("Other devices could have reached it, so it was stopped.", "다른 기기에서 접속할 수 있어 중지됐어요.")
        case "memory_limit_exceeded": pair("It used too much memory, so it was stopped.", "메모리를 너무 많이 써서 중지됐어요.")
        case "signaled": pair("A signal ended it.", "시그널을 받아 끝났어요.")
        case "start_failed": pair("It could not start.", "시작하지 못했어요.")
        case "terminal_lost": pair("GOAT lost its process.", "GOAT가 프로세스를 놓쳤어요.")
        default: pair("Update GOAT to see why it ended.", "종료된 이유를 보려면 GOAT를 업데이트해 주세요.")
        }
    }

    static func promptTitle(_ prompt: ProjectServersModel.Prompt) -> String {
        switch prompt {
        case .remove(let server, _): pair("Remove \(server.name)?", "\(server.name) 서버를 제거할까요?")
        case .keep(let server): pair("Keep \(server.name) running?", "\(server.name) 서버를 계속 실행할까요?")
        case .stopAll: pair("Stop all servers?", "모든 서버를 중지할까요?")
        }
    }

    static func promptBody(_ prompt: ProjectServersModel.Prompt, place: String) -> String {
        switch prompt {
        case .remove(_, "removes"): pair("It leaves the list with its last output.", "마지막 출력과 함께 목록에서 사라져요.")
        case .remove: pair("It is stopped and leaves the list with its output.", "중지되고 출력과 함께 목록에서 사라져요.")
        case .keep:
            pair("It runs past the idle limit and uses memory on \(place). The memory and address limits still end it.",
                 "유휴 한도가 지나도 실행되며 \(place) 컴퓨터의 메모리를 사용해요. 메모리와 주소 제한을 넘으면 그래도 종료돼요.")
        case .stopAll:
            pair("This stops every local server of this project on \(place), also those kept running.",
                 "\(place) 에서 이 프로젝트의 로컬 서버를 모두 중지해요. 계속 실행으로 둔 서버도 중지돼요.")
        }
    }

    static func promptConfirm(_ prompt: ProjectServersModel.Prompt) -> String {
        switch prompt {
        case .remove: remove()
        case .keep: keepRunning()
        case .stopAll: stopAll()
        }
    }

    static func unsure(_ reason: String) -> String {
        pair("\(reason) It may still have happened. Check the state before you try again.",
             "\(reason) 이미 처리됐을 수 있어요. 다시 시도하기 전에 상태를 확인해 주세요.")
    }
    static func gone() -> String { pair("This server is no longer on the list.", "이 서버는 더 이상 목록에 없어요.") }
    static func notSent() -> String { pair("This step could not be sent.", "이 작업을 보내지 못했어요.") }
    static func unreadable() -> String { pair("This phone cannot read the computer's answer.", "컴퓨터의 답을 이 휴대폰에서 읽을 수 없어요.") }
}
