package si.goat.mobile.features.threads

import si.goat.mobile.core.rpc.LiveRequestWire.putAnswer
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.DirectInboxUniFfi
import si.goat.mobile.core.ffi.InboxAction
import si.goat.mobile.core.ffi.InboxCommand
import si.goat.mobile.core.ffi.InboxKind
import si.goat.mobile.core.ffi.InboxPhase
import si.goat.mobile.core.ffi.InboxRef
import si.goat.mobile.core.ffi.InboxRefusal
import si.goat.mobile.core.ffi.InboxRoute
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.InboxItemKind
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientActions
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.LoggedRequest
import si.goat.mobile.core.rpc.ThreadLogNotes
import si.goat.mobile.core.rpc.optNullableString
import si.goat.mobile.core.rpc.stateInWhileSubscribedOnDemand
import si.goat.mobile.core.transport.joinReads
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.inbox.InboxDecisionOption
import si.goat.mobile.features.inbox.InboxHandoffAction
import si.goat.mobile.features.inbox.InboxHandoffHuman
import si.goat.mobile.features.inbox.InboxHandoffKind
import si.goat.mobile.features.inbox.InboxQuestionAnswer
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.features.inbox.InboxResponseCapability
import si.goat.mobile.features.inbox.InboxRouting
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.inbox.InboxSecretProvider
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.features.inbox.showsRequest
import si.goat.mobile.features.inbox.parseHandoffHumanFromJson
import si.goat.mobile.features.threads.list.ThreadHostAccessSnapshot
import si.goat.mobile.features.threads.list.ThreadHostAccessStore
import si.goat.mobile.features.secrets.onePasswordProviders
import si.goat.mobile.features.settings.secretproviders.OnePasswordAccounts

/**
 * Live [InboxQueueClient], [ThreadsListActionsClient], and [ThreadControlOperationsClient]
 * implementation for [LiveGoatCoreClient], routing Decisions, Handoffs, Secrets, Custom Snooze,
 * Rename, Settle, Pin, Archive, Delete, Fork, and PAR-07 thread control mutations over canonical
 * GOAT 2 host RPCs.
 */
