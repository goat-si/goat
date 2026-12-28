import Foundation

/// The words of the start page, for the codes of the shared core.
enum CloudStartText {
    private static func pair(_ en: GoatL10nSourceText, _ ko: GoatL10nSourceText) -> String { SettingsL10n.pair(en: en, ko: ko) }

    static func newSession() -> String { pair("New session", "새 세션") }
    static func handOff() -> String { pair("Hand off", "작업 넘기기") }
    static func start() -> String { pair("Start session", "세션 시작") }
    static func starting() -> String { pair("Starting", "시작 중") }
    static func messageLabel() -> String { pair("Task", "작업") }
    static func messageHint(isHandoff: Bool) -> String {
        isHandoff ? pair("What should the agent do next?", "에이전트가 다음에 무엇을 할까요?") : pair("What should the agent do?", "에이전트가 무엇을 할까요?")
    }
    static func account() -> String { pair("Account", "계정") }
    static func chooseAccount() -> String { pair("Choose an account", "계정 선택") }
    static func repository() -> String { pair("Repository", "저장소") }
    static func noRepository() -> String { pair("No repository", "저장소 없음") }
    static func branch() -> String { pair("Branch", "브랜치") }
    static func defaultBranch() -> String { pair("Default branch", "기본 브랜치") }
    static func model() -> String { pair("Model", "모델") }
    static func effort() -> String { pair("Effort", "추론 수준") }
    static func byDefault() -> String { pair("Default", "기본") }
    static func needsModel() -> String { pair("Choose a model first", "먼저 모델 선택") }
    static func noEfforts() -> String { pair("No effort levels", "추론 수준 없음") }
    static func checkAgain() -> String { pair("Check again", "다시 확인") }
    static func startAnyway() -> String { pair("Start anyway", "그래도 시작") }
    static func startAnother() -> String { pair("Start another", "하나 더 시작") }

    static func standing(_ code: String) -> String? {
        switch code {
        case "ready": nil
        case "limited": pair("At its limit. You can still try it.", "한도에 도달했어요. 그래도 시도할 수 있어요.")
        case "credential_missing": pair("Needs an API key", "API 키 필요")
        default: pair("Takes no new work", "새 작업을 받지 않음")
        }
    }

    /// Why nothing can start with the choice as it is. The name of what is gone is part of it.
    static func problem(_ form: CloudStartForm) -> String? {
        let provider = form.account?.provider ?? "", name = form.unavailable ?? ""
        return switch form.problem {
        case nil: nil
        case "model_gone":
            pair("\(provider) no longer offers \(name) to this account. Choose another model.",
                 "\(provider)에서 이 계정에 \(name) 모델을 더 이상 제공하지 않아요. 다른 모델을 선택해 주세요.")
        case "effort_gone":
            pair("The effort \(name) is no longer available for this model. Choose another effort.",
                 "이 모델에서 \(name) 추론 수준을 더 이상 쓸 수 없어요. 다른 수준을 선택해 주세요.")
        case "account_closed":
            pair("This account takes no new work. Choose another account.", "이 계정은 새 작업을 받지 않아요. 다른 계정을 선택해 주세요.")
        case "account_gone":
            pair("This account is no longer on the computer. Choose another account.", "이 계정이 컴퓨터에 더 이상 없어요. 다른 계정을 선택해 주세요.")
        default:
            form.accounts.contains(where: \.available)
                ? pair("Choose an account to start with.", "시작할 계정을 선택해 주세요.")
                : pair("No account can take work. Connect a provider on the computer first.", "작업을 받을 계정이 없어요. 먼저 컴퓨터에서 프로바이더를 연결해 주세요.")
        }
    }

