package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatPillChip
import si.goat.mobile.designsystem.components.GoatPillLabel
import si.goat.mobile.designsystem.components.GoatProviderInstanceBadgeGlyph
import si.goat.mobile.designsystem.components.GoatProviderKind
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.accountIn

/** The accounts of the driver of [key], one option each, or nothing when that account is the only one. */
internal fun siblingAccounts(models: List<ComposerModelOption>, key: String): List<ComposerModelOption> {
    val account = models.firstOrNull { it.providerInstanceKey == key && it.providerHasSiblings } ?: return emptyList()
    return models.filter { it.providerDriver == account.providerDriver }.distinctBy { it.providerInstanceKey }
        .takeIf { it.size > 1 }.orEmpty()
}

/** The account's name where the reader needs it: only when another account has the same driver. */
internal fun ComposerModelOption.accountNameIfShared(): String? = provider.trim().takeIf { providerHasSiblings && it.isNotEmpty() }

/** The provider mark of one account, with its dot. */
@Composable
internal fun ProviderAccountGlyph(option: ComposerModelOption, size: Dp, tint: Color, modifier: Modifier = Modifier) {
    GoatProviderInstanceBadgeGlyph(
        kind = GoatProviderKind.resolveInstance(option.providerDriver, option.providerInstanceId, option.provider, option.id),
        accentHex = option.providerAccentColor,
        size = size,
        tint = tint,
        modifier = modifier,
    )
}

/** The mark of the account a composer sends with. A sibling's colour is never shown for it ([accountIn]). */
@Composable
internal fun ProviderAccountGlyph(
    model: ComposerModelOption?,
    selection: ComposerSelection,
    size: Dp,
    tint: Color,
    modifier: Modifier = Modifier,
) {
    GoatProviderInstanceBadgeGlyph(
        kind = GoatProviderKind.resolveInstance(model?.providerDriver, selection.providerInstanceId, model?.provider, selection.modelId),
        accentHex = model?.accountIn(selection)?.providerAccentColor,
        size = size,
        tint = tint,
        modifier = modifier,
    )
}

/** Flat label on a model row: which account the model belongs to. */
@Composable
internal fun ProviderAccountPill(name: String, content: Color, container: Color, modifier: Modifier = Modifier) {
    Text(
        text = name,
        fontSize = 12.sp,
        lineHeight = 16.sp,
        fontWeight = FontWeight.Medium,
        color = content,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
        modifier = modifier
            .widthIn(max = 112.dp)
            .background(container, RoundedCornerShape(6.dp))
            .padding(horizontal = 6.dp, vertical = 2.dp),
    )
}

/**
 * Top of the Stage 2 card while the shown account has siblings: whose models these are, and one tap to the other accounts of
 * the same provider. Draws nothing for a provider with one account.
 */
@Composable
internal fun ModelPickerAccountBar(
    models: List<ComposerModelOption>,
    activeTab: ModelPickerProviderTab,
    onSelectTab: (ModelPickerProviderTab) -> Unit,
) {
    val key = (activeTab as? ModelPickerProviderTab.Provider)?.key ?: return
    val accounts = remember(models, key) { siblingAccounts(models, key) }
    val active = accounts.firstOrNull { it.providerInstanceKey == key } ?: return
    val colors = GoatTheme.colors
    Column(modifier = Modifier.fillMaxWidth()) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
            modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget).padding(horizontal = 12.dp, vertical = 6.dp),
        ) {
            ProviderAccountGlyph(active, size = 20.dp, tint = colors.foreground)
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = active.provider,
                    style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                val detail = listOfNotNull(active.providerMaskedEmail, active.providerAccountLabel).distinct().joinToString(" · ")
                if (detail.isNotEmpty()) {
                    Text(
                        text = detail,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
        Row(
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 12.dp).selectableGroup(),
        ) {
            accounts.forEach { account ->
                GoatPillChip(
                    selected = account.providerInstanceKey == key,
                    onClick = { onSelectTab(ModelPickerProviderTab.Provider(account.providerInstanceKey, account.provider)) },
                    accessibilityLabel = stringResource(R.string.b29_account_use, account.provider),
                    role = Role.Tab,
                ) { chip ->
                    ProviderAccountGlyph(account, size = 14.dp, tint = chip.content)
                    GoatPillLabel(account.provider, chip.content, maxWidth = 120.dp)
                }
            }
        }
    }
}
