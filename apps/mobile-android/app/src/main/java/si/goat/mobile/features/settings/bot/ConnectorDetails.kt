package si.goat.mobile.features.settings.bot

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject

/** What happens before a tool runs (crates/goat2-contracts/src/connector.rs ToolApprovalTier). */
internal enum class ToolApprovalTier(val wire: String) {
    ALWAYS_ALLOW("always_allow"),
    AUTO_REVIEW("auto_review"),
    NEEDS_APPROVAL("needs_approval"),
    BLOCKED("blocked"),
    ;

    companion object {
        fun of(wire: String?): ToolApprovalTier? = entries.firstOrNull { it.wire == wire }
    }
}

internal data class ConnectorTool(val name: String, val actionClass: SettingsActionClass) {
    val isReadOnly: Boolean get() = actionClass == SettingsActionClass.READ_ONLY

    /** Sending to other people and high-risk actions ask on every computer without a rule of their own. */
    private val asksByDefault: Boolean get() = actionClass == SettingsActionClass.EXTERNAL_SEND || actionClass == SettingsActionClass.HIGH_RISK

    /** The rule that applies (ToolApprovalTierPicker.tsx effectiveTier). Null for a write tool under the computer's current rules. */
    fun effectiveTier(own: ToolApprovalTier?, defaultWrite: ToolApprovalTier?): ToolApprovalTier? =
        own ?: (if (isReadOnly) ToolApprovalTier.ALWAYS_ALLOW else defaultWrite) ?: ToolApprovalTier.NEEDS_APPROVAL.takeIf { asksByDefault }
}

internal data class ConnectorAccount(val id: String, val label: String, val isDefault: Boolean, val needsSignIn: Boolean, val email: String? = null) {
    companion object {
        /** Null for an entry without an ID. The email is sent only by newer computers. */
        fun parse(account: JSONObject): ConnectorAccount? {
            val id = account.optString("id").ifBlank { return null }
            val email = sequenceOf("displayEmail", "email").map { if (account.isNull(it)) "" else account.optString(it).trim() }.firstOrNull { it.isNotEmpty() }
            return ConnectorAccount(id, account.optString("label").ifBlank { id }, account.optBoolean("isDefault"), account.optBoolean("needsSignIn"), email)
        }
    }
}

/** The parts of the connectors snapshot that only the Connectors page needs. */
internal data class ConnectorDetails(
    val tools: Map<String, List<ConnectorTool>> = emptyMap(),
    /** The rules set for single tools, by connector and tool name. */
    val tiers: Map<Pair<String, String>, ToolApprovalTier> = emptyMap(),
    val defaultWriteTier: ToolApprovalTier? = null,
    val accounts: Map<String, List<ConnectorAccount>> = emptyMap(),
    val instructions: Map<String, String> = emptyMap(),
    /** Null when the computer does not say. */
    val githubConnected: Boolean? = null,
    /** ConnectAppsInput.googleConnectionsOpen of the same answer. */
    val googleConnectionsOpen: Boolean = false,
) {
    companion object {
        fun parse(root: JSONObject): ConnectorDetails {
            val connectors = root.optJSONArray("connectors").objects()
            val tools = root.optJSONObject("connectorTools")
            return ConnectorDetails(
                tools = tools?.keys()?.asSequence()?.associateWith { id ->
                    tools.optJSONArray(id).objects().mapNotNull { tool ->
                        val name = tool.optString("toolName").ifBlank { return@mapNotNull null }
                        // An unknown kind of action is shown as a write, which never runs without a rule.
                        ConnectorTool(name, SettingsActionClass.entries.firstOrNull { it.wire == tool.optString("actionClass") } ?: SettingsActionClass.WRITE)
                    }
                }.orEmpty(),
                tiers = root.optJSONArray("toolTiers").objects().mapNotNull { rule ->
                    ToolApprovalTier.of(rule.optString("tier"))?.let { (rule.optString("connectorId") to rule.optString("toolName")) to it }
                }.toMap(),
                defaultWriteTier = ToolApprovalTier.of(root.optString("defaultWriteTier")),
                accounts = connectors.associate { connector ->
                    connector.optString("id") to connector.optJSONArray("accounts").objects().mapNotNull(ConnectorAccount::parse)
                },
                instructions = connectors.associate { it.optString("id") to if (it.isNull("customInstructions")) "" else it.optString("customInstructions") },
                githubConnected = root.optJSONArray("channels").objects().firstOrNull { it.optString("platform") == "github" }?.optBoolean("connected"),
            )
        }

        private fun JSONArray?.objects(): List<JSONObject> = if (this == null) emptyList() else (0 until length()).mapNotNull(::optJSONObject)
    }
}

/** The connector details of each computer as last read, next to the settings snapshot that carries the connector list. */
internal class ConnectorDetailsStore {
    private val latest = MutableStateFlow<Map<String, ConnectorDetails>>(emptyMap())
    val all: StateFlow<Map<String, ConnectorDetails>> = latest.asStateFlow()

    fun put(environmentId: String, details: ConnectorDetails) = latest.update { it + (environmentId to details) }

    fun remove(environmentId: String) = latest.update { it - environmentId }

    companion object {
        private val stores = java.util.Collections.synchronizedMap(java.util.WeakHashMap<Any, ConnectorDetailsStore>())

        /** One store per settings service, so the computers of a signed-out client do not stay. */
        fun of(service: Any): ConnectorDetailsStore = stores.getOrPut(service) { ConnectorDetailsStore() }
    }
}
