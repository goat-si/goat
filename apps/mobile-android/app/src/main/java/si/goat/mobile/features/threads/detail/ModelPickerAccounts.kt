package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatProviderInstanceBadgeGlyph
import si.goat.mobile.designsystem.components.GoatProviderKind
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.accountIn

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

/** What tells the account apart from one with the same name: its masked address, and its plan or workspace. */
private fun ComposerModelOption.accountDetails(): List<String> = listOfNotNull(providerMaskedEmail, providerAccountLabel).distinct() - provider

/**
 * Top of the Stage 2 card for a provider with several accounts: one line that says whose models are listed, and a menu to list
 * those of another account. While the other accounts list no models there is nothing to switch to, so the line only names the
 * account. Draws nothing for a provider with one account.
 */
@Composable
internal fun ModelPickerAccountMenu(
    accounts: List<ComposerModelOption>,
    active: ComposerModelOption,
    onSelectAccount: (ComposerModelOption) -> Unit,
) {
    val canSwitch = accounts.size > 1
    if (!canSwitch && !active.providerHasSiblings) return
    val colors = GoatTheme.colors
    var expanded by remember { mutableStateOf(false) }
    Box(modifier = Modifier.fillMaxWidth()) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .then(
                    if (canSwitch) {
                        Modifier.clickable(onClickLabel = stringResource(R.string.b30_account_change), role = Role.DropdownList) { expanded = true }
                    } else {
                        Modifier
                    },
                )
                .padding(start = 12.dp, end = 4.dp),
        ) {
            ProviderAccountGlyph(active, size = 16.dp, tint = colors.foreground)
            Text(
                text = buildAnnotatedString {
                    withStyle(SpanStyle(color = colors.foreground, fontWeight = FontWeight.SemiBold)) { append(active.provider) }
                    active.accountDetails().firstOrNull()?.let { append(" · $it") }
                },
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            if (canSwitch) {
                Box(modifier = Modifier.size(GoatTokens.MinTouchTarget), contentAlignment = Alignment.Center) {
                    Icon(Icons.Rounded.ExpandMore, contentDescription = null, tint = colors.foregroundTertiary, modifier = Modifier.size(18.dp))
                }
            }
        }
        PickerDropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
            AccountMenuRows(accounts, active) { account ->
                expanded = false
                if (account.providerInstanceKey != active.providerInstanceKey) onSelectAccount(account)
            }
        }
    }
}

/** One row per account. A check mark, and nothing else, marks the account whose models are listed. */
@Composable
internal fun AccountMenuRows(accounts: List<ComposerModelOption>, active: ComposerModelOption, onPick: (ComposerModelOption) -> Unit) {
    accounts.forEach { account ->
        AccountMenuItem(account, selected = account.providerInstanceKey == active.providerInstanceKey) { onPick(account) }
    }
}

@Composable
private fun AccountMenuItem(account: ComposerModelOption, selected: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    DropdownMenuItem(
        text = {
            Column {
                Text(
                    text = account.provider,
                    style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                val details = account.accountDetails()
                if (details.isNotEmpty()) {
                    Text(
                        text = details.joinToString(" · "),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        },
        leadingIcon = { ProviderAccountGlyph(account, size = 16.dp, tint = colors.foreground) },
        trailingIcon = if (selected) {
            { Icon(Icons.Rounded.Check, contentDescription = null, tint = colors.foreground, modifier = Modifier.size(16.dp)) }
        } else {
            null
        },
        onClick = onClick,
        modifier = Modifier
            .widthIn(min = 232.dp)
            .heightIn(min = GoatTokens.MinTouchTarget)
            .semantics {
                role = Role.RadioButton
                this.selected = selected
            },
    )
}
