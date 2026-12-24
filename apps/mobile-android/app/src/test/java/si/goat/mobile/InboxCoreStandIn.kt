package si.goat.mobile

import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import si.goat.mobile.core.ffi.InboxAction
import si.goat.mobile.core.ffi.InboxAnswerFailure
import si.goat.mobile.core.ffi.InboxCommand
import si.goat.mobile.core.ffi.InboxComputer
import si.goat.mobile.core.ffi.InboxCore
import si.goat.mobile.core.ffi.InboxEvent
import si.goat.mobile.core.ffi.InboxFacts
import si.goat.mobile.core.ffi.InboxFleet
import si.goat.mobile.core.ffi.InboxKind
import si.goat.mobile.core.ffi.InboxMachine
import si.goat.mobile.core.ffi.InboxOpenRequest
import si.goat.mobile.core.ffi.InboxPhase
import si.goat.mobile.core.ffi.InboxReadiness
import si.goat.mobile.core.ffi.InboxRef
import si.goat.mobile.core.ffi.InboxRefusal
import si.goat.mobile.core.ffi.InboxRequestTrack
import si.goat.mobile.core.ffi.InboxRoute
import si.goat.mobile.core.ffi.InboxRow
import si.goat.mobile.core.rpc.MobileWireFfi

/**
 * The Inbox rules for JVM tests, which have no Rust library. The app never has this class. [InboxCoreGoldenTest] holds it to the shared vectors
 * of `crates/goat2-client-core/tests/fixtures/inbox-requests.json`, and runs the same vectors through the library when there is one.
 */
internal class InboxCoreStandIn : InboxCore {
    override fun fleet(): InboxFleet = Fleet()
    override fun track(): InboxRequestTrack = Track()

    override fun answerFailure(reason: String?) = when (reason?.trim().orEmpty()) {
        "request_not_found", "thread_not_found" -> InboxAnswerFailure.CLOSED
        "", "peer_unreachable", "remote_unreachable", "unknown_outcome", "outcome_unknown", "no_answer", "timeout", "timed_out" -> InboxAnswerFailure.UNKNOWN
        else -> InboxAnswerFailure.REFUSED
    }

    override fun availableActions(facts: InboxFacts, phase: InboxPhase, canOperate: Boolean): List<InboxAction> {
        if (phase != InboxPhase.READY || !canOperate) return emptyList()
        return when (facts.kind) {
            InboxKind.APPROVAL -> facts.approvalDecisions.ifEmpty { APPROVAL_OUTCOMES.values.toList() }
                .mapNotNull { decision -> APPROVAL_OUTCOMES.entries.firstOrNull { it.value == decision }?.key }.distinct()
            InboxKind.QUESTION -> listOf(InboxAction.ANSWER, InboxAction.CANCEL)
            InboxKind.DECISION -> listOfNotNull(InboxAction.DECIDE.takeIf { facts.hasOptions }, InboxAction.ANSWER, InboxAction.CANCEL)
            InboxKind.RESEND -> listOf(InboxAction.RESEND, InboxAction.DROP)
            InboxKind.SIGNIN -> listOf(InboxAction.ACCEPT, InboxAction.CANCEL)
            InboxKind.HANDOFF -> listOf(InboxAction.TAKE_OVER, InboxAction.ACCEPT, InboxAction.CANCEL)
            InboxKind.SECRET -> listOfNotNull(
                when (facts.secretKind) {
                    null -> null
                    "login" -> InboxAction.SAVE_LOGIN
                    "card" -> InboxAction.SAVE_CARD
                    else -> InboxAction.SAVE
                },
                InboxAction.DECLINE,
            )
            InboxKind.UNSUPPORTED -> emptyList()
        }
    }

