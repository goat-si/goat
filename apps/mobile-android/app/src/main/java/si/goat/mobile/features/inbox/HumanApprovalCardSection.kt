package si.goat.mobile.features.inbox

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.settings.agentapprovals.ApprovalStatusBadge
import si.goat.mobile.features.settings.agentapprovals.HumanApprovalCardView
import si.goat.mobile.features.settings.agentapprovals.SignedDisplayField
import si.goat.mobile.features.settings.agentapprovals.SignedFactsBlock
import si.goat.mobile.features.settings.agentapprovals.UnverifiedAgentReasonBox
import si.goat.mobile.features.settings.agentapprovals.rememberAgentApprovalsStrings

/**
 * Structured `human_approval/1` signed display section shared across Inbox and Bot approval cards.
 * Keeps signed host facts (action summary, target host/scope, risk tier, lease TTL, safe origin)
 * strictly separated from any `unverifiedAgentReason` prose, never exposing raw secrets/tokens.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun HumanApprovalCardSection(
    card: HumanApprovalCardView,
    modifier: Modifier = Modifier,
) {
    val strings = rememberAgentApprovalsStrings()
    val colors = GoatTheme.colors
    val metadataFacts = buildList {
        card.targetHost?.let { add(SignedDisplayField(strings.targetLabel, it)) }
        card.scope?.let { add(SignedDisplayField(strings.scopeLabel, it)) }
        card.safeOrigin?.let { add(SignedDisplayField(strings.originLabel, it)) }
    }
    val allSignedFacts = metadataFacts + card.signedDisplayFields

    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (card.riskClass != null || card.leaseTtlLabel != null) {
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(12.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                card.riskClass?.let { risk ->
                    ApprovalStatusBadge(
                        label = strings.riskLabel(risk),
                        tone = card.riskTone ?: risk.tone,
                    )
                }
                card.leaseTtlLabel?.let { ttl ->
                    Text(
                        text = "${strings.leaseDurationLabel}: ${strings.leaseDurationValue(ttl)}",
                        style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"),
                        color = colors.foregroundMuted,
                    )
                }
            }
        }
        if (card.actionSummary.isNotBlank()) {
            Text(
                text = card.actionSummary,
                style = MaterialTheme.typography.titleSmall,
                fontWeight = FontWeight.SemiBold,
                color = colors.foreground,
            )
        }
        SignedFactsBlock(allSignedFacts)
        UnverifiedAgentReasonBox(
            reason = card.unverifiedAgentReason,
            label = strings.unverified,
        )
    }
}
