package si.goat.mobile.features.settings.secretproviders

import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

/** The accounts page of one computer. Main thread only. */
@Stable
internal class SecretProvidersController(private val client: SecretProvidersClient) {
    /** A removal that waits for a yes. With [uses], these places still read from the account. */
    data class Removal(val account: OnePasswordAccount, val uses: List<ProviderUse> = emptyList())

    var accounts by mutableStateOf<List<OnePasswordAccount>?>(null)
        private set
    var problem by mutableStateOf<ProvidersProblem?>(null)
        private set
    var isSaving by mutableStateOf(false)
        private set
    var testingId by mutableStateOf<String?>(null)
        private set
    var removal by mutableStateOf<Removal?>(null)
        private set
    val tests = mutableStateMapOf<String, ProviderTestResult>()
    val uses = mutableStateMapOf<String, List<ProviderUse>>()
    private var revision = ""

    suspend fun load() {
        problem = null
        take(client.list())
    }

    /** True when the computer stored the account. After a change made elsewhere the new list is shown, and the person decides again. */
    suspend fun save(account: OnePasswordAccount, isNew: Boolean): Boolean {
        val mistake = OnePasswordAccountRules.problem(account)
            ?: ProvidersProblem.INVALID_ID.takeIf { isNew && accounts.orEmpty().any { it.id == account.id } }
        if (mistake != null) {
            problem = mistake
            return false
        }
        return change { client.set(account, revision) } != null && run {
            tests.remove(account.id)
            true
        }
    }

    fun askToRemove(account: OnePasswordAccount) { removal = Removal(account) }

    fun cancelRemoval() { removal = null }

    /** The computer answers with the places when the account is in use, and removes nothing until the person said yes to those. */
    suspend fun confirmRemoval(): Boolean {
        val asked = removal ?: return false
        val inUseConfirmed = asked.uses.isNotEmpty()
        val reply = change { client.remove(asked.account.id, revision, inUseConfirmed) }
        removal = null
        if (reply == null) return false
        if (reply.accounts.none { it.id == asked.account.id }) return true
        val places = reply.uses.orEmpty()
        if (inUseConfirmed || places.isEmpty()) problem = ProvidersProblem.FAILED else removal = Removal(asked.account, places)
        return false
    }

    suspend fun test(account: OnePasswordAccount) {
        if (testingId != null) return
        testingId = account.id
        tests.remove(account.id)
        problem = null
        try {
            take(client.test(account.id))?.let { tests[account.id] = it.test ?: ProviderTestResult.FAILED }
        } finally {
            testingId = null
        }
    }

    suspend fun loadUses(account: OnePasswordAccount) {
        val reply = (client.whereUsed(account.id) as? ProvidersAnswer.Ok)?.reply ?: return
        uses[account.id] = reply.uses.orEmpty()
    }

    fun clearProblem() { problem = null }

    private suspend fun change(call: suspend () -> ProvidersAnswer): SecretProvidersReply? {
        if (isSaving) return null
        isSaving = true
        problem = null
        try {
            return take(call())
        } finally {
            isSaving = false
        }
    }

    private suspend fun take(answer: ProvidersAnswer): SecretProvidersReply? = when (answer) {
        is ProvidersAnswer.Ok -> answer.reply.also(::show)
        is ProvidersAnswer.Failed -> {
            if (answer.problem == ProvidersProblem.CHANGED) (client.list() as? ProvidersAnswer.Ok)?.let { show(it.reply) }
            problem = answer.problem
            null
        }
    }

    private fun show(reply: SecretProvidersReply) {
        revision = reply.revision
        accounts = reply.accounts
    }
}