    override fun command(kind: InboxKind, action: InboxAction): InboxCommand? {
        val outcome = when (kind) {
            InboxKind.APPROVAL -> APPROVAL_OUTCOMES[action]
            InboxKind.SIGNIN -> APPROVAL_OUTCOMES[action] ?: "acceptAlways".takeIf { action == InboxAction.ACCEPT_ALWAYS }
            InboxKind.QUESTION -> mapOf(InboxAction.ANSWER to "answered", InboxAction.CANCEL to "cancel")[action]
            InboxKind.DECISION -> mapOf(InboxAction.ANSWER to "answered", InboxAction.DECIDE to "decided", InboxAction.CANCEL to "cancel")[action]
            InboxKind.RESEND -> mapOf(InboxAction.RESEND to "resend", InboxAction.DROP to "dropped")[action]
            InboxKind.HANDOFF -> {
                if (action == InboxAction.TAKE_OVER) return InboxCommand("handoff_take_over", null, null, keepsOpen = true)
                mapOf(InboxAction.ACCEPT to "accept", InboxAction.DECLINE to "cancel", InboxAction.CANCEL to "cancel")[action]
            }
            InboxKind.SECRET -> return mapOf(
                InboxAction.SAVE to "save", InboxAction.SAVE_LOGIN to "save_login", InboxAction.SAVE_CARD to "save_card", InboxAction.REFERENCE to "reference",
                InboxAction.DECLINE to "decline", InboxAction.CANCEL to "decline",
            )[action]?.let { InboxCommand("answer_secret_request", null, it, keepsOpen = false) }
            InboxKind.UNSUPPORTED -> null
        }
        return outcome?.let { InboxCommand("resolve_request", it, null, keepsOpen = false) }
    }

    override fun matchRequest(
        requestId: String?, kind: InboxKind, words: List<String>, open: List<InboxOpenRequest>, keeping: String?, answered: List<String>,
    ): String? {
        val waiting = open.filter { it.requestId !in answered }
        if (!requestId.isNullOrEmpty()) return requestId.takeIf { id -> waiting.any { it.requestId == id } }
        val sameKind = waiting.filter { it.facts.kind == kind }
        val said = words.map(::oneLine).filter { it.isNotEmpty() }
        fun isSame(word: String, text: String) = word == text || (word.endsWith("…") && word.dropLast(1).trimEnd().let { it.isNotEmpty() && text.startsWith(it) })
        val match = sameKind.firstOrNull { it.requestId == keeping }
            ?: sameKind.lastOrNull { request -> request.texts.map(::oneLine).any { text -> said.any { isSame(it, text) } } } ?: sameKind.lastOrNull()
        return match?.requestId
    }

    override fun openRequests(linesJson: String): List<InboxOpenRequest> {
        val open = LinkedHashMap<String, JSONObject>()
        val items = ArrayList<JSONObject>()
        for (line in JSONArray(linesJson).objects().sortedBy { it.optLong("seq", Long.MAX_VALUE) }) when (line.text("type")) {
            "checkpoint" -> line.optJSONObject("fold")?.takeIf { it.has("openRequests") }?.let { fold ->
                open.clear()
                fold.optJSONArray("openRequests").objects().filter { it.text("requestId").isNotEmpty() }.forEach { open[it.text("requestId")] = it }
            }
            "request.opened" -> line.text("requestId").ifEmpty { null }?.let { open.putIfAbsent(it, line) }
            "request.resolved" -> open.remove(line.text("requestId"))
            "item.completed" -> items += line
        }
        return open.values.mapNotNull { read(it, items) }
    }

