package si.goat.mobile.features.settings.bot.connectapps

import androidx.compose.runtime.Stable
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.transport.FleetMachine
import si.goat.mobile.core.transport.FleetStatus
import si.goat.mobile.features.settings.bot.ConnectorOAuthOutcome
import si.goat.mobile.features.settings.bot.mayFinishGoogleSignIn

internal enum class ConnectAppsPhase { LOADING, READY, OFFLINE, RELAYED, FAILED, NO_COMPUTER }

internal enum class ConnectAppsNoticeKind { SIGNED_IN, CANCELLED, SIGN_IN_FAILED, NO_BROWSER, NOT_STARTED_HERE, NOT_CHANGED, OFFLINE }

/** Something that just happened, shown until the next action. [detail] is the computer's own sentence. */
internal data class ConnectAppsNotice(val kind: ConnectAppsNoticeKind, val appName: String? = null, val detail: String? = null) {
    val isError: Boolean get() = kind != ConnectAppsNoticeKind.SIGNED_IN && kind != ConnectAppsNoticeKind.CANCELLED
}

internal data class ConnectAppsUiState(
    val machines: List<FleetMachine> = emptyList(),
    val machineId: String? = null,
    val phase: ConnectAppsPhase = ConnectAppsPhase.LOADING,
    val failure: String? = null,
    val view: ConnectAppsView = ConnectAppsView(),
    val filter: ConnectAppsFilter = ConnectAppsFilter(),
    /** The app whose page is open. */
    val openAppId: String? = null,
    /** The app whose own client is being entered. */
    val setupAppId: String? = null,
    /** The app that waits for the person to agree that its data goes to the chosen AI provider. */
    val consentAppId: String? = null,
    /** The AI named in that question. */
    val consentRecipient: AiRecipient? = null,
    /** The app a call is running for. One at a time, so two answers never cross. */
    val busyAppId: String? = null,
    val notice: ConnectAppsNotice? = null,
) {
    val machine: FleetMachine? get() = machines.firstOrNull { it.id == machineId }
    val openApp: ConnectApp? get() = view.app(openAppId)
    val setupApp: ConnectApp? get() = view.app(setupAppId)
    val consentApp: ConnectApp? get() = view.app(consentAppId)
}

/**
 * Connect apps for one computer at a time. It lives longer than the screen, so the header's dot, the screen and a sign-in that is
 * still in the browser share one answer. It starts nothing by itself and runs nothing in the background.
 */
