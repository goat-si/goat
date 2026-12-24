package si.goat.mobile.features.secrets

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.util.Locale
import kotlinx.coroutines.launch
import si.goat.mobile.designsystem.components.GoatCard
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme

/** Korean and English copy, word for word as in the web and iOS apps. */
internal class RemoteVaultText(private val ko: Boolean, targetMachine: String?) {
    private fun t(korean: String, english: String) = if (ko) korean else english
    private val machine = targetMachine ?: t("대상 컴퓨터", "the target computer")

    fun saved(host: String) =
        t("이 항목은 ${host}에 저장돼 있어요. 지금 작업은 ${machine}에서 하고 있어요.", "Saved on $host. This task is running on $machine.")
    fun runThere(host: String) = t("${host}에서 실행", "Run on $host")
    fun sendOnce(host: String) = t("${host}에서 1회 전달", "Send once from $host")
    val enterHere = t("직접 입력", "Enter it here")

    fun done(action: RemoteVaultAction, host: String) = when (action) {
        RemoteVaultAction.RUN_THERE -> t("이 단계를 ${host}에서 실행하라고 에이전트에게 알렸어요.", "The agent was told to run this step on $host.")
        RemoteVaultAction.SEND_ONCE -> t("${host}에서 한 번 보냈어요. ${machine}에는 저장하지 않아요.", "Sent once from $host. $machine does not save it.")
    }

    fun failed(failure: RemoteVaultFailure, host: String) = when (failure) {
        RemoteVaultFailure.APPROVE_THERE -> t(
            "${host}의 GOAT 창이나 ${host}에 연결된 휴대폰에서 이 요청을 열고 전달해 주세요.",
            "Open this request in the GOAT window on $host, or on a phone paired with $host, and send it from there.",
        )
        RemoteVaultFailure.ITEM_CHANGED -> t(
            "${host}에 이 항목이 없거나 여기서 쓸 수 없어요. 아무것도 보내지 않았어요.",
            "$host no longer has this item, or it cannot be used here. Nothing was sent.",
        )
        RemoteVaultFailure.REQUEST_CLOSED -> t("요청이 바뀌었거나 이미 끝났어요.", "This request changed or is already closed.")
        RemoteVaultFailure.OUTDATED -> t("${host}와 ${machine}의 GOAT를 업데이트하면 쓸 수 있어요.", "Update GOAT on $host and $machine to use this.")
        RemoteVaultFailure.UNKNOWN -> t(
            "이미 보냈을 수도 있어요. 다시 누르기 전에 작업을 확인해 주세요.",
            "It may have been sent. Check the task before you try again.",
        )
        RemoteVaultFailure.FAILED -> t(
            "처리하지 못했고, 아무것도 보내지 않았어요. 다시 시도해 주세요.",
            "That did not work, and nothing was sent. Try again.",
        )
    }
}

/** Says that an item for this request is saved on another machine, and offers to run the step there or to send it once. */
@Composable
internal fun RemoteVaultLocationBanner(flow: SecretAnswerFlow, enabled: Boolean) {
    val vault = flow.remoteVault ?: return
    val requestId = flow.draft.key.requestId
    val kind = flow.draft.kind
    val origin = flow.context.canonicalOrigin
    val helps = mayUseRemoteVault(kind, flow.context.oneTimeCode, vault.delivery, origin)
    val items by produceState(emptyList<RemoteVaultItem>(), requestId, origin, helps) {
        value = if (helps && origin != null) vault.calls.locate(vault.path(), requestId, origin) else emptyList()
    }
    RemoteVaultLocationPanel(items, flow.context.route.targetMachine, maySendRemoteVaultItem(kind), enabled) { item, action ->
        vault.calls.use(vault.path(), requestId, item, action)
    }
}

/** The banner itself, without a connection. */
@Composable
internal fun RemoteVaultLocationPanel(
    items: List<RemoteVaultItem>,
    machine: String?,
    maySend: Boolean,
    enabled: Boolean,
    /** Null when it worked. */
    perform: suspend (RemoteVaultItem, RemoteVaultAction) -> RemoteVaultFailure?,
) {
    var hidden by remember(items) { mutableStateOf(false) }
    var busy by remember(items) { mutableStateOf(false) }
    var done by remember(items) { mutableStateOf(false) }
    var notice by remember(items) { mutableStateOf<String?>(null) }
    if (hidden || items.isEmpty()) return

    val locales = LocalConfiguration.current.locales
    val korean = (if (locales.isEmpty) Locale.getDefault() else locales[0]).language == "ko"
    val text = remember(korean, machine) { RemoteVaultText(korean, machine) }
    val colors = GoatTheme.colors
    val type = GoatTheme.type
    val scope = rememberCoroutineScope()

    fun run(item: RemoteVaultItem, action: RemoteVaultAction) {
        if (busy) return
        busy = true
        notice = null
        scope.launch {
            val failure = perform(item, action)
            busy = false
            done = failure == null
            notice = failure?.let { text.failed(it, item.hostName) } ?: text.done(action, item.hostName)
        }
    }

    GoatCard(radius = GoatRadius.InboxCard, modifier = Modifier.fillMaxWidth()) {
        Column(verticalArrangement = Arrangement.spacedBy(14.dp)) {
            if (!done) {
                items.forEach { item ->
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(text.saved(item.hostName), style = type.body, color = colors.foreground)
                        displayLabel(item.label)?.let {
                            Text(it, style = type.caption, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                        val usable = enabled && !busy
                        GoatSecondaryButton(text.runThere(item.hostName), { run(item, RemoteVaultAction.RUN_THERE) }, enabled = usable, fullWidth = true)
                        if (maySend) {
                            GoatSecondaryButton(text.sendOnce(item.hostName), { run(item, RemoteVaultAction.SEND_ONCE) }, enabled = usable, fullWidth = true)
                        }
                        GoatSecondaryButton(text.enterHere, { hidden = true }, fullWidth = true)
                    }
                }
            }
            notice?.let {
                Text(it, style = type.caption, color = colors.foreground, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
            }
        }
    }
}