    private fun read(line: JSONObject, items: List<JSONObject>): InboxOpenRequest? {
        val id = line.text("requestId")
        val kind = kindOf(line.text("kind")) ?: return null
        val item = line.optJSONObject("item") ?: items.lastOrNull { logged ->
            logged.optJSONObject("item")?.text("id") == line.text("itemId") && line.text("runId").let { it.isEmpty() || it == logged.text("runId") }
        }?.optJSONObject("item")
        fun part(key: String) = line.optJSONObject(key) ?: item?.optJSONObject(key)
        val questions = item?.optJSONArray("questions").objects().ifEmpty { line.optJSONArray("restartQuestions").objects() }
        val asked = questions.map { it.text("question").ifEmpty { it.text("header") } }
        val secret = part("secret")
        val handoff = part("handoff")
        val texts = (
            listOf(line.text("summary"), line.text("context"), item?.text("prompt").orEmpty(), asked.joinToString("\n")) + asked +
                listOf(secret?.text("label").orEmpty(), handoff?.text("title").orEmpty())
            ).filter { it.isNotEmpty() }.distinct()
        val hasOptions = line.optJSONArray("options").objects().isNotEmpty()
        val lineIsAll = line.text("runId").isEmpty() || line.text("origin") == "agent"
        val isWhole = when (kind) {
            InboxKind.RESEND, InboxKind.SIGNIN -> true
            InboxKind.QUESTION -> questions.isNotEmpty() || ((lineIsAll || hasOptions) && texts.isNotEmpty())
            InboxKind.DECISION -> hasOptions || (lineIsAll && texts.isNotEmpty())
            InboxKind.APPROVAL -> texts.isNotEmpty() && (item != null || lineIsAll || line.text("context").isNotEmpty())
            InboxKind.SECRET -> secret?.text("kind").orEmpty().isNotEmpty()
            InboxKind.HANDOFF -> handoff != null
            InboxKind.UNSUPPORTED -> false
        }
        val isLive = listOfNotNull(line, item).all { it.text("responseCapability") in setOf("", "live") }
        val readiness = when {
            isCodexHooks(item?.text("requestKind").orEmpty()) || ownerOnly(id) -> InboxReadiness.OWNER_ONLY
            kind == InboxKind.UNSUPPORTED || !isLive -> InboxReadiness.UNSUPPORTED
            isWhole -> InboxReadiness.READY
            else -> InboxReadiness.NEEDS_LOADING
        }
        var decisions = decisionsOf(item?.optJSONArray("options"))
        if (line.optJSONObject("codeCellApproval") != null) decisions = decisions.filter { it in ONE_CALL }.ifEmpty { ONE_CALL }
        return InboxOpenRequest(id, InboxFacts(kind, decisions, hasOptions, secret?.text("kind")?.ifEmpty { null }), texts, readiness, line.toString(), item?.toString())
    }

    // ---- One list out of many ----

    private class Listed(
        val environmentId: String, val itemId: String, val threadId: String, val requestId: String?, val title: String, val createdAt: String,
        val machine: InboxMachine?, val readiness: InboxReadiness, val facts: InboxFacts, val routedToParent: Boolean,
    )

    private class Fleet : InboxFleet {
        private var computers = emptyList<InboxComputer>()
        private val lists = java.util.TreeMap<String, List<Listed>>()

        override fun setComputers(computers: List<InboxComputer>) {
            this.computers = computers.sortedBy { it.environmentId }
        }

        override fun applyList(environmentId: String, itemsJson: String): Boolean {
            val items = try { JSONArray(itemsJson) } catch (_: JSONException) { return false }
            lists[environmentId] = items.objects().mapNotNull { listed(environmentId, it) }
            return true
        }

        override fun removeComputer(environmentId: String) {
            lists.remove(environmentId)
            computers = computers.filterNot { it.environmentId == environmentId }
        }

        private fun isConnected(id: String) = computers.firstOrNull { it.environmentId == id }?.isConnected ?: (id in lists)
        private fun environmentOf(node: String) = computers.firstOrNull { it.environmentId == node || it.nodeId == node }?.environmentId ?: node
        private val Listed.owner get() = machine?.let { environmentOf(it.nodeId) } ?: environmentId
        private val Listed.isDirect get() = owner == environmentId
        private val Listed.isWhole get() = readiness == InboxReadiness.READY
        private val Listed.key get() = (listOf(owner, threadId) + if (requestId == null) listOf("", itemId) else listOf(requestId)).joinToString("\u001f")
        private fun views(connected: Boolean) = lists.filterKeys { isConnected(it) == connected }.values.flatten()
        private val rank = compareByDescending<Listed> { it.isWhole }.thenByDescending { it.isDirect }.thenBy { it.environmentId }.thenBy { it.itemId }
        private fun isSameAsk(a: Listed, b: Listed) = a.owner == b.owner && a.threadId == b.threadId && a.facts.kind == b.facts.kind

