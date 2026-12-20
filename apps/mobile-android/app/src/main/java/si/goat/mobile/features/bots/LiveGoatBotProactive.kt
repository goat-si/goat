package si.goat.mobile.features.bots

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.bots.chat.GoatBotProactiveBriefing
import si.goat.mobile.features.bots.chat.GoatBotProactiveBriefingItem
import si.goat.mobile.features.bots.chat.GoatBotProactiveDraft
import si.goat.mobile.features.bots.chat.GoatBotProactiveDraftChallenge
import si.goat.mobile.features.bots.chat.GoatBotProactiveState
import si.goat.mobile.features.bots.chat.GoatBotProposal
import si.goat.mobile.features.bots.chat.GoatBotProposalStatus

internal object LiveGoatBotProactiveParsers {
    fun parseProposals(rawJson: String): List<GoatBotProposal> {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return emptyList()
        val arr = root.optJSONArray("botProposals")
            ?: root.optJSONObject("value")?.optJSONArray("botProposals")
            ?: root.optJSONArray("proposals")
            ?: root.optJSONObject("botProposals")?.optJSONArray("proposals")
            ?: root.optJSONObject("value")?.optJSONArray("proposals")
            ?: return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val p = arr.optJSONObject(i) ?: continue
                val proposalId = p.string("proposalId") ?: continue
                val status = when (p.string("status")?.lowercase()) {
                    "accepted" -> GoatBotProposalStatus.ACCEPTED
                    "dismissed" -> GoatBotProposalStatus.DISMISSED
                    else -> GoatBotProposalStatus.PENDING
                }
                add(
                    GoatBotProposal(
                        proposalId = proposalId,
                        name = p.optString("name", "Member bot"),
                        purpose = p.string("purpose"),
                        why = p.string("reason") ?: p.string("why").orEmpty(),
                        instructions = p.string("instructions"),
                        status = status,
                        expiresAtMillis = LiveGoatBotFullSupport.parseIsoMillis(p.string("expiresAt"))
                            ?: p.optLong("expiresAtMillis", 0L),
                    ),
                )
            }
        }
    }

    fun parseProactiveResult(rawJson: String, current: GoatBotProactiveState): GoatBotProactiveState {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return current
        val payload = root.optJSONObject("proactive") ?: root.optJSONObject("value")?.optJSONObject("proactive") ?: root
        val briefings = payload.optJSONArray("briefings")?.let { arr ->
            buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val b = arr.optJSONObject(i) ?: continue
                    val id = b.string("id") ?: b.string("briefingId") ?: continue
                    val itemsArr = b.optJSONArray("items") ?: JSONArray()
                    val items = buildList(itemsArr.length()) {
                        for (j in 0 until itemsArr.length()) {
                            val it = itemsArr.optJSONObject(j) ?: continue
                            add(
                                GoatBotProactiveBriefingItem(
                                    id = it.string("id") ?: "item-$j",
                                    title = it.optString("title"),
                                    summary = it.optString("summary"),
                                    source = it.optString("sourceLabel").ifBlank { it.optString("source") },
                                    causeKey = it.string("causeKey"),
                                    draftId = it.string("draftId"),
                                ),
                            )
                        }
                    }
                    val status = b.string("status")?.lowercase().orEmpty()
                    add(
                        GoatBotProactiveBriefing(
                            id = id,
                            title = b.optString("title", "Morning briefing"),
                            summary = b.optString("summary"),
                            createdAtMs = b.optLong("createdAtMs", 0L),
                            read = status == "read" || b.optBoolean("read", false),
                            dismissed = status == "dismissed" || b.optBoolean("dismissed", false),
                            items = items,
                        ),
                    )
                }
            }
        } ?: current.briefings
        val draftsMap = current.drafts.associateBy { it.id }.toMutableMap()
        payload.optJSONArray("drafts")?.let { arr ->
            for (i in 0 until arr.length()) arr.optJSONObject(i)?.let(::parseProactiveDraft)?.let { draftsMap[it.id] = it }
        }
        payload.optJSONObject("draft")?.let(::parseProactiveDraft)?.let { draftsMap[it.id] = it }
        return GoatBotProactiveState(briefings, draftsMap.values.toList(), payload.string("runOutcome") ?: current.lastOutcome)
    }

    fun parseProactiveDraftChallenge(rawJson: String): GoatBotProactiveDraftChallenge? {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return null
        val payload = root.optJSONObject("proactive") ?: root.optJSONObject("value")?.optJSONObject("proactive") ?: root
        val obj = payload.optJSONObject("draftChallenge") ?: return null
        val draftId = obj.string("draftId") ?: return null
        val nonce = obj.string("approvalNonce") ?: return null
        val channelId = obj.string("channelId") ?: return null
        return GoatBotProactiveDraftChallenge(draftId, nonce, obj.optLong("expiresAtMs", 0L), channelId, obj.string("threadTs"))
    }

    private fun parseProactiveDraft(obj: JSONObject): GoatBotProactiveDraft? {
        val id = obj.string("id") ?: return null
        return GoatBotProactiveDraft(
            id = id,
            briefingId = obj.optString("briefingId"),
            platform = obj.optString("platform", "slack"),
            connectionId = obj.optString("connectionId"),
            channelId = obj.optString("channelId"),
            channelName = obj.optString("channelName"),
            threadTs = obj.optString("threadTs"),
            authorLabel = obj.optString("authorLabel"),
            sourceExcerpt = obj.optString("sourceExcerpt"),
            draftText = obj.optString("draftText"),
            status = obj.optString("status", "pending"),
            errorMessage = obj.string("errorMessage"),
            createdAtMs = obj.optLong("createdAtMs", 0L),
        )
    }
}
