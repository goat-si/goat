package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.ComposerModelCapabilities

/**
 * Compact borderless 12sp capability metadata line for Stage 2 model picker rows.
 * Follows Recessed Precision (INV-01, INV-03, INV-07, PHIL-01, PHIL-02): neutral ink, zero pill
 * boxes, tabular numerals, and semantic attention ink only on retirement warnings.
 */
@Composable
internal fun ModelCapabilityStrip(
    capabilities: ComposerModelCapabilities,
    secondaryColor: Color,
    warningColor: Color,
    modifier: Modifier = Modifier,
) {
    if (!capabilities.hasVisibleMetadata) return
    val locale = LocalConfiguration.current.locales.get(0)
    val lifecycle = capabilityLifecycleText(capabilities)
    val tokens = capabilityTokenLabels(capabilities)
    if (lifecycle == null && tokens.isEmpty()) return

    Row(
        modifier = modifier.padding(top = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (lifecycle != null) {
            Text(
                text = lifecycle,
                fontSize = 12.sp,
                lineHeight = 16.sp,
                fontWeight = GoatTokens.emphasisWeight(FontWeight.Medium, locale),
                color = if (capabilities.isRetiring) warningColor else secondaryColor,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        if (tokens.isNotEmpty()) {
            Text(
                text = tokens.joinToString(" · "),
                style = MaterialTheme.typography.bodySmall.copy(
                    fontSize = 12.sp,
                    lineHeight = 16.sp,
                    fontFeatureSettings = "tnum",
                ),
                color = secondaryColor,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

@Composable
internal fun modelCapabilityContentDescription(capabilities: ComposerModelCapabilities): String? {
    if (!capabilities.hasVisibleMetadata) return null
    val parts = buildList {
        capabilityLifecycleText(capabilities)?.let(::add)
        addAll(capabilityTokenLabels(capabilities))
    }
    return parts.takeIf { it.isNotEmpty() }?.joinToString(", ")
}

@Composable
private fun capabilityLifecycleText(capabilities: ComposerModelCapabilities): String? = when {
    capabilities.isRetiring && !capabilities.upgradeTargetSlug.isNullOrBlank() ->
        stringResource(R.string.b30_cap_retiring_upgrade, capabilities.upgradeTargetSlug)
    capabilities.isRetiring ->
        stringResource(R.string.b30_cap_retiring)
    !capabilities.upgradeTargetSlug.isNullOrBlank() ->
        stringResource(R.string.b30_cap_upgrade, capabilities.upgradeTargetSlug)
    else -> null
}

@Composable
private fun capabilityTokenLabels(capabilities: ComposerModelCapabilities): List<String> = buildList {
    capabilities.contextLabel?.let(::add)
    capabilities.maxOutputLabel?.let { add(stringResource(R.string.b30_cap_max_output, it)) }
    if (capabilities.hasImage) add(stringResource(R.string.b30_cap_image))
    if (capabilities.hasVideo) add(stringResource(R.string.b30_cap_video))
    if (capabilities.hasAudio) add(stringResource(R.string.b30_cap_audio))
    if (capabilities.hasPdf) add(stringResource(R.string.b30_cap_pdf))
    if (capabilities.hasReasoning) add(stringResource(R.string.b30_cap_reasoning))
    if (capabilities.hasFast) add(stringResource(R.string.b30_cap_fast))
    if (capabilities.hasWebSearch) add(stringResource(R.string.b30_cap_web))
    if (capabilities.hasMultiAgent) add(stringResource(R.string.b30_cap_multi))
}
