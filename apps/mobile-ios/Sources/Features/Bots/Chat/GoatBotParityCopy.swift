import Foundation

/// English and Korean copy of the Pool card, member editor, draft reply, delegated approvals, status lines and held
/// queue. The English is the RN app's own.
struct GoatBotParityCopy {
    private let isKorean: Bool

    init(_ locale: Locale) { isKorean = GoatBotHomeL10n.isKorean(locale) }

    private func pick(_ english: String, _ korean: String) -> String { isKorean ? korean : english }

    // MARK: Shared

    var cancel: String { pick("Cancel", "취소") }
    var close: String { pick("Close", "닫기") }
    var save: String { pick("Save", "저장") }
    var saving: String { pick("Saving…", "저장 중…") }
    var tryAgain: String { pick("Try again", "다시 시도") }
    var dismiss: String { pick("Dismiss", "닫기") }

    // MARK: Pool primary computer (PoolPrimaryCard.tsx, PoolFailoverBanner.tsx)

    var primaryTitle: String { pick("Primary computer", "주 컴퓨터") }
    var auto: String { pick("Auto", "자동") }
    var answeringForBot: String { pick("Answering for the main bot now", "지금 메인 봇으로 응답 중") }
    var primaryAnswering: String { pick("Primary computer · Answering now", "주 컴퓨터 · 지금 응답 중") }
    var nobodyAnswers: String { pick("No computer is answering", "응답하는 컴퓨터가 없습니다") }
    var messagesWait: String {
        pick("Messages wait until a computer that can answer is back", "응답할 수 있는 컴퓨터가 돌아올 때까지 메시지가 대기합니다")
    }
    var unknownPrimary: String { pick("Not known yet", "아직 알 수 없음") }
    var primaryAsleep: String { pick("Primary computer · Asleep or offline", "주 컴퓨터 · 잠자기 또는 오프라인") }
    var choosePrimary: String { pick("Choose the primary computer", "주 컴퓨터 선택") }
    var autoChoice: String { pick("Auto (the main bot's computer)", "자동 (메인 봇의 컴퓨터)") }
    var confirmAuto: String {
        pick("Go back to Auto? The main bot's computer becomes the primary computer again.",
             "자동으로 되돌릴까요? 메인 봇의 컴퓨터가 다시 주 컴퓨터가 됩니다.")
    }
    var switchAction: String { pick("Switch", "전환") }
    var switching: String { pick("Switching…", "전환 중…") }
    var backOnAuto: String { pick("The primary computer is back on Auto.", "주 컴퓨터가 다시 자동으로 설정되었습니다.") }
    var switchBackToAuto: String { pick("Switch back to Auto", "자동으로 되돌리기") }
    var primaryFootnote: String {
        pick("The primary computer answers for the main bot whenever it is awake. Another desktop stands in while it sleeps.",
             "주 컴퓨터는 켜져 있는 동안 메인 봇으로 응답합니다. 잠자는 동안에는 다른 데스크톱이 대신합니다.")
    }
    func autoWith(_ name: String) -> String { pick("Auto · \(name)", "자동 · \(name)") }
    var automaticHub: String { pick("Automatic Hub", "자동 허브") }
    var automaticHubFootnote: String {
        pick("GOAT picks the Hub by itself. To move it, open Machines.", "GOAT이 허브를 자동으로 정합니다. 옮기려면 컴퓨터 화면을 여세요.")
    }
    func confirmPrimary(_ name: String) -> String {
        pick("Make \(name) the primary computer? It answers for the main bot whenever it is awake.",
             "\(name)을(를) 주 컴퓨터로 설정할까요? 켜져 있는 동안 메인 봇으로 응답합니다.")
    }
    func nowPrimary(_ name: String) -> String { pick("\(name) is now the primary computer.", "이제 \(name)이(가) 주 컴퓨터입니다.") }
    func switchBack(_ name: String) -> String { pick("Switch back to \(name)", "\(name)(으)로 되돌리기") }
    func switchFailed(_ reason: String?) -> String {
        guard let reason, !reason.isEmpty else { return pick("Could not switch the primary computer.", "주 컴퓨터를 전환하지 못했습니다.") }
        return pick("Could not switch the primary computer: \(reason)", "주 컴퓨터를 전환하지 못했습니다: \(reason)")
    }
    func choice(_ machine: GoatBotPoolMachine, isThisComputer: Bool) -> String {
        if isThisComputer { return pick("\(machine.name) (this computer)", "\(machine.name) (이 컴퓨터)") }
        return machine.isOnline ? machine.name : pick("\(machine.name) (asleep or offline)", "\(machine.name) (잠자기 또는 오프라인)")
    }
    func failover(sleeping: String, answering: String?) -> String {
        guard let answering else {
            return pick("\(sleeping) is asleep or offline, and no computer that can answer for the main bot is online. Messages wait until it is back.",
                        "\(sleeping)이(가) 잠자기 또는 오프라인 상태이고, 대신 응답할 컴퓨터가 없습니다. 돌아올 때까지 메시지가 대기합니다.")
        }
        return pick("\(sleeping) is asleep or offline. \(answering) answers for the main bot meanwhile.",
                    "\(sleeping)이(가) 잠자기 또는 오프라인 상태입니다. 그동안 \(answering)이(가) 메인 봇으로 응답합니다.")
    }
    var dismissNotice: String { pick("Dismiss this notice", "이 알림 닫기") }