        private fun isCovered(view: Listed, all: List<Listed>) = !view.isDirect && !view.isWhole && all.any { other ->
            (other.isDirect && other.owner == view.owner && other.threadId == view.threadId) ||
                (view.requestId == null && isSameAsk(view, other) && (other.requestId != null || rank.compare(other, view) < 0))
        }

        private fun row(view: Listed): InboxRow {
            val goesDirect = view.isDirect || isConnected(view.owner)
            val route = if (goesDirect) view.owner else view.environmentId
            return InboxRow(
                view.key, view.environmentId, view.itemId, view.owner, view.threadId, view.requestId, view.readiness, view.createdAt + "\u001f" + view.title, view.facts,
                view.routedToParent, route, view.machine.takeUnless { goesDirect }, isConnected(route),
            )
        }

        override fun rows(): List<InboxRow> {
            val all = views(connected = true)
            return all.filterNot { isCovered(it, all) }.groupBy { it.key }.values.map { it.sortedWith(rank).first() }
                .sortedWith(compareByDescending<Listed> { it.createdAt }.thenBy { it.itemId }.thenBy { it.key }).map(::row)
        }

        override fun find(wanted: InboxRef): InboxRow? = look(wanted).first

        private fun look(wanted: InboxRef): Pair<InboxRow?, InboxRefusal?> {
            val connected = lookIn(views(true), wanted)
            val away = if (connected.second == InboxRefusal.NOT_FOUND || (wanted.environmentId.isNullOrEmpty() && wanted.threadId.isNullOrEmpty())) lookIn(views(false), wanted) else null
            val found = if (connected.second == InboxRefusal.NOT_FOUND && away != null) away else connected
            val row = found.first ?: return found
            if (away?.second == InboxRefusal.AMBIGUOUS) return away
            away?.first?.let { if (it.ownerId != row.ownerId || it.threadId != row.threadId) return null to InboxRefusal.AMBIGUOUS }
            if (!wanted.requestId.isNullOrEmpty() && row.requestId != null && row.requestId != wanted.requestId) return null to InboxRefusal.REQUEST_CHANGED
            return row to null
        }

        private fun lookIn(all: List<Listed>, wanted: InboxRef): Pair<InboxRow?, InboxRefusal?> {
            val remote = wanted.threadId?.let(MobileWireFfi::parseRemoteThreadId)
            val thread = (remote?.rawThreadId ?: wanted.threadId).orEmpty()
            val owner = remote?.let { environmentOf(it.machineNodeId) }
            val fitting = all.filter { (thread.isEmpty() || it.threadId == thread) && (owner == null || it.owner == owner) }
            val item = wanted.itemId?.ifEmpty { null }
            val request = wanted.requestId?.ifEmpty { null }
            fun fitsItem(threadId: String): Boolean {
                val rest = listOf("pending:", "decision:").firstOrNull { item.orEmpty().startsWith(it) }?.let { item.orEmpty().removePrefix(it) } ?: return true
                return rest.startsWith("$threadId:")
            }
            var found = when {
                request != null -> fitting.filter { it.requestId == request && fitsItem(it.threadId) }.ifEmpty { fitting.filter { it.itemId == item && it.requestId == null } }
                item != null -> fitting.filter { it.itemId == item }.ifEmpty { fitting.filter { it.requestId == item } }
                else -> emptyList()
            }
            wanted.environmentId?.ifEmpty { null }?.let { environment ->
                val asked = environmentOf(environment)
                val near = found.filter { it.environmentId == asked || it.owner == asked }.map { it.key }.toSet()
                if (near.isNotEmpty() || thread.isEmpty()) found = found.filter { it.key in near }
            }
            val keys = found.map { view ->
                all.filter { view.requestId == null && it.requestId != null && isSameAsk(view, it) }.map { it.key }.distinct().singleOrNull() ?: view.key
            }.distinct()
            return when (keys.size) {
                0 -> null to InboxRefusal.NOT_FOUND
                1 -> row(all.filter { it.key == keys.single() }.sortedWith(rank).first()) to null
                else -> null to InboxRefusal.AMBIGUOUS
            }
        }

