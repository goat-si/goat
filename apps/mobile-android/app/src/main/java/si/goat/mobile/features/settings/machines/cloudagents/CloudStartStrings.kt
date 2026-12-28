package si.goat.mobile.features.settings.machines.cloudagents

import java.util.Locale

/** The words of the start page, for the codes of the shared core, in English and Korean. */
internal class CloudStartStrings(private val locale: Locale) {
    private val agents = CloudAgentsStrings(locale)
    private fun pair(en: String, ko: String): String = if (locale.language == "ko") ko else en

    val newSession get() = pair("New session", "새 세션")
    val handOff get() = pair("Hand off", "작업 넘기기")
    val start get() = pair("Start session", "세션 시작")
    val starting get() = pair("Starting", "시작 중")
    val task get() = pair("Task", "작업")
    fun taskHint(isHandoff: Boolean) =
        if (isHandoff) pair("What should the agent do next?", "에이전트가 다음에 무엇을 할까요?") else pair("What should the agent do?", "에이전트가 무엇을 할까요?")
    val account get() = pair("Account", "계정")
    val chooseAccount get() = pair("Choose an account", "계정 선택")
    val repository get() = pair("Repository", "저장소")
    val noRepository get() = pair("No repository", "저장소 없음")
    val branch get() = pair("Branch", "브랜치")
    val defaultBranch get() = pair("Default branch", "기본 브랜치")
    val model get() = pair("Model", "모델")
    val effort get() = pair("Effort", "추론 수준")
    val byDefault get() = pair("Default", "기본")
    val needsModel get() = pair("Choose a model first", "먼저 모델 선택")
    val noEfforts get() = pair("No effort levels", "추론 수준 없음")
    val checkAgain get() = pair("Check again", "다시 확인")
    val startAnyway get() = pair("Start anyway", "그래도 시작")
    val startAnother get() = pair("Start another", "하나 더 시작")
    val emptyFolder get() = pair("The agent gets an empty folder.", "에이전트는 빈 폴더에서 시작해요.")
    val anotherTitle get() = pair("The outcome of an earlier start is not known.", "이전에 시작한 세션의 결과를 알 수 없어요.")
    val anotherBody
        get() = pair(
            "It may be running and cost money. Look at the sessions before you start another.",
            "이미 실행 중이어서 비용이 들 수 있어요. 하나 더 시작하기 전에 세션 목록을 확인해 주세요.",
        )

    fun standing(code: String): String? = when (code) {
        "ready" -> null
        "limited" -> pair("At its limit. You can still try it.", "한도에 도달했어요. 그래도 시도할 수 있어요.")
        "credential_missing" -> pair("Needs an API key", "API 키 필요")
        else -> pair("Takes no new work", "새 작업을 받지 않음")
    }

    /** Why nothing can start with the choice as it is. The name of what is gone is part of it. */
    fun problem(form: CloudStartForm): String? {
        val provider = form.account?.provider.orEmpty()
        val name = form.unavailable.orEmpty()
        return when (form.problem) {
            null -> null
            "model_gone" -> pair(
                "$provider no longer offers $name to this account. Choose another model.",
                "${provider}에서 이 계정에 $name 모델을 더 이상 제공하지 않아요. 다른 모델을 선택해 주세요.",
            )
            "effort_gone" -> pair(
                "The effort $name is no longer available for this model. Choose another effort.",
                "이 모델에서 $name 추론 수준을 더 이상 쓸 수 없어요. 다른 수준을 선택해 주세요.",
            )
            "account_closed" -> pair("This account takes no new work. Choose another account.", "이 계정은 새 작업을 받지 않아요. 다른 계정을 선택해 주세요.")
            "account_gone" -> pair(
                "This account is no longer on the computer. Choose another account.", "이 계정이 컴퓨터에 더 이상 없어요. 다른 계정을 선택해 주세요.",
            )
            else -> if (form.accounts.any { it.available }) {
                pair("Choose an account to start with.", "시작할 계정을 선택해 주세요.")
            } else {
                pair("No account can take work. Connect a provider on the computer first.", "작업을 받을 계정이 없어요. 먼저 컴퓨터에서 프로바이더를 연결해 주세요.")
            }
        }
    }