    // MARK: Member editor (MobileBotProfileSheet.tsx)

    var editBot: String { pick("Edit bot", "봇 편집") }
    var editFootnote: String {
        pick("Changes reach the bot when it starts its next conversation session.", "변경 사항은 봇이 다음 대화 세션을 시작할 때 적용됩니다.")
    }
    var name: String { pick("Name", "이름") }
    var purpose: String { pick("Purpose", "목적") }
    var instructions: String { pick("Instructions", "지침") }
    var avatar: String { pick("Avatar", "아바타") }
    var face: String { pick("Face", "얼굴") }
    var color: String { pick("Color", "색상") }
    var customColor: String { pick("Current color", "현재 색상") }
    var choosePhoto: String { pick("Choose photo", "사진 선택") }
    var photoFailed: String { pick("Could not read the selected photo.", "선택한 사진을 읽지 못했습니다.") }
    var useFace: String { pick("Use animated face", "움직이는 얼굴 사용") }
    var crop: String { pick("Image crop", "이미지 자르기") }
    var cropNames: [(id: String, label: String)] {
        [("circle", pick("Circle", "원형")), ("rounded", pick("Rounded", "둥근 사각형")), ("square", pick("Square", "사각형"))]
    }
    var runtimeMode: String { pick("Runtime mode", "실행 모드") }
    var runtimeModes: [(id: String, label: String)] {
        [("approval-required", pick("Supervised", "감독")), ("auto-accept-edits", pick("Auto-accept edits", "편집 자동 승인")),
         ("auto", pick("Auto", "자동")), ("full-access", pick("Full access", "전체 접근"))]
    }
    var finalConfirm: String { pick("Final confirmation before external actions", "외부 작업 전 최종 확인") }
    var finalConfirmDetail: String {
        pick("Off by default: follows through end-to-end. On: pauses once to ask before sending, posting, purchasing, deleting, or submitting.",
             "기본값은 꺼짐이며 끝까지 진행합니다. 켜면 전송, 게시, 구매, 삭제, 제출 전에 한 번 멈추고 확인합니다.")
    }
    var workMachine: String { pick("Work machine", "작업 컴퓨터") }
    var defaultMachine: String { pick("App default", "앱 기본값") }

    // MARK: Draft reply (MobileProactiveBriefingCard.tsx)

    var draftReply: String { pick("Draft reply", "답장 초안") }
    var draftNotice: String {
        pick("Never sent automatically. Review and edit before sending.", "자동으로 전송되지 않습니다. 보내기 전에 검토하고 수정하세요.")
    }
    var draftMessage: String { pick("Draft reply message", "답장 초안 내용") }
    var preparingDraft: String { pick("Preparing approval check...", "승인 확인을 준비하는 중...") }
    var checkAgain: String { pick("Check again", "다시 확인") }
    var discard: String { pick("Discard", "삭제") }
    var sendReply: String { pick("Send reply", "답장 보내기") }
    var sendingReply: String { pick("Sending...", "보내는 중...") }
    func channel(_ name: String, platform: String) -> String {
        platform == "discord" ? pick("Discord channel: \(name)", "Discord 채널: \(name)") : pick("Slack channel: \(name)", "Slack 채널: \(name)")
    }

