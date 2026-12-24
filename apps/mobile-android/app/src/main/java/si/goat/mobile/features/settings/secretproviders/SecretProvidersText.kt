package si.goat.mobile.features.settings.secretproviders

import android.content.res.Resources
import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import si.goat.mobile.R

/** Copy of the 1Password accounts page. The Korean and English words are those of the iOS app. */
class SecretProvidersText internal constructor(private val resources: Resources) {
    private fun t(@StringRes id: Int, vararg names: String): String = resources.getString(id, *names)

    val title = t(R.string.b30_op_title)
    val manage = t(R.string.b30_op_manage)
    val thisComputer = t(R.string.b30_op_this_computer)
    val intro = t(R.string.b30_op_intro)
    fun empty(machine: String) = t(R.string.b30_op_empty, machine)
    val loading = t(R.string.b30_op_loading)
    val add = t(R.string.b30_op_add)
    val edit = t(R.string.b29_account_edit)
    val remove = t(R.string.b30_op_remove)
    val removeAnyway = t(R.string.b30_op_remove_anyway)
    val cancel = t(R.string.b30_op_cancel)
    val save = t(R.string.b30_op_save)
    val saving = t(R.string.b30_op_saving)
    val retry = t(R.string.b30_op_retry)
    val test = t(R.string.b30_op_test)
    val testing = t(R.string.b30_op_testing)
    val idField = t(R.string.b30_op_id_field)
    val labelField = t(R.string.b30_op_label_field)
    val accountField = t(R.string.b30_op_account_field)
    val vaultField = t(R.string.b30_op_vault_field)
    val idHint = t(R.string.b30_op_id_hint)
    val usedBy = t(R.string.b30_op_used_by)
    val unused = t(R.string.b30_op_unused)

    fun use(use: ProviderUse) = when (use.kind) {
        ProviderUseKind.PROJECT -> t(R.string.b30_op_use_project, use.name)
        ProviderUseKind.MCP_SERVER -> t(R.string.b30_op_use_mcp, use.name)
        ProviderUseKind.OTHER -> use.name
    }

    fun removeTitle(name: String) = t(R.string.b30_op_remove_title, name)
    fun removeMessage(uses: List<ProviderUse>): String =
        if (uses.isEmpty()) t(R.string.b30_op_remove_unused) else t(R.string.b30_op_remove_used, uses.joinToString("\n", transform = ::use))

    fun result(result: ProviderTestResult) = t(
        when (result) {
            ProviderTestResult.OK -> R.string.b30_op_result_ok
            ProviderTestResult.CLI_MISSING -> R.string.b30_op_result_cli_missing
            ProviderTestResult.SIGNED_OUT -> R.string.b30_op_result_signed_out
            ProviderTestResult.VAULT_NOT_FOUND -> R.string.b30_op_result_no_vault
            ProviderTestResult.TIMED_OUT -> R.string.b30_op_result_timeout
            ProviderTestResult.BUSY -> R.string.b30_op_result_busy
            ProviderTestResult.FAILED -> R.string.b30_op_result_failed
        },
    )

    fun problem(problem: ProvidersProblem, machine: String) = when (problem) {
        ProvidersProblem.OFFLINE -> t(R.string.b30_op_problem_offline, machine)
        ProvidersProblem.NOT_SUPPORTED -> t(R.string.b30_op_problem_old, machine)
        ProvidersProblem.NOT_ALLOWED -> t(R.string.b30_op_problem_denied, machine)
        ProvidersProblem.CHANGED -> t(R.string.b30_op_problem_changed)
        ProvidersProblem.DAMAGED_FILE -> t(R.string.b30_op_problem_damaged, machine)
        ProvidersProblem.INVALID_ID -> t(R.string.b30_op_problem_id)
        ProvidersProblem.INVALID_LABEL -> t(R.string.b30_op_problem_label)
        ProvidersProblem.INVALID_ACCOUNT -> t(R.string.b30_op_problem_account)
        ProvidersProblem.INVALID_VAULT -> t(R.string.b30_op_problem_vault)
        ProvidersProblem.NOT_ACCEPTED -> t(R.string.b30_op_problem_refused)
        ProvidersProblem.FAILED -> t(R.string.b30_op_problem_failed)
    }
}

@Composable
internal fun rememberSecretProvidersText(): SecretProvidersText {
    val context = LocalContext.current
    val configuration = LocalConfiguration.current
    return remember(context, configuration) { SecretProvidersText(context.resources) }
}