        override fun answerTarget(wanted: InboxRef, loadedRequestId: String?): InboxRoute {
            val loaded = loadedRequestId?.ifEmpty { null }
            val asked = wanted.requestId?.ifEmpty { null }
            if (listOfNotNull(loaded, asked, wanted.itemId).any(::ownerOnly)) return InboxRoute.Refused(InboxRefusal.OWNER_ONLY)
            val (row, refusal) = look(wanted)
            if (row == null) return InboxRoute.Refused(requireNotNull(refusal))
            val isNamed = loaded != null || asked != null || wanted.itemId == row.itemId || wanted.itemId == row.requestId
            val why = when {
                loaded != null && asked != null && loaded != asked -> InboxRefusal.REQUEST_CHANGED
                row.readiness == InboxReadiness.OWNER_ONLY -> InboxRefusal.OWNER_ONLY
                row.readiness == InboxReadiness.UNSUPPORTED -> InboxRefusal.UNSUPPORTED
                loaded == null && (row.readiness == InboxReadiness.NEEDS_LOADING || !isNamed) -> InboxRefusal.NEEDS_LOADING
                row.requestId != null && loaded != null && row.requestId != loaded -> InboxRefusal.REQUEST_CHANGED
                else -> null
            }
            val requestId = row.requestId ?: loaded
            if (why != null || requestId == null) return InboxRoute.Refused(why ?: InboxRefusal.NEEDS_LOADING)
            return InboxRoute.To(row.routeEnvironmentId, row.routeMachine, row.threadId, requestId)
        }
    }

    // ---- One request ----