    // MARK: Delegated approvals and the held queue

    var openWorker: String { pick("Open worker", "작업 스레드 열기") }
    var cutRequest: String {
        pick("Only the first 4,000 characters are shown. Open the worker to read the whole request and answer it.",
             "처음 4,000자만 표시됩니다. 작업 스레드를 열어 전체 요청을 읽고 답하세요.")
    }
    func moreWaiting(_ title: String) -> String { pick("\(title) is waiting for your approval", "\(title)이(가) 승인을 기다리고 있습니다") }
    var waitingInQueue: String { pick("Waiting in the queue", "대기열에서 기다리는 중") }
    func queuedCount(_ count: Int) -> String { pick(count == 1 ? "1 queued message" : "\(count) queued messages", "대기 중인 메시지 \(count)개") }
    var steerNow: String { pick("Steer now", "지금 반영") }
    var edit: String { pick("Edit", "편집") }
    var cancelQueued: String { pick("Cancel queued message", "대기 중인 메시지 취소") }
    var showQueued: String { pick("Shows the queued messages", "대기 중인 메시지를 펼쳐요") }
    var hideQueued: String { pick("Hides the queued messages", "대기 중인 메시지를 접어요") }
    var waitsForComputer: String { pick("Sends when back online", "다시 연결되면 보내요") }
    var couldNotKeepMessage: String { pick("Could not save the message", "메시지를 저장하지 못했어요") }
    var steer: String { pick("Steer", "바로 반영") }
    var steerDetail: String { pick("Joins the running turn", "진행 중인 작업에 반영해요") }
    var queue: String { pick("Queue", "대기열에 추가") }
    var queueDetail: String { pick("Starts after the running turn", "진행 중인 작업이 끝나면 시작해요") }
    var sendMessage: String { pick("Send message", "메시지 보내기") }
    var chooseHowToSend: String { pick("Hold to choose how to send this message", "길게 눌러 보내는 방법을 선택하세요") }
    var stopping: String { pick("Stopping…", "중지하는 중…") }
    var notResponding: String { pick("The agent is not responding to Stop.", "에이전트가 중지 요청에 응답하지 않아요.") }
    var stopAgain: String { pick("Stop again", "다시 중지") }
    var queueFailed: String { pick("Could not send the queued message", "대기 중인 메시지를 보내지 못했습니다") }
    var sendNow: String { pick("Send now", "지금 보내기") }
    var sendNowLabel: String {
        pick("Send now. The queue resumes from the first message", "지금 보내기. 첫 메시지부터 대기열이 다시 시작됩니다")
    }

    // MARK: Status lines (diagnosticMessages.ts)

    func homeOffline(_ computer: String) -> String { pick("Home machine is offline (\(computer))", "홈 컴퓨터가 오프라인입니다 (\(computer))") }
    func moveHome(_ computer: String) -> String { pick("Make \(computer) the home", "\(computer)을(를) 홈으로 설정") }
    func homeMovedNotListed(_ computer: String) -> String {
        pick("\(computer) is now the home. Its bot is not ready yet, so open it again in a moment.",
             "\(computer)이(가) 이제 홈입니다. 봇이 아직 준비되지 않았으니 잠시 후 다시 여세요.")
    }
    func modelUnavailable(_ model: String) -> String { pick("Model unavailable: \(model)", "사용할 수 없는 모델: \(model)") }
    func waiting(approvals: Int, answers: Int) -> String {
        [approvals > 0 ? pick("\(approvals) waiting for your approval", "승인 대기 \(approvals)건") : nil,
         answers > 0 ? pick("\(answers) waiting for your answer", "답변 대기 \(answers)건") : nil]
            .compactMap { $0 }.joined(separator: " · ")
    }
    var openChat: String { pick("Open the chat", "채팅 열기") }
    var answer: String { pick("Answer", "답변하기") }

    // MARK: html.render pages

    var pageFailed: String { pick("Could not load HTML render.", "HTML 페이지를 불러오지 못했습니다.") }
}