internal class LiveInboxAndThreadsActions(
    internal val runtime: LiveGoatCoreClientRuntime,
    private val actions: LiveGoatCoreClientActions,
) : ThreadControlOperationsBase(), InboxQueueClient, ThreadsListActionsClient {

    init {
        runtime.frames.threadFrames.live.onGap = { environmentId, subId, itemId ->
            ThreadControlWireCodec.resyncItemFrame(subId, itemId)?.let { runtime.sendFireAndForgetFrame(environmentId, it) }
        }
    }

    private val openedSecretIds = MutableStateFlow<Set<String>>(emptySet())
    /** By item id. The next request of the same thread and kind can come under the same item id, so each names its request. */
    private val openedHandoffsById = MutableStateFlow<Map<String, OpenedHandoff>>(emptyMap())

    private class OpenedHandoff(val requestId: String, val human: InboxHandoffHuman)
    private val handoffOpenGenById = ConcurrentHashMap<String, Long>()
    private val core = DirectInboxUniFfi
    private val cards = LiveInboxCards(runtime).also { runtime.frames.inbox.onListed = it::list }

    private fun buildInboxQueueSnapshot(
        snap: si.goat.mobile.core.models.WorkspaceSnapshot,
        openedSecrets: Set<String>,
        openedHandoffs: Map<String, OpenedHandoff>,
        cards: Map<String, InboxCard>,
        access: ThreadHostAccessSnapshot,
        logged: Map<Pair<String, String>, LoggedRequest>,
    ): InboxQueueSnapshot {
        if (snap.inboxItems.isEmpty()) return InboxQueueSnapshot(items = emptyList(), isLoading = snap.isLoading)
        val hostsById = snap.hosts.associateBy { it.id }
        val neededThreadIds = HashSet<String>(snap.inboxItems.size * 2)
        for (item in snap.inboxItems) {
            if (cards[item.id]?.listing?.meta?.threadTitle.isNullOrBlank()) {
                neededThreadIds.add(item.threadId)
            }
        }
        val threadTitlesById = if (neededThreadIds.isEmpty()) {
            emptyMap()
        } else {
            HashMap<String, String>(neededThreadIds.size * 2).apply {
                for (thread in snap.threads) {
                    if (thread.id in neededThreadIds) put(thread.id, thread.title)
                }
            }
        }
        val items = snap.inboxItems.map { item ->
            // Without a card it is what the phone saved about its last connection.
            val card = cards[item.id]
            val row = card?.listing?.row
            val meta = card?.listing?.meta
            val parsed = HostScopedThreadId.parse(item.threadId, meta?.environmentId.orEmpty())
            val transportEnvId = meta?.environmentId?.ifBlank { null } ?: parsed.environmentId.ifBlank { null }
            val targetEnvId = meta?.remoteMachineNodeId?.ifBlank { null } ?: transportEnvId
            val machineId = targetEnvId.orEmpty()
            val machineLabel = meta?.remoteMachineName?.ifBlank { null }
                ?: targetEnvId?.let { hostsById[it]?.name }
                ?: transportEnvId?.let { hostsById[it]?.name }
                ?: snap.activeEnvironmentName.orEmpty()
            val resolvedThreadTitle = meta?.threadTitle?.takeIf { it.isNotBlank() }
                ?: threadTitlesById[item.threadId]?.takeIf { it.isNotBlank() }
                ?: item.title
            val kind = when (row?.facts?.kind) {
                InboxKind.APPROVAL -> InboxQueueKind.APPROVAL
                InboxKind.QUESTION -> InboxQueueKind.QUESTION
                InboxKind.DECISION, InboxKind.RESEND -> InboxQueueKind.DECISION
                InboxKind.HANDOFF, InboxKind.SIGNIN -> InboxQueueKind.HANDOFF
                InboxKind.SECRET -> InboxQueueKind.SECRET
                InboxKind.UNSUPPORTED, null -> when (item.kind) {
                    InboxItemKind.APPROVAL -> InboxQueueKind.APPROVAL
                    InboxItemKind.QUESTION -> InboxQueueKind.QUESTION
                    InboxItemKind.DECISION, InboxItemKind.FAILURE, InboxItemKind.MENTION, InboxItemKind.RUN_ACTIVE, InboxItemKind.RUN_DONE ->
                        InboxQueueKind.DECISION
                }
            }
            val handoffActions = when (row?.facts?.kind) {
                InboxKind.SIGNIN -> setOf(InboxHandoffAction.OPENED, InboxHandoffAction.COMPLETED, InboxHandoffAction.DECLINED, InboxHandoffAction.CANCELLED)
                InboxKind.HANDOFF -> setOf(InboxHandoffAction.OPENED, InboxHandoffAction.COMPLETED, InboxHandoffAction.CANCELLED)
                else -> emptySet()
            }
            val decisionOptions = meta?.options.orEmpty().map { (id, label) ->
                InboxDecisionOption(id = id, label = label, consequence = meta?.optionConsequences?.get(id))
            }
            val secretProviders = if (kind == InboxQueueKind.SECRET) {
                onePasswordProviders(OnePasswordAccounts.of(targetEnvId.orEmpty()))
            } else {
                emptyList()
            }
            val secretPrivacyNote = if (kind == InboxQueueKind.SECRET) {
                val hostLabel = machineLabel.ifBlank { "your computer" }
                "Stored encrypted on $hostLabel. Never sent to the model or logs."
            } else {
                null
            }
            val phase = card?.track?.phase ?: InboxPhase.READY
            val rawThreadId = row?.threadId?.ifBlank { null } ?: parsed.threadId.ifBlank { item.threadId }
            // The computer did not find the item. Its row looks like an agent's own approval, which has none, and only the thread tells the two apart.
            val known = if (kind == InboxQueueKind.APPROVAL) logged[rawThreadId to row?.requestId.orEmpty()] else null
            val isItemMissing = meta?.isItemListed == false && known?.lacksItem == true
            // One call of a script may wait here. Only the thread says which one, and an open card reads it.
            val isCallUnknown = meta?.isSingleCall == true && known == null
            InboxQueueItem(
                id = item.id,
                kind = kind,
                machineId = machineId,
                machineLabel = machineLabel,
                threadTitle = resolvedThreadTitle,
                title = item.title,
                environmentId = targetEnvId,
                requestId = if (row != null) row.requestId else item.id,
                threadId = rawThreadId,
                detail = item.summary,
                routing = meta?.routing ?: InboxRouting(),
                approvalOptions = row?.let { meta?.approvalOptions?.answerable(it.facts) },
                approvalReason = meta?.approvalReason,
                isTextCut = meta?.isTextCut == true || isItemMissing || isCallUnknown,
                codeCell = known?.codeCell,
                approvalRequestKind = meta?.approvalRequestKind,
                questions = meta?.questions.orEmpty(),
                routedToAgent = row?.routedToParent == true,
                // The computer that takes the answer decides what this phone may do.
                canOperate = (row?.routeEnvironmentId ?: transportEnvId)?.let { access.byEnvironment[it] }?.canOperate == true,
                responding = phase == InboxPhase.SUBMITTING,
                responseCapability = when {
                    phase == InboxPhase.READY || phase == InboxPhase.SUBMITTING -> InboxResponseCapability.LIVE
                    phase == InboxPhase.UNSUPPORTED && card?.request?.hasEnded == true -> InboxResponseCapability.NOT_RESUMABLE
                    else -> InboxResponseCapability.OTHER
                },
                requestState = phase,
                decisionOptions = decisionOptions,
                decisionRecommended = meta?.recommended,
                handoffActions = handoffActions,
                handoffLocation = meta?.handoffLocation, handoffNeed = meta?.handoffNeed, handoffTabId = meta?.handoffTabId,
                handoffKind = meta?.handoffKind ?: InboxHandoffKind.STEP,
                handoffCanTarget = true,
                secretKind = meta?.secretKind ?: InboxSecretKind.SECRET,
                secretPendingHandoff = kind == InboxQueueKind.SECRET && meta?.secretPendingHandoff == true && item.id !in openedSecrets,
                secretProviders = secretProviders,
                secretPlaceholder = meta?.secretPlaceholder,
                secretCanAnswer = kind == InboxQueueKind.SECRET,
                secretPrivacyNote = secretPrivacyNote,
            ).let { summary -> card?.request?.takeIf { summary.showsRequest() }?.fill(summary, card.held) ?: summary }.let { shown ->
                // It names only choices that this version or the computer does not take.
                if (shown.kind == InboxQueueKind.APPROVAL && shown.approvalOptions?.isEmpty() == true) shown.copy(responseCapability = InboxResponseCapability.OTHER) else shown
            }.let { shown -> if (shown.isTextCut) shown.copy(approvalOptions = shown.groupedApprovalOptions.withoutAllowing()) else shown }.let { shown ->
                val human = openedHandoffs[item.id]?.takeIf { it.requestId == shown.requestId }?.human
                if (human == null) shown else shown.copy(handoffOpened = true, handoffHuman = human, handoffLocation = human.location)
            }
        }
        return InboxQueueSnapshot(items = items, isLoading = snap.isLoading)
    }

    override val inboxQueue: StateFlow<InboxQueueSnapshot> = combine(
        runtime.workspaceFlow,
        openedSecretIds,
        openedHandoffsById,
        cards.cards,
        combine(ThreadHostAccessStore.snapshot, ThreadLogNotes.version.map { ThreadLogNotes.loggedRequests() }.distinctUntilChanged()) { access, logged -> access to logged },
    ) { snap, openedSecrets, openedHandoffs, cards, (access, logged) ->
        val liveIds = snap.inboxItems.mapTo(HashSet(snap.inboxItems.size * 2)) { it.id }
        if (openedHandoffs.keys.any { it !in liveIds }) {
            openedHandoffsById.update { it.filterKeys { id -> id in liveIds } }
        }
        buildInboxQueueSnapshot(snap, openedSecrets, openedHandoffs.filterKeys { it in liveIds }, cards, access, logged)
    }.stateInWhileSubscribedOnDemand(runtime.scope, InboxQueueSnapshot()) {
        buildInboxQueueSnapshot(
            runtime.workspaceFlow.value, openedSecretIds.value, openedHandoffsById.value, cards.cards.value, ThreadHostAccessStore.snapshot.value,
            ThreadLogNotes.loggedRequests(),
        )
    }

    override fun openInboxRequest(itemId: String) = cards.open(itemId)
    override fun closeInboxRequest(itemId: String) = cards.close(itemId)
    override fun retryInboxRequest(itemId: String) = cards.retry(itemId)

    init {
        ThreadControlOperationsRegistry.register(inboxQueue, this)
    }

    /** Where one answer goes, and how it is sent. */
    private class Way(val route: InboxRoute.To, val command: InboxCommand, val key: String) {
        fun params(block: JSONObject.() -> Unit = {}): JSONObject = JSONObject().put("threadId", route.threadId).put("requestId", route.requestId).apply(block)
            .apply { route.machine?.let { put("machine", JSONObject().put("nodeId", it.nodeId).put("name", it.name)) } }
    }

    /**
     * Sends one answer to the request that [ref] names, or says why not. A summary is read from its thread first. [assumed] is the kind of a
     * request that no list has, and [content] tells one answer apart from another.
     */
    private suspend fun answer(
        ref: InboxRequestRef, action: InboxAction?, assumed: InboxKind, content: Any? = null, send: suspend (Way) -> CoreActionResult = { resolve(it) },
    ): CoreActionResult {
        val wanted = InboxRef(ref.environmentId.ifBlank { null }, ref.threadId.ifBlank { null }, ref.itemId.ifBlank { null }, ref.requestId.ifBlank { null })
        val inbox = runtime.frames.inbox
        val listing = inbox.find(wanted)
        val itemId = listing?.row?.itemId
        val loadedId = listing?.let(cards::card)?.loadedRequestId
        // Neither the caller nor the list names a request and none is on screen, so nobody saw what this would answer.
        if (listing != null && wanted.requestId == null && listing.row.requestId.isNullOrBlank() && loadedId == null) return refusal(InboxRefusal.NEEDS_LOADING)
        val found = inbox.answerTarget(wanted, loadedId)
        if (found == InboxRoute.Refused(InboxRefusal.NEEDS_LOADING) && itemId != null && loadedId == null) {
            return cards.withLoaded(itemId) { loaded -> dispatch(inbox.answerTarget(wanted, loaded), itemId, action, assumed, content, send) }
        }
        // A notification can name a request before the list of its computer is here. It names all of it, and the computer checks.
        val isWhole = ref.environmentId.isNotBlank() && ref.threadId.isNotBlank() && ref.requestId.isNotBlank()
        val isEarly = isWhole && found == InboxRoute.Refused(InboxRefusal.NOT_FOUND) && !inbox.isCurrent(ref.environmentId)
        return dispatch(if (isEarly) InboxRoute.To(ref.environmentId, null, ref.threadId, ref.requestId) else found, itemId, action, assumed, content, send)
    }

    private suspend fun dispatch(
        route: InboxRoute, itemId: String?, action: InboxAction?, assumed: InboxKind, content: Any?, send: suspend (Way) -> CoreActionResult,
    ): CoreActionResult {
        if (route is InboxRoute.Refused) return refusal(route.why)
        route as InboxRoute.To
        val card = itemId?.let { cards.cards.value[it] }
        val kind = card?.request?.facts?.kind ?: card?.listing?.row?.facts?.kind ?: assumed
        val command = action?.let { core.command(kind, it) } ?: return refusal(InboxRefusal.UNSUPPORTED)
        if (itemId == null) return send(Way(route, command, "crq-${UUID.randomUUID()}"))
        return cards.submit(itemId, route.requestId, command.keepsOpen, listOf(command, content).hashCode()) { key -> send(Way(route, command, key)) }
    }

    private fun refusal(why: InboxRefusal): CoreActionResult = when (why) {
        InboxRefusal.NOT_FOUND, InboxRefusal.AMBIGUOUS, InboxRefusal.REQUEST_CHANGED -> LiveInboxCards.INBOX_REQUEST_CLOSED
        InboxRefusal.NEEDS_LOADING -> CoreActionResult.Rejected("Couldn't load the request. Open its thread to continue.", reason = "request_not_loaded")
        InboxRefusal.OWNER_ONLY -> CoreActionResult.Rejected("Answer this in GOAT on the computer that asks.", reason = "owner_only")
        InboxRefusal.UNSUPPORTED -> CoreActionResult.Rejected("This request can't be answered here. Open its thread to continue.", reason = "unsupported")
    }

    private suspend fun resolve(way: Way, content: JSONObject.() -> Unit = {}): CoreActionResult = actions.resolveRequestOrQueue(
        way.route.environmentId, way.route.threadId, way.params { put("outcome", way.command.outcome); content() }, way.key,
    )

    private suspend inline fun threadActionRpc(
        threadId: String,
        method: String,
        extra: JSONObject.(HostScopedThreadId) -> Unit = {},
    ): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject().put("threadId", scoped.threadId).apply { extra(scoped) }
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, method, params)
    }

    /** Also closes a question without an answer, with "cancel". */
    override suspend fun respondInboxApproval(ref: InboxRequestRef, decision: String): CoreActionResult =
        answer(ref, inboxActionOf(decision), InboxKind.APPROVAL)

    /**
     * An answer that names only the item or the request, as older screens give one. The shared core says which computer and request that is.
     * [unlisted] is only for an id that no list has: one that several computers list is answered nowhere.
     */
    private suspend fun answerById(
        id: String, unlisted: suspend () -> CoreActionResult, listed: suspend (InboxRequestRef) -> CoreActionResult,
    ): CoreActionResult {
        val inbox = runtime.frames.inbox
        val wanted = InboxRef(itemId = id)
        inbox.find(wanted)?.row?.let { return listed(InboxRequestRef(it.itemId, it.ownerId, it.ownerId, it.threadId, it.requestId.orEmpty())) }
        return when (val route = inbox.answerTarget(wanted, loadedRequestId = null)) {
            InboxRoute.Refused(InboxRefusal.NOT_FOUND) -> unlisted()
            is InboxRoute.Refused -> refusal(route.why)
            is InboxRoute.To -> refusal(InboxRefusal.REQUEST_CHANGED)
        }
    }

    suspend fun respondToInboxItem(id: String, approve: Boolean): CoreActionResult {
        val decision = if (approve) "accept" else "decline"
        return answerById(id, unlisted = { actions.respondToThreadRequest(id, decision) }) { respondInboxApproval(it, decision) }
    }

    /** Typed words, or the label of an offered choice. */
    suspend fun answerInboxText(id: String, text: String): CoreActionResult {
        if (text.isEmpty()) return CoreActionResult.Rejected("Enter an answer before submitting.")
        return answerById(id, unlisted = { actions.respondToThreadRequest(id, "answered") { put("text", text) } }) { answerListedText(it, text) }
    }

    private suspend fun answerListedText(ref: InboxRequestRef, text: String): CoreActionResult {
        val meta = cards.cards.value[ref.itemId]?.listing?.meta
        val option = meta?.options?.firstOrNull { (id, label) -> id.equals(text, ignoreCase = true) || label.equals(text, ignoreCase = true) }?.first
        if (meta?.source == "decision" && option != null) return answerInboxDecision(ref, option)
        return answer(ref, InboxAction.ANSWER, InboxKind.QUESTION, text) { way ->
            val asked = askedQuestions(ref, way) ?: meta?.questions.orEmpty().map { it.asAsked() }
            val answer = when {
                meta?.source == "decision" -> RequestAnswer.Words(text)
                asked.isEmpty() -> inWords(ref, way, mapOf(way.route.requestId to InboxQuestionAnswer.Single(text)))
                else -> PendingUserInput(way.route.requestId, asked).answeredInWords(text)
            }
            resolve(way) { putAnswer(answer) }
        }
    }

    override suspend fun answerInboxQuestions(
        ref: InboxRequestRef,
        answers: Map<String, InboxQuestionAnswer>,
    ): CoreActionResult = answer(ref, InboxAction.ANSWER, InboxKind.QUESTION, answers) { way ->
        resolve(way) { putAnswer(if (askedQuestions(ref, way)?.isEmpty() == true) inWords(ref, way, answers) else RequestAnswer.ByQuestion(answers)) }
    }

    /** For a request without questions. Only one that is known to be no decision takes "answers" too. */
    private fun inWords(ref: InboxRequestRef, way: Way, answers: Map<String, InboxQuestionAnswer>): RequestAnswer {
        val summary = RequestAnswer.toSummary(way.route.requestId, answers)
        val card = cards.cards.value[ref.itemId]
        return if ((card?.request?.facts?.kind ?: card?.listing?.row?.facts?.kind) == InboxKind.QUESTION) summary else RequestAnswer.Words(summary.text)
    }

    /** The questions of the request that is read from its thread, or null when it is not here. */
    private fun askedQuestions(ref: InboxRequestRef, way: Way): List<UserInputQuestion>? =
        cards.cards.value[ref.itemId]?.request?.takeIf { it.requestId == way.route.requestId }?.askedQuestions()

    override suspend fun answerInboxDecision(ref: InboxRequestRef, optionId: String): CoreActionResult = when (optionId) {
        "resend" -> answer(ref, InboxAction.RESEND, InboxKind.RESEND)
        "dropped" -> answer(ref, InboxAction.DROP, InboxKind.RESEND)
        else -> answer(ref, InboxAction.DECIDE, InboxKind.DECISION, optionId) { way -> resolve(way) { putAnswer(RequestAnswer.Option(optionId)) } }
    }

    override suspend fun openInboxHandoff(ref: InboxRequestRef): CoreValueResult<InboxHandoffHuman> {
        val card = cards.cards.value[ref.itemId]
        val location = card?.request?.takeIf { it.requestId == ref.requestId }?.let { JSONObject(it.openedJson).optJSONObject("handoff")?.optNullableString("location") }
            ?: card?.listing?.meta?.handoffLocation
        val gen = handoffOpenGenById.compute(ref.itemId) { _, prev -> (prev ?: 0L) + 1L } ?: 1L
        fun opened(human: InboxHandoffHuman): CoreValueResult<InboxHandoffHuman> {
            if (handoffOpenGenById[ref.itemId] == gen && runtime.workspaceFlow.value.inboxItems.any { it.id == ref.itemId }) {
                openedHandoffsById.update { it + (ref.itemId to OpenedHandoff(ref.requestId, human)) }
            }
            return CoreValueResult.Success(human)
        }
        // A computer has nothing to hand over for a sign-in, so opening one only marks it here.
        if (card?.listing?.row?.facts?.kind == InboxKind.SIGNIN) return opened(InboxHandoffHuman(location = location ?: InboxHandoffHuman.DEFAULT_LOCATION))
        var human: InboxHandoffHuman? = null
        val result = answer(ref, InboxAction.TAKE_OVER, InboxKind.HANDOFF) { way ->
            when (val taken = runtime.performRoutedRpc(way.route.environmentId, way.command.command, way.params(), way.key)) {
                is CoreValueResult.Success -> CoreActionResult.Accepted.also { human = parseHandoffHumanFromJson(taken.value, location) }
                is CoreValueResult.Failure -> if (taken.isUnavailable) CoreActionResult.Unavailable(taken.message) else CoreActionResult.Rejected(taken.message, taken.errorCode)
            }
        }
        return when (result) {
            CoreActionResult.Accepted -> opened(requireNotNull(human))
            is CoreActionResult.Rejected -> CoreValueResult.Failure(result.message, errorCode = result.reason)
            is CoreActionResult.Unavailable -> CoreValueResult.Failure(result.reason, isUnavailable = true)
            is CoreActionResult.QueuedOffline -> CoreValueResult.Failure(result.message, isUnavailable = true)
        }
    }

    override suspend fun respondInboxHandoff(ref: InboxRequestRef, action: InboxHandoffAction): CoreActionResult {
        val answer = when (action) {
            InboxHandoffAction.OPENED -> return when (val opened = openInboxHandoff(ref)) {
                is CoreValueResult.Success -> CoreActionResult.Accepted
                is CoreValueResult.Failure -> if (opened.isUnavailable) CoreActionResult.Unavailable(opened.message) else CoreActionResult.Rejected(opened.message, opened.errorCode)
            }
            InboxHandoffAction.COMPLETED -> InboxAction.ACCEPT
            InboxHandoffAction.ALLOW_SESSION -> InboxAction.ACCEPT_FOR_SESSION
            InboxHandoffAction.ALLOW_ALWAYS -> InboxAction.ACCEPT_ALWAYS
            InboxHandoffAction.DECLINED -> InboxAction.DECLINE
            InboxHandoffAction.CANCELLED -> InboxAction.CANCEL
        }
        // A session is granted only by a sign-in, so that is what an answer to an unlisted request is taken for.
        return answer(ref, answer, InboxKind.SIGNIN) { way ->
            // What only this person may see goes before the card changes, so no screen draws it again.
            resolve(way).also { result ->
                if (result == CoreActionResult.Accepted) {
                    handoffOpenGenById.compute(ref.itemId) { _, prev -> (prev ?: 0L) + 1L }
                    openedHandoffsById.update { it - ref.itemId }
                }
            }
        }
    }

    override suspend fun openInboxSecret(ref: InboxRequestRef): CoreActionResult {
        // GOAT 2 `handoff_take_over` strictly validates `kind == RequestKind::Handoff` and refuses
        // `kind == RequestKind::Secret`. Secret requests are answered directly via `answer_secret_request`.
        if (ref.requestId.isBlank() || ref.threadId.isBlank()) {
            return CoreActionResult.Rejected("Secret request context is unavailable.")
        }
        openedSecretIds.update { it + ref.itemId }
        return CoreActionResult.Accepted
    }

    override suspend fun answerInboxSecret(ref: InboxRequestRef, answer: InboxSecretReply): CoreActionResult {
        val answerJson = when (answer.kind) {
            "save" -> JSONObject().put("secret", answer.fields["secret"].orEmpty())
            "save_login" -> JSONObject().apply {
                put("username", answer.fields["username"].orEmpty())
                put("password", answer.fields["password"].orEmpty())
                answer.fields["authenticatorSetupKey"]?.takeIf { it.isNotBlank() }?.let { put("authenticatorSetupKey", it) }
            }
            "save_card" -> JSONObject()
                .put("number", answer.fields["number"].orEmpty())
                .put("expiryMonth", answer.fields["expiryMonth"].orEmpty())
                .put("expiryYear", answer.fields["expiryYear"].orEmpty())
                .put("cvc", answer.fields["cvc"].orEmpty())
                .put("name", answer.fields["name"].orEmpty())
            "reference" -> JSONObject()
                .put(
                    "reference",
                    JSONObject()
                        .put("provider", answer.fields["provider"].orEmpty())
                        .put("reference", answer.fields["reference"].orEmpty()),
                )
            else -> JSONObject()
        }
        val action = when (answer.kind) {
            "save" -> InboxAction.SAVE
            "save_login" -> InboxAction.SAVE_LOGIN
            "save_card" -> InboxAction.SAVE_CARD
            "reference" -> InboxAction.REFERENCE
            else -> InboxAction.DECLINE
        }
        return answer(ref, action, InboxKind.SECRET, answer.fields) { way ->
            actions.rpcToAction(way.route.environmentId, way.command.command, way.params { put("answer", answerJson.put("type", way.command.answerType)) }, way.key)
        }
    }

    // ---- ThreadsListActionsClient ----

    override suspend fun settleThread(threadId: String): CoreActionResult = threadActionRpc(threadId, "settle_thread")

    override suspend fun unsettleThread(threadId: String): CoreActionResult = threadActionRpc(threadId, "unsettle_thread")

    override suspend fun snoozeThread(threadId: String, snoozedUntilEpochMs: Long, wakeLabel: String?): CoreActionResult =
        threadActionRpc(threadId, LiveGoatCoreClient.METHOD_SNOOZE_THREAD) {
            put("snoozedUntil", LiveGoatCoreClientProjections.formatRfc3339Utc(snoozedUntilEpochMs))
        }

    override suspend fun unsnoozeThread(threadId: String): CoreActionResult =
        threadActionRpc(threadId, LiveGoatCoreClient.METHOD_UNSNOOZE_THREAD)

    override suspend fun stopThread(threadId: String): CoreActionResult =
        threadActionRpc(threadId, LiveGoatCoreClient.METHOD_STOP_THREAD)

    /** Up to the card on screen. A computer that is away gets the read when it is back. */
    override suspend fun markThreadRead(threadId: String, visitedAtEpochMs: Long): CoreActionResult {
        val shown = runtime.frames.threadsListMetadata.value[threadId]?.cardSequence ?: 0L
        return joinReads(runtime.readMarks.note(mapOf(threadId to shown)).map { it to it.send(visitedAtEpochMs) })
    }

    override suspend fun markThreadUnread(threadId: String): CoreActionResult {
        cancelWaitingRead(threadId)
        return threadActionRpc(threadId, LiveGoatCoreClient.METHOD_MARK_READ) { put("seq", 0L) }
    }

    override fun cancelWaitingRead(threadId: String) = runtime.waitingReads.forget(listOf(runtime.resolveScopedThreadId(threadId).compositeId))

    override suspend fun renameThread(threadId: String, title: String): CoreActionResult =
        threadActionRpc(threadId, "rename_thread") { put("title", title.trim()) }

    override suspend fun deleteThread(threadId: String): CoreActionResult = threadActionRpc(threadId, "delete_thread")

    override suspend fun archiveThread(threadId: String): CoreActionResult =
        threadActionRpc(threadId, LiveGoatCoreClient.METHOD_ARCHIVE_THREAD) { put("archived", true) }

    override suspend fun pinThread(threadId: String, restoreOrderKey: String?): CoreActionResult =
        threadActionRpc(threadId, LiveGoatCoreClient.METHOD_PIN_THREAD) {
            restoreOrderKey?.let { put("orderKey", it) }
        }

    override suspend fun unpinThread(threadId: String): CoreActionResult =
        threadActionRpc(threadId, LiveGoatCoreClient.METHOD_UNPIN_THREAD)

    override suspend fun moveThread(threadId: String, direction: ThreadMoveDirection): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val pinnedSiblings = runtime.workspaceFlow.value.threads
            .filter { it.isPinned && it.environmentId == scoped.environmentId }
            .sortedWith(
                compareBy<ThreadSummary> { runtime.frames.pinOrderKeyFor(it.id) ?: "\uFFFF" }
                    .thenByDescending { it.updatedEpochMs },
            )
        val currentIdx = pinnedSiblings.indexOfFirst { it.id == scoped.compositeId }
        val orderKey = when (direction) {
            ThreadMoveDirection.UP -> when {
                currentIdx > 1 -> FractionalOrderKey.between(
                    runtime.frames.pinOrderKeyFor(pinnedSiblings[currentIdx - 2].id),
                    runtime.frames.pinOrderKeyFor(pinnedSiblings[currentIdx - 1].id),
                )
                currentIdx == 1 -> FractionalOrderKey.between(null, runtime.frames.pinOrderKeyFor(pinnedSiblings[0].id))
                else -> FractionalOrderKey.between(
                    null,
                    pinnedSiblings.firstOrNull { it.id != scoped.compositeId }?.let { runtime.frames.pinOrderKeyFor(it.id) },
                )
            }
            ThreadMoveDirection.DOWN -> when {
                currentIdx in 0 until pinnedSiblings.lastIndex - 1 -> FractionalOrderKey.between(
                    runtime.frames.pinOrderKeyFor(pinnedSiblings[currentIdx + 1].id),
                    runtime.frames.pinOrderKeyFor(pinnedSiblings[currentIdx + 2].id),
                )
                currentIdx == pinnedSiblings.lastIndex - 1 -> FractionalOrderKey.between(
                    runtime.frames.pinOrderKeyFor(pinnedSiblings[pinnedSiblings.lastIndex].id),
                    null,
                )
                else -> FractionalOrderKey.between(
                    pinnedSiblings.lastOrNull { it.id != scoped.compositeId }?.let { runtime.frames.pinOrderKeyFor(it.id) },
                    null,
                )
            }
        }
        val params = JSONObject().put("threadId", scoped.threadId).put("orderKey", orderKey)
        val result = actions.rpcToAction(scoped.environmentId.ifBlank { null }, "reorder_pinned_thread", params)
        if (result == CoreActionResult.Accepted) runtime.frames.setPinOrderKey(scoped.compositeId, orderKey)
        return result
    }

    override suspend fun setThreadAutoSettle(threadId: String, enabled: Boolean): CoreActionResult =
        threadActionRpc(threadId, "set_auto_settle") { put("enabled", enabled) }

    override suspend fun turnThreadIntoProject(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val summary = runtime.workspaceFlow.value.threads.firstOrNull { it.id == scoped.compositeId }
        val params = JSONObject().apply {
            put("title", summary?.title?.takeIf { it.isNotBlank() } ?: scoped.threadId)
            summary?.threadCwd?.takeIf { it.isNotBlank() }?.let { put("workspaceRoot", it) }
        }
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "create_project", params)
    }

    override suspend fun regenerateThreadTitle(threadId: String): CoreActionResult =
        threadActionRpc(threadId, "regenerate_thread_title")

    override suspend fun forkThread(threadId: String, newWorktree: Boolean): Pair<CoreActionResult, String?> {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject().put("threadId", scoped.threadId).apply {
            if (newWorktree) put("worktree", JSONObject().put("includeUncommitted", true))
        }
        val res = runtime.performRoutedRpc(scoped.environmentId.ifBlank { null }, "fork_thread", params, "crq-${UUID.randomUUID()}")
        return when (res) {
            is CoreValueResult.Failure -> (
                if (res.isUnavailable) CoreActionResult.Unavailable(res.message)
                else CoreActionResult.Rejected(res.message, reason = res.errorCode)
            ) to null
            is CoreValueResult.Success -> {
                val newId = runCatching { JSONObject(res.value).optString("threadId") }.getOrDefault("")
                val envId = scoped.environmentId.ifBlank { runtime.activeEnvironmentId.orEmpty() }
                val composite = newId.takeIf { it.isNotBlank() }?.let { HostScopedThreadId.format(envId, it) }
                CoreActionResult.Accepted to composite
            }
        }
    }

    override suspend fun discardPendingDraft(draftKey: String): CoreActionResult = CoreActionResult.Accepted

    override suspend fun readSoftDeleteReceipts(environmentId: String): Boolean? =
        when (runtime.performRoutedRpc(environmentId, "list_delete_receipts", JSONObject(), "crq-${UUID.randomUUID()}")) {
            is CoreValueResult.Failure -> null
            is CoreValueResult.Success -> true
        }

    // ---- PAR-07 ThreadControlOperationsBase hooks ----

    override fun resolveScoped(threadId: String): HostScopedThreadId = runtime.resolveScopedThreadId(threadId)

    override suspend fun dispatchControlRpc(
        scoped: HostScopedThreadId,
        method: String,
        params: JSONObject,
    ): CoreActionResult = actions.rpcToAction(scoped.environmentId.ifBlank { null }, method, params)

    override suspend fun dispatchTurnItemRpc(
        scoped: HostScopedThreadId,
        params: JSONObject,
    ): CoreValueResult<JSONObject> = when (
        val res = runtime.performRoutedRpc(scoped.environmentId.ifBlank { null }, "get_turn_item", params, "crq-${UUID.randomUUID()}")
    ) {
        is CoreValueResult.Failure -> res
        is CoreValueResult.Success -> runCatching { CoreValueResult.Success(JSONObject(res.value)) }
            .getOrElse { CoreValueResult.Failure("Malformed get_turn_item response.") }
    }

    override suspend fun dispatchMachineInterestRpc(
        environmentId: String?,
        machineNodeId: String,
        params: JSONObject,
    ): CoreActionResult {
        val cleanExplicitEnv = environmentId?.trim()?.takeIf { it.isNotEmpty() }
        val transportEnv = runtime.resolveRouteTarget(machineNodeId)?.transportEnvironmentId
            ?: cleanExplicitEnv?.let { runtime.resolveRouteTarget(it)?.transportEnvironmentId ?: it }
            ?: runtime.resolveTransportAndMachine(machineNodeId).first
        return actions.rpcToAction(transportEnv, "set_machine_interest", params)
    }

    override suspend fun resyncItem(environmentId: String?, subId: String, itemId: String): CoreActionResult {
        val frame = ThreadControlWireCodec.resyncItemFrame(subId, itemId)
            ?: return CoreActionResult.Rejected("Invalid resync_item parameters.")
        val targetEnv = environmentId?.trim()?.takeIf { it.isNotEmpty() }
        val transportEnv = runtime.resolveRouteTarget(targetEnv)?.transportEnvironmentId
            ?: runtime.resolveTransportAndMachine(targetEnv).first
            ?: targetEnv
        return if (runtime.sendFireAndForgetFrame(transportEnv, frame)) {
            CoreActionResult.Accepted
        } else {
            CoreActionResult.Unavailable("Host is not connected.")
        }
    }
}
