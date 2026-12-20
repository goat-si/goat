package si.goat.mobile.features.goatbotfull

import androidx.compose.runtime.Composable

@Composable
internal fun GoatBotEntryBody(
    entry: GoatBotEntry,
    position: GoatBotGroupPosition,
    showReceipt: Boolean,
    botName: String,
    canAnswer: Boolean,
    state: GoatBotFullUiState,
    loadAvatarImage: (suspend (String) -> ByteArray?)? = null,
    onOpenArtifact: ((String, Int?) -> Unit)?,
    onAnswer: (String, Int) -> Unit,
    onRespond: (String, String) -> Unit,
    onResolve: (String, Boolean) -> Unit,
) {
    when (entry) {
        is GoatBotEntry.User -> GoatBotUserBubble(entry = entry, botName = botName, showReceipt = showReceipt)
        is GoatBotEntry.Bot -> {
            if (entry.text.isNotBlank()) {
                val snap = state.snapshot
                GoatBotProseRow(
                    text = entry.text,
                    botName = botName,
                    tone = entry.tone,
                    proactive = entry.proactive,
                    position = position,
                    isMember = snap?.isMember == true,
                    avatar = snap?.avatar.orEmpty(),
                    avatarColor = snap?.avatarColor,
                    avatarImageUrl = snap?.avatarImageUrl,
                    avatarCrop = snap?.avatarCrop,
                    loadAvatarImage = loadAvatarImage,
                    visualScopeId = "goat-bot:${entry.id}",
                )
            }
            if (entry.options.isNotEmpty()) {
                GoatBotQuestionCard(
                    entry = entry,
                    canAnswer = canAnswer && entry.id !in state.answeringMessageIds,
                    onAnswer = { index -> onAnswer(entry.id, index) },
                )
            }
        }
        is GoatBotEntry.Approval -> GoatBotApprovalCard(
            entry = entry,
            respondingApprovalId = state.respondingApprovalId,
            closed = entry.request.requestId in state.closedApprovalIds,
            onRespond = { optionId -> onRespond(entry.request.requestId, optionId) },
        )
        is GoatBotEntry.Proposal -> GoatBotProposalCard(
            proposal = entry.proposal,
            settled = state.settledProposals[entry.proposal.proposalId],
            saving = entry.proposal.proposalId in state.savingProposalIds,
            nowMillis = state.nowMillis,
            onResolve = { accept -> onResolve(entry.proposal.proposalId, accept) },
        )
        is GoatBotEntry.Artifact -> GoatBotArtifactRow(
            title = entry.displayTitle,
            version = entry.version,
            onClick = onOpenArtifact?.let { open -> { open(entry.artifactId, entry.version) } },
        )
        is GoatBotEntry.Event -> GoatBotEventRow(entry.text)
    }
}