    fun notice(notice: CloudStartNotice): String = when (notice) {
        is CloudStartNotice.Failed -> agents.problem(notice.problem)
        is CloudStartNotice.Unsure -> agents.problem(notice.problem).let {
            pair(
                "$it The session may still have started. Look at the sessions before you start again.",
                "$it 세션이 이미 시작됐을 수 있어요. 다시 시작하기 전에 세션 목록을 확인해 주세요.",
            )
        }
        is CloudStartNotice.Refused -> when (notice.code) {
            "secret_in_message" -> pair(
                "Cloud agents cannot read GOAT secrets. Remove the secret from the task.", "클라우드 에이전트는 GOAT 시크릿을 읽을 수 없어요. 작업에서 시크릿을 지워 주세요.",
            )
            "message_too_long" -> pair("The task is too long for a cloud agent.", "작업이 너무 길어 클라우드 에이전트에 보낼 수 없어요.")
            "not_checked", "repository_blocked", "repository_unverified" ->
                pair("The repository has to be checked before a start.", "시작하기 전에 저장소를 확인해야 해요.")
            else -> agents.problem(CloudAgentsProblem.NotSent)
        }
    }

    fun checking(provider: String) = pair("Checking what $provider can reach", "${provider}의 접근 범위를 확인하는 중")

    fun checkFailed(problem: CloudAgentsProblem) =
        agents.problem(problem).let { pair("The check did not finish. $it", "확인을 끝내지 못했어요. $it") }

    fun access(code: String?, provider: String): String = when (code) {
        "accessible" -> pair(
            "$provider can reach the repository. It starts from what is pushed, so other changes stay on the computer.",
            "${provider}에서 저장소에 접근할 수 있어요. 푸시된 내용에서 시작하고, 나머지 변경 사항은 컴퓨터에 남아요.",
        )
        "reauth_or_install_needed" -> pair(
            "$provider has no access to this repository. Install or reconnect it on GitHub, then check again.",
            "${provider}에서 이 저장소에 접근할 수 없어요. GitHub에서 설치하거나 다시 연결한 뒤 다시 확인해 주세요.",
        )
        "sso_authorization_required" -> pair(
            "The organization asks for single sign-on. Authorize the account there, then check again.",
            "조직에서 싱글 사인온을 요구해요. 해당 페이지에서 계정을 승인한 뒤 다시 확인해 주세요.",
        )
        "org_mismatch_or_restricted" -> pair(
            "The organization does not allow $provider. An owner has to approve it, or use another account.",
            "조직에서 $provider 사용을 허용하지 않아요. 소유자의 승인을 받거나 다른 계정을 써 주세요.",
        )
        "branch_not_on_remote" -> pair("The branch is not on the remote. Push it from the computer first.", "브랜치가 원격에 없어요. 먼저 컴퓨터에서 푸시해 주세요.")
        "no_github_remote", "scratch_only" -> pair("Cloud agents work only on GitHub repositories.", "클라우드 에이전트는 GitHub 저장소에서만 작업해요.")
        else -> pair(
            "Access could not be verified. $provider may not reach the repository.", "접근 권한을 확인하지 못했어요. ${provider}에서 저장소에 접근하지 못할 수 있어요.",
        )
    }

    fun cost(providerId: String?): String = if (providerId == "antigravityCloud") {
        pair("Antigravity runs on a personal Gemini API key. Google bills its use to that key.", "Antigravity는 개인 Gemini API 키로 실행되고, 요금은 Google이 그 키로 청구해요.")
    } else {
        pair("The session runs at the provider and can cost money.", "세션은 프로바이더에서 실행되며 비용이 들 수 있어요.")
    }

    /** "Claude · Opus 5.6 · Extra High", what a start would run now. */
    fun summary(form: CloudStartForm): String {
        val effort = form.choice.effort?.let { value -> form.efforts.firstOrNull { it.value == value }?.label ?: value }
        return listOfNotNull(form.account?.provider, form.choice.model?.label ?: byDefault, effort).joinToString(" · ")
    }
}
