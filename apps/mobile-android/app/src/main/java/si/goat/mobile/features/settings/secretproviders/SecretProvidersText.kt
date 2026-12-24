package si.goat.mobile.features.settings.secretproviders

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalConfiguration
import java.util.Locale

/** Korean and English copy of the 1Password accounts page, word for word as in the iOS app. */
class SecretProvidersText internal constructor(private val ko: Boolean) {
    private fun t(korean: String, english: String) = if (ko) korean else english

    val title = t("1Password 계정", "1Password accounts")
    val manage = t("계정 관리", "Manage accounts")
    val thisComputer = t("이 컴퓨터", "This computer")
    val intro = t(
        "에이전트가 op:// 참조를 읽을 때 쓰는 계정이에요. 비밀번호나 키는 여기에 저장하지 않아요.",
        "Accounts that op:// references are read from. No password or key is stored here.",
    )
    fun empty(machine: String) = t("${machine}에 등록된 1Password 계정이 없어요.", "$machine has no 1Password account yet.")
    val loading = t("불러오는 중…", "Loading…")
    val add = t("계정 추가", "Add account")
    val edit = t("계정 편집", "Edit account")
    val remove = t("계정 제거", "Remove account")
    val removeAnyway = t("그래도 제거", "Remove anyway")
    val cancel = t("취소", "Cancel")
    val save = t("저장", "Save")
    val saving = t("저장하는 중…", "Saving…")
    val retry = t("다시 시도", "Try again")
    val test = t("연결 테스트", "Test connection")
    val testing = t("테스트 중. 컴퓨터에서 1Password 잠금을 풀어 주세요.", "Testing. Unlock 1Password on the computer if it asks.")
    val idField = t("이름 (예: work)", "Name (e.g. work)")
    val labelField = t("표시 이름 (선택)", "Label (optional)")
    val accountField = t("로그인 주소 (예: team.1password.com)", "Sign-in address (e.g. team.1password.com)")
    val vaultField = t("기본 보관함 (선택)", "Default vault (optional)")
    val idHint = t(
        "참조가 이 이름으로 계정을 찾아요. 영문, 숫자, -, _를 쓸 수 있고 나중에 바꿀 수 없어요.",
        "References find the account by this name. Letters, digits, - and _ work, and it cannot be changed later.",
    )
    val usedBy = t("사용하는 곳", "Used by")
    val unused = t("사용하는 곳이 없어요.", "Nothing uses it.")

    fun use(use: ProviderUse) = when (use.kind) {
        ProviderUseKind.PROJECT -> t("프로젝트 · ${use.name}", "Project · ${use.name}")
        ProviderUseKind.MCP_SERVER -> t("MCP 서버 · ${use.name}", "MCP server · ${use.name}")
        ProviderUseKind.OTHER -> use.name
    }

    fun removeTitle(name: String) = t("$name 계정을 제거할까요?", "Remove $name?")
    fun removeMessage(uses: List<ProviderUse>): String {
        if (uses.isEmpty()) return t("1Password의 항목은 그대로 있어요.", "Your items in 1Password stay as they are.")
        val places = uses.joinToString("\n", transform = ::use)
        return t(
            "아직 여기에서 사용해요.\n$places\n\n제거하면 이곳들이 값을 읽지 못하거나 컴퓨터의 기본 1Password 계정을 쓰게 돼요.",
            "It is still used here.\n$places\n\nWithout it, these cannot read their values, or use the computer's default 1Password account.",
        )
    }

    fun result(result: ProviderTestResult) = when (result) {
        ProviderTestResult.OK -> t("연결됐어요.", "Connected.")
        ProviderTestResult.CLI_MISSING ->
            t("이 컴퓨터에 1Password CLI(op)가 없어요. 설치한 뒤 다시 테스트해 주세요.", "The 1Password CLI (op) is not installed on this computer. Install it and test again.")
        ProviderTestResult.SIGNED_OUT -> t("1Password에 로그인되어 있지 않아요. 컴퓨터에서 로그인해 주세요.", "1Password is signed out. Sign in on the computer.")
        ProviderTestResult.VAULT_NOT_FOUND -> t("이 계정에 그 보관함이 없어요. 보관함 이름을 확인해 주세요.", "This account has no such vault. Check the vault name.")
        ProviderTestResult.TIMED_OUT ->
            t("시간 안에 응답이 없었어요. 컴퓨터에서 1Password 잠금을 풀고 다시 테스트해 주세요.", "No answer in time. Unlock 1Password on the computer and test again.")
        ProviderTestResult.BUSY -> t("다른 테스트가 진행 중이에요. 잠시 뒤 다시 시도해 주세요.", "Another test is running. Try again in a moment.")
        ProviderTestResult.FAILED -> t("연결하지 못했어요. 로그인 주소를 확인해 주세요.", "It could not connect. Check the sign-in address.")
    }

    fun problem(problem: ProvidersProblem, machine: String) = when (problem) {
        ProvidersProblem.OFFLINE -> t("${machine}에 연결되어 있지 않아요.", "$machine is not connected.")
        ProvidersProblem.NOT_SUPPORTED -> t("${machine}의 GOAT 2를 업데이트하면 여기에서 관리할 수 있어요.", "Update GOAT 2 on $machine to manage its accounts here.")
        ProvidersProblem.NOT_ALLOWED -> t("이 폰은 ${machine}의 설정을 바꿀 수 없어요.", "This phone may not change the settings of $machine.")
        ProvidersProblem.CHANGED ->
            t("다른 곳에서 계정을 바꿨거나 이 이름을 이미 써요. 새 목록을 확인하고 다시 해 주세요.", "The accounts were changed elsewhere, or the name is taken. Check the new list and try again.")
        ProvidersProblem.DAMAGED_FILE ->
            t("${machine}의 계정 목록을 읽지 못했어요. 그 컴퓨터의 secret-providers.json 파일을 확인해 주세요.", "The accounts of $machine could not be read. Check secret-providers.json on that computer.")
        ProvidersProblem.INVALID_ID ->
            t("이름은 영문, 숫자, -, _로 64자까지 쓸 수 있고 다른 계정과 달라야 해요.", "A name has up to 64 letters, digits, - and _, and differs from the other accounts.")
        ProvidersProblem.INVALID_LABEL -> t("표시 이름이 너무 길거나 쓸 수 없는 문자가 있어요.", "The label is too long or has characters that cannot be used.")
        ProvidersProblem.INVALID_ACCOUNT -> t("로그인 주소나 계정 ID가 올바르지 않아요.", "The sign-in address or account id is not valid.")
        ProvidersProblem.INVALID_VAULT -> t("보관함 이름이 올바르지 않아요.", "The vault name is not valid.")
        ProvidersProblem.NOT_ACCEPTED ->
            t("컴퓨터가 이 내용을 받지 않았어요. 로그인 주소와 보관함 이름을 확인해 주세요.", "The computer did not accept this. Check the sign-in address and the vault name.")
        ProvidersProblem.FAILED -> t("변경하지 못했어요. 다시 시도해 주세요.", "The change did not work. Try again.")
    }

    companion object {
        private val korean = SecretProvidersText(ko = true)
        private val english = SecretProvidersText(ko = false)

        fun of(locale: Locale): SecretProvidersText = if (locale.language == "ko") korean else english
    }
}

@Composable
internal fun rememberSecretProvidersText(): SecretProvidersText {
    val locales = LocalConfiguration.current.locales
    return remember(locales) { SecretProvidersText.of(if (locales.isEmpty) Locale.getDefault() else locales[0]) }
}