    /// Why the core did not build the request.
    static func refusal(_ code: String) -> String {
        switch code {
        case "secret_in_message":
            pair("Cloud agents cannot read GOAT secrets. Remove the secret from the task.", "클라우드 에이전트는 GOAT 시크릿을 읽을 수 없어요. 작업에서 시크릿을 지워 주세요.")
        case "message_too_long":
            pair("The task is too long for a cloud agent.", "작업이 너무 길어 클라우드 에이전트에 보낼 수 없어요.")
        case "not_checked", "repository_blocked", "repository_unverified":
            pair("The repository has to be checked before a start.", "시작하기 전에 저장소를 확인해야 해요.")
        default: CloudAgentsText.notSent()
        }
    }

    static func checking(_ provider: String) -> String { pair("Checking what \(provider) can reach", "\(provider)의 접근 범위를 확인하는 중") }
    static func checkFailed(_ reason: String) -> String { pair("The check did not finish. \(reason)", "확인을 끝내지 못했어요. \(reason)") }

    static func access(_ code: String?, provider: String) -> String {
        switch code {
        case "accessible":
            pair("\(provider) can reach the repository. It starts from what is pushed, so other changes stay on the computer.",
                 "\(provider)에서 저장소에 접근할 수 있어요. 푸시된 내용에서 시작하고, 나머지 변경 사항은 컴퓨터에 남아요.")
        case "reauth_or_install_needed":
            pair("\(provider) has no access to this repository. Install or reconnect it on GitHub, then check again.",
                 "\(provider)에서 이 저장소에 접근할 수 없어요. GitHub에서 설치하거나 다시 연결한 뒤 다시 확인해 주세요.")
        case "sso_authorization_required":
            pair("The organization asks for single sign-on. Authorize the account there, then check again.",
                 "조직에서 싱글 사인온을 요구해요. 해당 페이지에서 계정을 승인한 뒤 다시 확인해 주세요.")
        case "org_mismatch_or_restricted":
            pair("The organization does not allow \(provider). An owner has to approve it, or use another account.",
                 "조직에서 \(provider) 사용을 허용하지 않아요. 소유자의 승인을 받거나 다른 계정을 써 주세요.")
        case "branch_not_on_remote":
            pair("The branch is not on the remote. Push it from the computer first.", "브랜치가 원격에 없어요. 먼저 컴퓨터에서 푸시해 주세요.")
        case "no_github_remote", "scratch_only":
            pair("Cloud agents work only on GitHub repositories.", "클라우드 에이전트는 GitHub 저장소에서만 작업해요.")
        default:
            pair("Access could not be verified. \(provider) may not reach the repository.", "접근 권한을 확인하지 못했어요. \(provider)에서 저장소에 접근하지 못할 수 있어요.")
        }
    }

    static func emptyFolder() -> String { pair("The agent gets an empty folder.", "에이전트는 빈 폴더에서 시작해요.") }

    static func cost(providerId: String?) -> String {
        providerId == "antigravityCloud"
            ? pair("Antigravity runs on a personal Gemini API key. Google bills its use to that key.", "Antigravity는 개인 Gemini API 키로 실행되고, 요금은 Google이 그 키로 청구해요.")
            : pair("The session runs at the provider and can cost money.", "세션은 프로바이더에서 실행되며 비용이 들 수 있어요.")
    }

    static func anotherTitle() -> String { pair("The outcome of an earlier start is not known.", "이전에 시작한 세션의 결과를 알 수 없어요.") }
    static func anotherBody() -> String {
        pair("It may be running and cost money. Look at the sessions before you start another.", "이미 실행 중이어서 비용이 들 수 있어요. 하나 더 시작하기 전에 세션 목록을 확인해 주세요.")
    }
    static func unsure(_ reason: String) -> String {
        pair("\(reason) The session may still have started. Look at the sessions before you start again.",
             "\(reason) 세션이 이미 시작됐을 수 있어요. 다시 시작하기 전에 세션 목록을 확인해 주세요.")
    }

    /// "Claude · Opus 5.6 · Extra High", what a start would run now.
    static func summary(_ form: CloudStartForm) -> String {
        let effort = form.choice.effort.map { value in form.efforts.first { $0.value == value }?.label ?? value }
        return [form.account?.provider, form.choice.model?.label ?? byDefault(), effort].compactMap { $0 }.joined(separator: " · ")
    }
}