@Stable
internal class ConnectAppsController(
    private val source: ConnectAppsSource,
    private val scope: CoroutineScope,
    private val projector: ConnectAppsProjector = ConnectAppsProjection,
    private val nowMs: () -> Long = System::currentTimeMillis,
) {
    private val current = MutableStateFlow(ConnectAppsUiState())
    val state: StateFlow<ConnectAppsUiState> = current.asStateFlow()

    private var input = ConnectAppsInput()
    private var local = ConnectAppsLocal()
    /** Apps that were connected when their new sign-in started: only its end says that it is over. */
    private var wasConnected = emptySet<String>()
    /** The signed-out account the sign-in at hand is for. Another one of the same app can stay signed out. */
    private var signingIn: String? = null
    /** Apps the person agreed to for the sign-in at hand, each for one [AiRecipient.fingerprint]. Connecting again asks again. */
    private var agreed = emptyMap<String, String>()
    private var loadJob: Job? = null
    private var loadedAtMs = 0L
    private var chosenByPerson = false
    private var lastPreferred: String? = null
    /** An app another page asked for by its connector, done once its computer has answered. */
    private var requested: Pair<String, Boolean>? = null

    /** Takes the paired computers. [preferredId] is the one the page behind shows, until the person picks another here. */
    fun machinesChanged(machines: List<FleetMachine>, preferredId: String?) {
        val before = current.value
        if (preferredId != lastPreferred) chosenByPerson = false
        lastPreferred = preferredId
        val kept = before.machineId?.takeIf { id -> (chosenByPerson || preferredId == null) && machines.any { it.id == id } }
        val next = kept ?: preferredId?.takeIf { id -> machines.any { it.id == id } }
            ?: machines.firstOrNull { it.status == FleetStatus.ONLINE }?.id ?: machines.firstOrNull()?.id
        current.update { it.copy(machines = machines) }
        if (next == before.machineId) {
            val cameBack = before.machine?.status != FleetStatus.ONLINE && current.value.machine?.status == FleetStatus.ONLINE
            if (cameBack && before.phase == ConnectAppsPhase.OFFLINE) refresh()
            if (next == null) current.update { it.copy(phase = ConnectAppsPhase.NO_COMPUTER) }
            return
        }
        switchTo(next)
    }

    fun selectMachine(id: String) {
        chosenByPerson = true
        if (id != current.value.machineId) switchTo(id)
    }

    private fun switchTo(id: String?) {
        loadJob?.cancel()
        input = ConnectAppsInput()
        local = ConnectAppsLocal()
        wasConnected = emptySet()
        agreed = emptyMap()
        requested = null
        loadedAtMs = 0L
        current.update {
            ConnectAppsUiState(
                machines = it.machines, machineId = id, filter = it.filter.copy(connectedOnly = false),
                phase = if (id == null) ConnectAppsPhase.NO_COMPUTER else ConnectAppsPhase.LOADING,
            )
        }
    }

    /** Asks the computer again. What is on screen stays until the answer is there. */
    fun refresh() {
        val machine = current.value.machineId ?: return
        loadJob?.cancel()
        if (current.value.phase != ConnectAppsPhase.READY) current.update { it.copy(phase = ConnectAppsPhase.LOADING, failure = null) }
        loadJob = scope.launch { load(machine) }
    }

    /** Reads the apps for the header's dot, unless that was done a moment ago. */
    fun refreshIfOld() {
        if (loadJob?.isActive == true || (loadedAtMs != 0L && nowMs() - loadedAtMs < FRESH_MS)) return
        refresh()
    }

    private suspend fun load(machine: String) {
        val answer = source.load(machine)
        if (current.value.machineId != machine) return
        loadedAtMs = nowMs()
        when (answer) {
            is ConnectAppsLoad.Ready -> {
                input = answer.input
                // The computer finished a sign-in whose return never reached the app.
                val host = hostView()
                val done = local.connecting.filter { id ->
                    val app = host.app(id)
                    id !in wasConnected && app?.state in setOf(ConnectAppState.CONNECTED, ConnectAppState.NEEDS_RECONSENT) &&
                        app?.accounts.orEmpty().none { it.id == signingIn && it.needsSignIn }
                }.toSet()
                agreed = agreed - done
                local = local.copy(connecting = local.connecting - done, failed = local.failed - done, cancelled = local.cancelled - done)
                show { it.copy(phase = ConnectAppsPhase.READY, failure = null) }
                requested?.let { (connectorId, ownClient) ->
                    requested = null
                    current.value.view.apps.firstOrNull { it.connectorId == connectorId }?.let { app ->
                        open(app.id)
                        if (ownClient) openSetup(app) else connect(app)
                    }
                }
            }
            ConnectAppsLoad.Offline -> current.update { it.copy(phase = ConnectAppsPhase.OFFLINE, failure = null) }
            ConnectAppsLoad.Relayed -> current.update { it.copy(phase = ConnectAppsPhase.RELAYED, failure = null) }
            is ConnectAppsLoad.Failed -> current.update { it.copy(phase = ConnectAppsPhase.FAILED, failure = answer.detail) }
        }
    }

    private fun hostView() = projector.project(input, ConnectAppsLocal())

    private fun show(change: (ConnectAppsUiState) -> ConnectAppsUiState = { it }) {
        val view = projector.project(input, local.copy(reconfirm = changedRecipients(), googleRulingMissing = !recipient().fromComputer))
        current.update {
            val next = change(it.copy(view = view))
            // A question or a setup for an app that can no longer be connected has nowhere to lead.
            if (next.consentApp?.unavailable == true || next.setupApp?.unavailable == true) next.copy(consentAppId = null, consentRecipient = null, setupAppId = null) else next
        }
    }

    /** Google apps the person agreed to for another provider, account or plan than the one in use now. An unknown one changes nothing. */
    private fun changedRecipients(): Set<String> {
        val machine = current.value.machineId ?: return emptySet()
        val now = input.recipientFor(source.aiRecipient(machine))
        if (now.fingerprint.isEmpty() || now.branch == AiTransferBranch.LOCAL_ONLY) return emptySet()
        return hostView().apps.filter { app -> app.sharesGoogleData && source.agreedFingerprint(machine, app.id).let { it != null && it != now.fingerprint } }.map { it.id }.toSet()
    }

    fun setQuery(query: String) = current.update { it.copy(filter = it.filter.copy(query = query)) }

    /** Null shows every topic. */
    fun setTopic(topic: ConnectAppTopic?) = current.update { it.copy(filter = it.filter.copy(topic = topic, connectedOnly = false)) }

    fun setConnectedOnly(on: Boolean) = current.update { it.copy(filter = it.filter.copy(topic = null, connectedOnly = on)) }

    /** Goes to one app as soon as the computer has answered: to its sign-in, or to entering the person's [ownClient]. */
    fun request(connectorId: String, ownClient: Boolean) { requested = connectorId to ownClient }

    fun open(appId: String) = current.update { it.copy(openAppId = appId, setupAppId = null) }
    fun dismissNotice() = current.update { it.copy(notice = null) }

    /** One step back inside the screen. False when only the list is left. */
    fun back(): Boolean {
        val now = current.value
        when {
            now.consentAppId != null -> declineConsent()
            now.setupAppId != null -> {
                agreed = agreed - now.setupAppId
                current.update { it.copy(setupAppId = null) }
            }
            now.openAppId != null -> current.update { it.copy(openAppId = null) }
            now.filter.connectedOnly -> setConnectedOnly(false)
            else -> return false
        }
        return true
    }

    /** The screen went away. A sign-in in the browser goes on. */
    fun closed() {
        agreed = agreed.filterKeys { it in local.connecting }
        requested = null
        current.update { it.copy(openAppId = null, setupAppId = null, consentAppId = null, consentRecipient = null, notice = null, filter = ConnectAppsFilter()) }
    }

    /** Does what the button of [app] says. Channels and reviews open their page, which the screen decides. */
    fun act(app: ConnectApp) {
        when (app.action) {
            ConnectAppAction.CONNECT, ConnectAppAction.SIGN_IN, ConnectAppAction.SET_UP, ConnectAppAction.SIGN_IN_AGAIN -> connect(app)
            ConnectAppAction.RETRY -> if (app.canInstall || app.turnedOff || (app.installed && app.signInMode != ConnectSignInMode.NONE)) {
                connect(app)
            } else {
                clearOutcome(app.id)
                refresh()
            }
            ConnectAppAction.REVIEW -> if (app.reconfirm) ask(app) else open(app.id)
            ConnectAppAction.MANAGE, ConnectAppAction.CONNECTING, ConnectAppAction.ADD_ON_COMPUTER, ConnectAppAction.UNAVAILABLE -> open(app.id)
        }
    }

    /** The one way to a sign-in: agree first when the app asks for it, then add or turn on what is missing, then sign in. */
    fun connect(app: ConnectApp) {
        when {
            app.unavailable || isGoogleShut(app) -> turnAway(app)
            asksToAgree(app) -> ask(app)
            !app.installed || app.turnedOff -> addOrTurnOn(app)
            app.signInMode == ConnectSignInMode.GUIDED_CLIENT && !app.hasOwnClient -> openSetup(app)
            else -> startSignIn(app)
        }
    }

    private fun recipient(): AiRecipient = input.recipientFor(current.value.machineId?.let(source::aiRecipient) ?: AiRecipient())

    /** True until the person agreed to the AI in use right now. A model on the computer itself gets nothing sent, so it needs no yes. */
    private fun asksToAgree(app: ConnectApp): Boolean {
        val recipient = recipient()
        return app.sharesGoogleData && recipient.branch != AiTransferBranch.LOCAL_ONLY && agreed[app.id] != recipient.fingerprint
    }

    private fun ask(app: ConnectApp, recipient: AiRecipient = recipient()) =
        if (isGoogleShut(app)) turnAway(app) else current.update { it.copy(consentAppId = app.id, consentRecipient = recipient, notice = null) }

    /** Asked again before every step of a connection, because [app] can be older than what the computer said last. */
    private fun isGoogleShut(app: ConnectApp): Boolean = app.sharesGoogleData && !isGoogleOpen()

    private fun isGoogleOpen(): Boolean = input.googleConnectionsOpen && recipient().fromComputer

    /** The page of the app says that it cannot be connected yet. */
    private fun turnAway(app: ConnectApp) {
        agreed = agreed - app.id
        current.update { it.copy(openAppId = app.id, setupAppId = null, consentAppId = null, consentRecipient = null) }
    }

    /** The person pressed the button, which waits for the box where one is needed. Nothing else may call this. */
    fun agree() {
        val app = current.value.consentApp ?: return
        val asked = current.value.consentRecipient ?: return
        if (asked.branch == AiTransferBranch.BLOCKED) return
        // The provider, account or plan changed while the question was open: that yes was for someone else.
        if (asked != recipient()) return ask(app)
        declineConsent()
        if (app.reconfirm) {
            run(app, connects = true) { machine ->
                recordAgreement(machine, app, app.connectorId.orEmpty(), asked.fingerprint)
            }
            return
        }
        agreed = agreed + (app.id to asked.fingerprint)
        connect(app)
    }

    /** A computer that keeps the yes gets it first. When it no longer fits, the apps are read again and the question starts over. */
    private suspend fun recordConsent(machine: String, app: ConnectApp, connectorId: String, recipient: AiRecipient): ConnectAppsResult {
        if (!recipient.fromComputer) return ConnectAppsResult.Done
        val result = source.recordConsent(machine, connectorId, recipient.fingerprint, consented = true)
        if (current.value.machineId != machine) return result
        if (result == ConnectAppsResult.Stale) askAgain(machine, app)
        if (result is ConnectAppsResult.Blocked) showBlocked(app, result.reason)
        return result
    }

    /** The computer's no, in the place of the question. */
    private fun showBlocked(app: ConnectApp, reason: AiBlockReason) {
        agreed = agreed - app.id
        ask(app, recipient().copy(branch = AiTransferBranch.BLOCKED, blockReason = reason, canAttestPaidKey = false))
    }

    private suspend fun askAgain(machine: String, app: ConnectApp) {
        if (current.value.machineId != machine) return
        agreed = agreed - app.id
        load(machine)
        if (current.value.machineId == machine) current.value.view.app(app.id)?.let { ask(it) }
    }

    /**
     * The person said that the Gemini key is a paid one. That is no consent: the computer changes its ruling and the question about
     * sending the data comes next.
     */
    fun confirmPaidKey() {
        val app = current.value.consentApp ?: return
        val asked = current.value.consentRecipient?.takeIf { it.canAttestPaidKey } ?: return
        val instance = asked.providerInstanceId ?: return
        declineConsent()
        run(app, readsItself = true, connects = true) { machine ->
            source.attestPaidKey(machine, instance, asked.fingerprint).also { if (it == ConnectAppsResult.Done || it == ConnectAppsResult.Stale) askAgain(machine, app) }
        }
    }

    /** Closing, going back and tapping outside all mean no. Nothing was sent and nothing opens. */
    fun declineConsent() = current.update { it.copy(consentAppId = null, consentRecipient = null) }

    /** The person's own client for an app, also for one that normally needs none. */
    fun openSetup(app: ConnectApp) = if (app.unavailable || isGoogleShut(app)) turnAway(app) else current.update { it.copy(setupAppId = app.id, notice = null) }

    private fun addOrTurnOn(app: ConnectApp) = run(app, readsItself = true, connects = true) { machine ->
        val connectorId = app.connectorId
        // An app that is still signed in works again the moment it is on, so the yes has to be there before.
        if (connectorId != null) recordAgreement(machine, app, connectorId, agreed[app.id]).let { if (it != ConnectAppsResult.Done || current.value.machineId != machine) return@run it }
        if (isGoogleShut(app)) {
            turnAway(app)
            return@run ConnectAppsResult.NeedsConsent
        }
        local = local.copy(failed = local.failed - app.id, cancelled = local.cancelled - app.id)
        val result = if (connectorId == null) source.install(machine, app.id) else source.setEnabled(machine, connectorId, true)
        if (result == ConnectAppsResult.Done) {
            load(machine)
            if (current.value.machineId != machine) return@run result
            val added = current.value.view.app(app.id)
            val id = added?.connectorId
            if (added != null && id != null && !added.needsReauth && added.action in setOf(ConnectAppAction.SIGN_IN, ConnectAppAction.SET_UP, ConnectAppAction.SIGN_IN_AGAIN)) {
                when (added.signInMode) {
                    ConnectSignInMode.GUIDED_CLIENT -> if (added.hasOwnClient) return@run beginSignIn(machine, added, id, agreementRecorded = connectorId != null) else openSetup(added)
                    ConnectSignInMode.ONE_TAP -> return@run beginSignIn(machine, added, id, agreementRecorded = connectorId != null)
                    ConnectSignInMode.NONE -> Unit
                }
            }
        }
        result
    }

    fun startSignIn(app: ConnectApp) {
        val connectorId = app.connectorId ?: return
        run(app, connects = true) { machine -> beginSignIn(machine, app, connectorId) }
    }

    /** Saves the person's own client, then signs in with it. The page stays open when the computer did not take it. */
    fun saveClientAndSignIn(app: ConnectApp, clientId: String, clientSecret: String?) {
        val connectorId = app.connectorId ?: return
        run(app, connects = true) { machine ->
            // A blank secret beside a new ID means that there is none. The computer reads a space as none and keeps no old one.
            val saved = source.saveClient(machine, connectorId, clientId, clientSecret?.ifBlank { null } ?: " ".takeIf { app.hasOwnClient })
            if (saved == ConnectAppsResult.Done) beginSignIn(machine, app, connectorId) else saved
        }
    }

    /** Keeps what the person agreed to, on the computer first. A model on the computer is remembered too: changing to another AI then asks. */
    private suspend fun recordAgreement(machine: String, app: ConnectApp, connectorId: String, agreedTo: String?): ConnectAppsResult {
        if (!app.sharesGoogleData) return ConnectAppsResult.Done
        val recipient = recipient()
        // The AI can change between the press and this call. A yes is never passed on to one that was not on screen.
        if (recipient.branch != AiTransferBranch.LOCAL_ONLY && recipient.fingerprint != agreedTo) {
            ask(app)
            return ConnectAppsResult.NeedsConsent
        }
        val result = if (recipient.branch == AiTransferBranch.LOCAL_ONLY) ConnectAppsResult.Done else recordConsent(machine, app, connectorId, recipient)
        if (result == ConnectAppsResult.Done) source.rememberAgreed(machine, app.id, recipient.fingerprint.ifEmpty { recipient.branch.wire })
        return result
    }

    private suspend fun beginSignIn(machine: String, app: ConnectApp, connectorId: String, agreementRecorded: Boolean = false): ConnectAppsResult {
        // The person went to another computer meanwhile. Its apps, its AI and its questions are not those of this call.
        if (current.value.machineId != machine) return ConnectAppsResult.Done
        if (asksToAgree(app)) {
            ask(app)
            return ConnectAppsResult.NeedsConsent
        }
        if (!agreementRecorded) recordAgreement(machine, app, connectorId, agreed[app.id]).let { if (it != ConnectAppsResult.Done || current.value.machineId != machine) return it }
        if (isGoogleShut(app)) {
            turnAway(app)
            return ConnectAppsResult.NeedsConsent
        }
        signingIn = app.accounts.firstOrNull { it.needsSignIn }?.id
        wasConnected = if (app.state == ConnectAppState.CONNECTED && !app.needsReauth) wasConnected + app.id else wasConnected - app.id
        // One browser, one sign-in: a new one takes the place of another that was left open.
        agreed = agreed - (local.connecting - app.id)
        local = ConnectAppsLocal(connecting = setOf(app.id), failed = local.failed - app.id, cancelled = local.cancelled - app.id)
        show()
        val result = source.signIn(machine, connectorId, app.signedOutAccountId) { current.value.machineId == machine && app.id in local.connecting && !isGoogleShut(app) }
        if (current.value.machineId != machine) return result
        if (isGoogleShut(app)) {
            local = local.copy(connecting = local.connecting - app.id)
            show()
            turnAway(app)
            return ConnectAppsResult.NeedsConsent
        }
        if (result == ConnectAppsResult.Done) {
            current.update { it.copy(setupAppId = null) }
        } else {
            val notTheApp = setOf(ConnectAppsResult.NeedsClient, ConnectAppsResult.Cancelled, ConnectAppsResult.Stale)
            local = local.copy(
                connecting = local.connecting - app.id, failed = if (result in notTheApp || result is ConnectAppsResult.Blocked) local.failed else local.failed + app.id,
                cancelled = if (result == ConnectAppsResult.Cancelled) local.cancelled + app.id else local.cancelled,
            )
            show { if (result == ConnectAppsResult.NeedsClient) it.copy(setupAppId = app.id) else it }
            when (result) {
                is ConnectAppsResult.Blocked -> showBlocked(app, result.reason)
                ConnectAppsResult.Stale -> askAgain(machine, app)
                ConnectAppsResult.Cancelled -> forgetCancelledSoon(app.id)
                else -> Unit
            }
        }
        return result
    }

    /** The browser came back to the app. The computer's own answer decides whether the app is connected. */
    fun signInReturned(outcome: ConnectorOAuthOutcome) {
        val ids = local.connecting
        val name = ids.singleOrNull()?.let { current.value.view.app(it)?.name }
        local = when (outcome) {
            ConnectorOAuthOutcome.OK -> ConnectAppsLocal()
            ConnectorOAuthOutcome.CANCELLED -> ConnectAppsLocal(cancelled = ids)
            ConnectorOAuthOutcome.ERROR -> ConnectAppsLocal(failed = ids)
        }
        wasConnected = emptySet()
        agreed = agreed - ids
        val kind = when (outcome) {
            ConnectorOAuthOutcome.OK -> ConnectAppsNoticeKind.SIGNED_IN
            ConnectorOAuthOutcome.CANCELLED -> ConnectAppsNoticeKind.CANCELLED
            ConnectorOAuthOutcome.ERROR -> ConnectAppsNoticeKind.SIGN_IN_FAILED
        }
        show { it.copy(notice = ConnectAppsNotice(kind, name)) }
        if (outcome == ConnectorOAuthOutcome.CANCELLED) ids.forEach(::forgetCancelledSoon)
        refresh()
    }

    /** That a sign-in was cancelled is worth a moment. Then the app offers what it offered before. */
    private fun forgetCancelledSoon(id: String) {
        scope.launch {
            delay(CANCELLED_SHOWN_MS)
            if (id !in local.cancelled) return@launch
            local = local.copy(cancelled = local.cancelled - id)
            show { if (it.notice?.kind == ConnectAppsNoticeKind.CANCELLED) it.copy(notice = null) else it }
        }
    }

    /** The app is in front again. A sign-in that ended on the computer shows up without a return. */
    fun resumed() {
        if (local.connecting.isNotEmpty()) refresh()
    }

    /** The person gave up on a sign-in that is still open in the browser. */
    fun cancelSignIn(app: ConnectApp) {
        local = local.copy(connecting = local.connecting - app.id, cancelled = local.cancelled + app.id)
        agreed = agreed - app.id
        show { it.copy(notice = ConnectAppsNotice(ConnectAppsNoticeKind.CANCELLED, app.name)) }
        forgetCancelledSoon(app.id)
    }

    fun finishSignIn(app: ConnectApp, address: String) {
        // Any address can be pasted on any page.
        if (!isGoogleShut(app) && !isGoogleOpen() && mayFinishGoogleSignIn(address, hasGoogleApp = input.installed.any { it.googleWorkspace })) {
            current.update { it.copy(notice = ConnectAppsNotice(ConnectAppsNoticeKind.NOT_STARTED_HERE, app.name)) }
            return
        }
        run(app, connects = true) { machine ->
            source.finishSignIn(machine, address).also {
                if (current.value.machineId != machine) return@also
                if (it == ConnectAppsResult.Done) {
                    clearOutcome(app.id)
                    current.update { now -> now.copy(notice = ConnectAppsNotice(ConnectAppsNoticeKind.SIGNED_IN, app.name)) }
                } else if (it == ConnectAppsResult.Cancelled) {
                    cancelSignIn(app)
                }
            }
        }
    }

    /** Asked again before leaving an app, because [app] can be older than what the computer said last. */
    private fun mustLeaveOnComputer(app: ConnectApp): Boolean = app.sharesGoogleData && input.googleDisconnectNeedsComputer

    fun signOut(app: ConnectApp, accountId: String? = null) = app.connectorId?.takeUnless { mustLeaveOnComputer(app) }?.let { id ->
        run(app) { machine -> source.signOut(machine, id, accountId).also { if (it == ConnectAppsResult.Done) forgetAgreement(machine, app) } }
    }

    /** Signs out and turns the app off, so no bot can use it and nothing asks to sign in again. */
    fun disconnect(app: ConnectApp) = app.connectorId?.takeUnless { mustLeaveOnComputer(app) }?.let { id ->
        run(app) { machine ->
            val recipient = recipient()
            val out = if (app.signedIn) source.signOut(machine, id) else ConnectAppsResult.Done
            if (out != ConnectAppsResult.Done) return@run out
            forgetAgreement(machine, app)
            // Taking back the yes is a courtesy to the computer: without the sign-in there is nothing left to send.
            if (app.sharesGoogleData && recipient.fromComputer) source.recordConsent(machine, id, recipient.fingerprint, consented = false)
            // Signed out already, so the screen has to say so even when turning off did not work.
            source.setEnabled(machine, id, false).also { if (it != ConnectAppsResult.Done) load(machine) }
        }
    }

    fun reconsent(app: ConnectApp) = app.connectorId?.let { id -> run(app, connects = true) { source.reconsent(it, id, app.surfaceHash) } }

    fun decide(app: ConnectApp, approve: Boolean) = app.approval?.let { approval -> run(app, connects = approve) { source.decide(it, approval, approve) } }

    private fun forgetAgreement(machine: String, app: ConnectApp) {
        if (current.value.machineId == machine) agreed = agreed - app.id
        source.rememberAgreed(machine, app.id, null)
    }

    private fun clearOutcome(id: String) {
        local = ConnectAppsLocal(local.connecting - id, local.failed - id, local.cancelled - id)
        wasConnected = wasConnected - id
        agreed = agreed - id
        show()
    }

    /** Runs one call and reads the apps again. [readsItself] leaves the reading to [call]. One that [connects] never runs for a Google app that is shut. */
    private fun run(app: ConnectApp, readsItself: Boolean = false, connects: Boolean = false, call: suspend (machine: String) -> ConnectAppsResult) {
        val machine = current.value.machineId ?: return
        if (connects && isGoogleShut(app)) return turnAway(app)
        if (current.value.busyAppId != null) return
        current.update { it.copy(busyAppId = app.id, notice = null) }
        scope.launch {
            try {
                val result = call(machine)
                if (current.value.machineId != machine) return@launch
                val notice = when (result) {
                    ConnectAppsResult.Done, ConnectAppsResult.NeedsClient, ConnectAppsResult.NeedsConsent, ConnectAppsResult.Stale, is ConnectAppsResult.Blocked -> null
                    ConnectAppsResult.Cancelled -> ConnectAppsNotice(ConnectAppsNoticeKind.CANCELLED, app.name)
                    ConnectAppsResult.Offline -> ConnectAppsNotice(ConnectAppsNoticeKind.OFFLINE, app.name)
                    ConnectAppsResult.NoBrowser -> ConnectAppsNotice(ConnectAppsNoticeKind.NO_BROWSER, app.name)
                    is ConnectAppsResult.Refused -> ConnectAppsNotice(ConnectAppsNoticeKind.NOT_CHANGED, app.name, result.detail)
                }
                if (notice != null) current.update { it.copy(notice = notice) }
                if (result == ConnectAppsResult.Done && !readsItself) load(machine)
            } finally {
                current.update { if (it.machineId == machine && it.busyAppId == app.id) it.copy(busyAppId = null) else it }
            }
        }
    }

    private companion object {
        const val FRESH_MS = 5 * 60_000L
        const val CANCELLED_SHOWN_MS = 5_000L
    }
}