    private data class Track(
        override val phase: InboxPhase = InboxPhase.NEEDS_LOADING, override val requestId: String? = null, val listedRequestId: String? = null,
        override val isListed: Boolean = false, val listedReadiness: InboxReadiness = InboxReadiness.NEEDS_LOADING, val listedRevision: String = "",
        val revision: String = "", override val answeredRequestIds: List<String> = emptyList(), override val isUnconfirmed: Boolean = false,
    ) : InboxRequestTrack {
        private val isGone get() = !isListed || (listedRequestId != null && listedRequestId != requestId)
        private val isOver get() = phase in setOf(InboxPhase.RESOLVED, InboxPhase.STALE, InboxPhase.OWNER_ONLY, InboxPhase.UNSUPPORTED)
        private fun movedOn() = copy(phase = InboxPhase.NEEDS_LOADING, requestId = null, revision = listedRevision, isUnconfirmed = false)

        override fun on(event: InboxEvent): Track? = when (event) {
            is InboxEvent.Listed -> listed(event.requestId?.ifEmpty { null }, event.readiness, event.revision)
            InboxEvent.Unlisted -> copy(isListed = false, listedRequestId = null).let {
                if (phase == InboxPhase.SUBMITTING || phase == InboxPhase.RESOLVED) it else it.copy(phase = InboxPhase.STALE, isUnconfirmed = false)
            }
            InboxEvent.Load -> when {
                !isListed -> null
                phase in setOf(InboxPhase.NEEDS_LOADING, InboxPhase.UNREACHABLE, InboxPhase.STALE) -> copy(phase = InboxPhase.LOADING, revision = listedRevision)
                isOver && listedRequestId == null -> movedOn().copy(phase = InboxPhase.LOADING)
                else -> null
            }
            is InboxEvent.Loaded -> loaded(event.requestId, event.readiness)
            InboxEvent.LoadedNothing -> if (phase == InboxPhase.LOADING || phase == InboxPhase.READY) copy(phase = InboxPhase.STALE, isUnconfirmed = false) else null
            InboxEvent.LoadFailed -> if (phase == InboxPhase.LOADING) copy(phase = InboxPhase.UNREACHABLE) else null
            is InboxEvent.Submit -> if (phase == InboxPhase.READY && requestId == event.requestId && !ownerOnly(event.requestId)) copy(phase = InboxPhase.SUBMITTING) else null
            is InboxEvent.Accepted -> if (phase == InboxPhase.SUBMITTING) accepted(event.keepsOpen) else null
            is InboxEvent.Reopened -> if (event.requestId !in answeredRequestIds) null else copy(
                answeredRequestIds = answeredRequestIds - event.requestId,
                phase = if (phase == InboxPhase.RESOLVED && requestId == event.requestId) (if (isGone) InboxPhase.STALE else InboxPhase.READY) else phase,
            )
            is InboxEvent.Failed -> if (phase != InboxPhase.SUBMITTING) null else copy(
                phase = if (isGone || event.failure == InboxAnswerFailure.CLOSED) InboxPhase.STALE else InboxPhase.READY,
                isUnconfirmed = event.failure == InboxAnswerFailure.UNKNOWN && !isGone,
            )
        }

        private fun accepted(keepsOpen: Boolean): Track {
            if (keepsOpen) return copy(phase = if (isGone) InboxPhase.STALE else InboxPhase.READY, isUnconfirmed = false)
            val after = copy(phase = InboxPhase.RESOLVED, isUnconfirmed = false, answeredRequestIds = (answeredRequestIds + listOfNotNull(requestId)).takeLast(32))
            return when {
                isGone && listedRequestId != null -> after.listed(listedRequestId, listedReadiness, listedRevision)
                isListed && listedRequestId == null && revision != listedRevision -> after.movedOn()
                else -> after
            }
        }

        private fun listed(id: String?, readiness: InboxReadiness, revision: String): Track {
            var next = copy(isListed = true, listedRequestId = id, listedReadiness = readiness, listedRevision = revision)
            if (phase == InboxPhase.SUBMITTING) return next
            if (id != null && requestId != id) {
                next = next.copy(requestId = id, isUnconfirmed = false, phase = if (requestId == null && phase == InboxPhase.LOADING) InboxPhase.LOADING else InboxPhase.NEEDS_LOADING)
            } else if (id != null) {
                if (phase == InboxPhase.STALE && !isListed) next = next.copy(phase = InboxPhase.NEEDS_LOADING)
            } else if (isOver && (!isListed || this.revision != revision)) {
                next = next.movedOn()
            }
            if (id != null || next.phase == InboxPhase.NEEDS_LOADING) next = next.copy(revision = revision)
            return when {
                id != null && id in answeredRequestIds -> next.copy(phase = InboxPhase.RESOLVED)
                readiness == InboxReadiness.OWNER_ONLY -> next.copy(phase = InboxPhase.OWNER_ONLY)
                readiness == InboxReadiness.UNSUPPORTED -> next.copy(phase = InboxPhase.UNSUPPORTED)
                readiness == InboxReadiness.READY && id != null && next.phase != InboxPhase.STALE -> next.copy(phase = InboxPhase.READY)
                else -> next
            }
        }

        private fun loaded(id: String, readiness: InboxReadiness): Track? {
            if (id.isEmpty() || readiness == InboxReadiness.NEEDS_LOADING || (phase != InboxPhase.LOADING && phase != InboxPhase.READY) ||
                id in answeredRequestIds || (listedRequestId != null && listedRequestId != id)
            ) return null
            val isOther = requestId != null && requestId != id
            if (phase == InboxPhase.READY && isOther) return copy(phase = InboxPhase.STALE, isUnconfirmed = false)
            return copy(requestId = id, isUnconfirmed = isUnconfirmed && !isOther, phase = if (ownerOnly(id)) InboxPhase.OWNER_ONLY else InboxPhase.valueOf(readiness.name))
        }
    }

