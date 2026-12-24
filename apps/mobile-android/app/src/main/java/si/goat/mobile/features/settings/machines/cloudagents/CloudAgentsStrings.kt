package si.goat.mobile.features.settings.machines.cloudagents

import java.text.NumberFormat
import java.util.Currency
import java.util.Locale

/** The words for the codes of the shared core, in English and Korean. */
internal class CloudAgentsStrings(private val locale: Locale) {
    private fun pair(en: String, ko: String): String = if (locale.language == "ko") ko else en

    val title get() = pair("Cloud agents", "클라우드 에이전트")
    val sessions get() = pair("Sessions", "세션")
    val loading get() = pair("Loading cloud sessions", "클라우드 세션 불러오는 중")
    val loadFailed get() = pair("Cloud sessions could not be loaded", "클라우드 세션을 불러오지 못했어요")
    val emptyTitle get() = pair("No cloud sessions", "클라우드 세션 없음")
    val emptyBody get() = pair("Sessions that this computer starts at a provider appear here.", "이 컴퓨터가 프로바이더에서 시작한 세션이 여기에 표시돼요.")
    val back get() = pair("Back", "뒤로")
    val cancel get() = pair("Cancel", "취소")
    val refresh get() = pair("Refresh", "새로 고침")
    val retry get() = pair("Try again", "다시 시도")
    val more get() = pair("Show more", "더 보기")
    val openPage get() = pair("Open at the provider", "프로바이더에서 열기")
    val openPullRequest get() = pair("Open pull request", "풀 리퀘스트 열기")
    val untitled get() = pair("Cloud session", "클라우드 세션")
    val newLimit get() = pair("New limit in US dollars", "새 한도(미국 달러)")

    fun problem(problem: CloudAgentsProblem): String = when (problem) {
        is CloudAgentsProblem.Refused -> problem.message
        is CloudAgentsProblem.Unsure -> pair(
            "${problem.message} It may still have happened. Refresh the session before you try again.",
            "${problem.message} 이미 처리됐을 수 있어요. 다시 시도하기 전에 세션을 새로 고쳐 주세요.",
        )
        CloudAgentsProblem.NotSent -> pair("This step could not be sent.", "이 작업을 보내지 못했어요.")
        CloudAgentsProblem.Unreadable -> pair("This phone cannot read the computer's answer.", "컴퓨터의 답을 이 휴대폰에서 읽을 수 없어요.")
        CloudAgentsProblem.LimitTooLow -> pair("Enter an amount above the limit the session has now.", "지금 한도보다 큰 금액을 입력해 주세요.")
    }

    fun summary(needsYou: Int, working: Int): String? = when {
        needsYou == 0 && working == 0 -> null
        working == 0 -> pair("$needsYou waiting for you", "확인 필요 ${needsYou}개")
        needsYou == 0 -> pair("$working working", "작업 중 ${working}개")
        else -> pair("$needsYou waiting for you, $working working", "확인 필요 ${needsYou}개, 작업 중 ${working}개")
    }

    fun badge(key: String): String = when (key) {
        "submitting" -> pair("Starting", "시작하는 중")
        "booting" -> pair("Machine starting", "머신 시작 중")
        "running" -> pair("Working", "작업 중")
        "waiting_input" -> pair("Waiting for you", "답변 필요")
        "budget_paused" -> pair("Stopped at its cost limit", "비용 한도에서 멈춤")
        "pr_ready" -> pair("Pull request ready", "풀 리퀘스트 준비됨")
        "sleeping" -> pair("Asleep", "잠자는 중")
        "expired" -> pair("Expired", "만료됨")
        "failed" -> pair("Failed", "실패")
        "unconfirmed" -> pair("Not confirmed", "확인되지 않음")
        else -> pair("Unknown state", "알 수 없는 상태")
    }

    fun notice(key: String): String? = when (key) {
        "check_provider" -> pair(
            "The provider may be running this session. Look there before you start another one.",
            "프로바이더에서 이 세션이 실행 중일 수 있어요. 새로 시작하기 전에 그곳에서 확인해 주세요.",
        )
        "provider_unavailable" -> pair(
            "This computer cannot reach the provider now, so it offers no steps.",
            "지금 이 컴퓨터가 프로바이더에 연결할 수 없어 할 수 있는 작업이 없어요.",
        )
        "state_unknown" -> pair("Update GOAT to see what this state means.", "이 상태의 의미를 보려면 GOAT를 업데이트해 주세요.")
        else -> null
    }

    fun action(key: String): String? = when (key) {
        "wake" -> pair("Wake", "깨우기")
        "raise_budget" -> pair("Raise cost limit", "비용 한도 올리기")
        "sleep" -> pair("Let it sleep", "재우기")
        "keep_awake" -> pair("Keep awake", "깨어 있게 두기")
        "cancel_keep_awake" -> pair("Stop keeping awake", "깨어 있게 두기 끄기")
        "stop" -> pair("Stop session", "세션 중지")
        else -> null
    }

    fun confirm(key: String?): String = if (key == "ends_session") {
        pair("Its work ends at the provider and cannot be continued.", "프로바이더에서 작업이 끝나고 다시 이어 갈 수 없어요.")
    } else {
        pair("The session's machine runs at the provider and can cost money.", "세션의 머신이 프로바이더에서 실행되며 비용이 들 수 있어요.")
    }

    fun cost(spentCents: Int?, limitCents: Int?): String? {
        val spent = spentCents?.let(::money)
        val limit = limitCents?.let(::money)
        return when {
            spent != null && limit != null -> pair("$spent of $limit", "$limit 중 $spent")
            spent != null -> pair("$spent spent", "$spent 사용")
            limit != null -> pair("Limit $limit", "한도 $limit")
            else -> null
        }
    }

    private fun money(cents: Int): String =
        NumberFormat.getCurrencyInstance(locale).apply { currency = Currency.getInstance("USD"); minimumFractionDigits = 2; maximumFractionDigits = 2 }
            .format(cents.toBigDecimal().movePointLeft(2))
}
