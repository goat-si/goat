import Foundation

/// The words for the codes of the shared core.
enum CloudAgentsText {
    private static func pair(_ en: GoatL10nSourceText, _ ko: GoatL10nSourceText) -> String { SettingsL10n.pair(en: en, ko: ko) }

    static func title() -> String { pair("Cloud agents", "클라우드 에이전트") }
    static func loading() -> String { pair("Loading cloud sessions", "클라우드 세션 불러오는 중") }
    static func loadFailed() -> String { pair("Cloud sessions could not be loaded", "클라우드 세션을 불러오지 못했어요") }
    static func emptyTitle() -> String { pair("No cloud sessions", "클라우드 세션 없음") }
    static func emptyBody() -> String {
        pair("Sessions that this computer starts at a provider appear here.", "이 컴퓨터가 프로바이더에서 시작한 세션이 여기에 표시돼요.")
    }
    static func close() -> String { pair("Close", "닫기") }
    static func cancel() -> String { pair("Cancel", "취소") }
    static func refresh() -> String { pair("Refresh", "새로 고침") }
    static func more() -> String { pair("Show more", "더 보기") }
    static func openPage() -> String { pair("Open at the provider", "프로바이더에서 열기") }
    static func openPullRequest() -> String { pair("Open pull request", "풀 리퀘스트 열기") }
    static func untitled() -> String { pair("Cloud session", "클라우드 세션") }
    static func newLimit() -> String { pair("New limit in US dollars", "새 한도(미국 달러)") }
    static func limitTooLow() -> String { pair("Enter an amount above the limit the session has now.", "지금 한도보다 큰 금액을 입력해 주세요.") }
    static func notSent() -> String { pair("This step could not be sent.", "이 작업을 보내지 못했어요.") }
    static func unreadable() -> String { pair("This phone cannot read the computer's answer.", "컴퓨터의 답을 이 휴대폰에서 읽을 수 없어요.") }
    static func unsure(_ reason: String) -> String {
        pair("\(reason) It may still have happened. Refresh the session before you try again.",
             "\(reason) 이미 처리됐을 수 있어요. 다시 시도하기 전에 세션을 새로 고쳐 주세요.")
    }
    static func summary(needsYou: Int, working: Int) -> String? {
        switch (needsYou, working) {
        case (0, 0): nil
        case (_, 0): pair("\(needsYou) waiting for you", "확인 필요 \(needsYou)개")
        case (0, _): pair("\(working) working", "작업 중 \(working)개")
        default: pair("\(needsYou) waiting for you, \(working) working", "확인 필요 \(needsYou)개, 작업 중 \(working)개")
        }
    }

    static func badge(_ key: String) -> String {
        switch key {
        case "submitting": pair("Starting", "시작하는 중")
        case "booting": pair("Machine starting", "기기 시작 중")
        case "running": pair("Working", "작업 중")
        case "waiting_input": pair("Waiting for you", "답변 필요")
        case "budget_paused": pair("Stopped at its cost limit", "비용 한도에서 멈춤")
        case "pr_ready": pair("Pull request ready", "풀 리퀘스트 준비됨")
        case "sleeping": pair("Asleep", "잠자는 중")
        case "expired": pair("Expired", "만료됨")
        case "failed": pair("Failed", "실패")
        case "unconfirmed": pair("Not confirmed", "확인되지 않음")
        default: pair("Unknown state", "알 수 없는 상태")
        }
    }

    static func notice(_ key: String) -> String? {
        switch key {
        case "check_provider":
            pair("The provider may be running this session. Look there before you start another one.",
                 "프로바이더에서 이 세션이 실행 중일 수 있어요. 새로 시작하기 전에 그곳에서 확인해 주세요.")
        case "provider_unavailable":
            pair("This computer cannot reach the provider now, so it offers no steps.", "지금 이 컴퓨터가 프로바이더에 연결할 수 없어 할 수 있는 작업이 없어요.")
        case "state_unknown":
            pair("Update GOAT to see what this state means.", "이 상태의 의미를 보려면 GOAT를 업데이트해 주세요.")
        default: nil
        }
    }

    static func action(_ key: String) -> String? {
        switch key {
        case "wake": pair("Wake", "깨우기")
        case "raise_budget": pair("Raise cost limit", "비용 한도 올리기")
        case "sleep": pair("Let it sleep", "재우기")
        case "keep_awake": pair("Keep awake", "깨어 있게 두기")
        case "cancel_keep_awake": pair("Stop keeping awake", "깨어 있게 두기 끄기")
        case "stop": pair("Stop session", "세션 중지")
        default: nil
        }
    }

    static func confirm(_ key: String?) -> String {
        key == "ends_session"
            ? pair("Its work ends at the provider and cannot be continued.", "프로바이더에서 작업이 끝나고 다시 이어 갈 수 없어요.")
            : pair("The session's machine runs at the provider and can cost money.", "세션의 기기가 프로바이더에서 실행되며 비용이 들 수 있어요.")
    }

    static func cost(spent: Int?, limit: Int?) -> String? {
        let money = { (cents: Int) in (Decimal(cents) / 100).formatted(.currency(code: "USD").locale(GoatL10n.activeLocale)) }
        switch (spent.map(money), limit.map(money)) {
        case (let spent?, let limit?): return pair("\(spent) of \(limit)", "\(limit) 중 \(spent)")
        case (let spent?, nil): return pair("\(spent) spent", "\(spent) 사용")
        case (nil, let limit?): return pair("Limit \(limit)", "한도 \(limit)")
        case (nil, nil): return nil
        }
    }
}