    private companion object {
        val ONE_CALL = listOf("accept", "decline", "cancel")
        val APPROVAL_OUTCOMES = linkedMapOf(
            InboxAction.ACCEPT to "accept", InboxAction.ACCEPT_FOR_SESSION to "acceptForSession", InboxAction.DECLINE to "decline", InboxAction.CANCEL to "cancel",
        )

        fun ownerOnly(requestId: String) = requestId.startsWith("escalation_")
        fun isCodexHooks(kind: String) = kind.lowercase() in setOf("codex-hooks", "codex_hooks")
        fun oneLine(text: String) = text.trim().replace(Regex("\\s+"), " ")
        fun JSONObject.text(key: String): String = (opt(key) as? String)?.trim().orEmpty()
        fun JSONArray?.objects(): List<JSONObject> = if (this == null) emptyList() else (0 until length()).mapNotNull(::optJSONObject)
        fun decisionsOf(options: JSONArray?) = options.objects().map { it.text("decision") }.filter { it.isNotEmpty() }

        fun kindOf(wire: String): InboxKind? = when (wire) {
            "approval", "permission" -> InboxKind.APPROVAL
            "question", "user_input" -> InboxKind.QUESTION
            "decision" -> InboxKind.DECISION
            "resend" -> InboxKind.RESEND
            "signin" -> InboxKind.SIGNIN
            "secret" -> InboxKind.SECRET
            "handoff" -> InboxKind.HANDOFF
            "usage_limit" -> null
            else -> InboxKind.UNSUPPORTED
        }

        fun listed(environmentId: String, item: JSONObject): Listed? {
            val itemId = item.text("id").ifEmpty { return null }
            if (item.text("status") !in setOf("", "open")) return null
            val pending = item.optJSONObject("pending")
            val dock = item.optJSONObject("dock")
            val approval = pending?.optJSONObject("approval")
            val hasQuestions = pending?.optJSONArray("questions").objects().isNotEmpty()
            val isDecision = item.text("source") == "decision"
            val kind = when {
                item.text("kind").isNotEmpty() -> kindOf(item.text("kind")) ?: return null
                isDecision -> InboxKind.DECISION
                hasQuestions -> InboxKind.QUESTION
                approval != null -> InboxKind.APPROVAL
                else -> InboxKind.UNSUPPORTED
            }
            val threadId = pending?.text("threadId").orEmpty().ifEmpty { dock?.text("threadId").orEmpty() }.ifEmpty { item.optJSONObject("from")?.text("threadId").orEmpty() }
            val isMade = pending == null && dock == null && (!isDecision || ":remote-" in itemId)
            val named = if (isMade) "" else pending?.text("requestId").orEmpty().ifEmpty { dock?.text("requestId").orEmpty() }.ifEmpty { if (isDecision) itemId else "" }
            val own = listOf("pending:$threadId:", "decision:$threadId:").firstOrNull { named == itemId && threadId.isNotEmpty() && named.startsWith(it) && named != it }
            val requestId = (if (own != null) named.removePrefix(own) else named).ifEmpty { null }
            val isWhole = requestId != null && !item.optBoolean("truncated") && kind != InboxKind.SECRET && (kind != InboxKind.QUESTION || hasQuestions)
            val readiness = when {
                requestId?.let(::ownerOnly) == true || isCodexHooks(approval?.text("kind").orEmpty()) -> InboxReadiness.OWNER_ONLY
                kind == InboxKind.UNSUPPORTED || threadId.isEmpty() -> InboxReadiness.UNSUPPORTED
                isWhole -> InboxReadiness.READY
                else -> InboxReadiness.NEEDS_LOADING
            }
            val machine = item.optJSONObject("machine")
            val node = machine?.text("nodeId").orEmpty()
            return Listed(
                environmentId, itemId, threadId, requestId, item.text("title"), item.text("createdAt"),
                if (node.isEmpty()) null else InboxMachine(node, machine?.text("name").orEmpty().ifEmpty { node }), readiness,
                InboxFacts(kind, decisionsOf(approval?.optJSONArray("options")), item.optJSONArray("options").objects().isNotEmpty()), item.text("routedTo") == "parent",
            )
        }
    }
}
