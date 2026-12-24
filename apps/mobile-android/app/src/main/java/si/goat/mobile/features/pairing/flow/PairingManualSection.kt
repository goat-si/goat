package si.goat.mobile.features.pairing.flow

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * Mirrors RN `PairingInputRow` (`PairingManualSection.tsx`):
 * Label stacks above input so translated strings and large font scales never clip or squeeze typing space.
 */
@Composable
fun PairingInputRow(
    label: String,
    value: String,
    onValueChange: (String) -> Unit,
    placeholder: String,
    modifier: Modifier = Modifier,
    keyboardType: KeyboardType = KeyboardType.Text,
    imeAction: ImeAction = ImeAction.Done,
    onSubmit: (() -> Unit)? = null,
    onFocus: (() -> Unit)? = null,
    focusRequester: FocusRequester? = null,
) {
    val colors = GoatTheme.colors
    var wasFocused by remember { mutableStateOf(false) }

    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Text(
            text = label,
            style = PairingText.xsMedium,
            color = colors.foregroundMuted,
            modifier = Modifier.clearAndSetSemantics {},
        )
        BasicTextField(
            value = value,
            onValueChange = onValueChange,
            singleLine = true,
            textStyle = PairingText.base.copy(color = colors.foreground),
            cursorBrush = SolidColor(colors.foreground),
            keyboardOptions = KeyboardOptions(
                capitalization = KeyboardCapitalization.None,
                autoCorrectEnabled = false,
                keyboardType = keyboardType,
                imeAction = imeAction,
            ),
            keyboardActions = KeyboardActions(
                onGo = { onSubmit?.invoke() },
                onDone = { onSubmit?.invoke() },
            ),
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .then(focusRequester?.let { Modifier.focusRequester(it) } ?: Modifier)
                .onFocusChanged { focusState ->
                    val focused = focusState.isFocused
                    if (focused && !wasFocused) {
                        onFocus?.invoke()
                    }
                    wasFocused = focused
                }
                .semantics { contentDescription = label },
            decorationBox = { innerTextField ->
                Box(
                    contentAlignment = Alignment.CenterStart,
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    if (value.isEmpty() && placeholder.isNotEmpty()) {
                        Text(
                            text = placeholder,
                            style = PairingText.base,
                            color = colors.foregroundTertiary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    innerTextField()
                }
            },
        )
    }
}

/**
 * Mirrors RN `PairingManualSection` (`apps/mobile/src/features/connection/PairingManualSection.tsx`):
 * Collapsed "Advanced" disclosure row; expanded shows the Pen link field + "Pair with link". RN's Address and Code fields
 * pair a GOAT 1 hub, which this app cannot do, so they are left out.
 */
@Composable
fun PairingManualSection(
    expanded: Boolean,
    onToggleExpanded: () -> Unit,
    penLinkInput: String,
    onChangePenLink: (String) -> Unit,
    onSubmitPenLink: () -> Unit,
    penSubmitDisabled: Boolean,
    onFocusPenInput: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
    penInputFocus: FocusRequester? = null,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors

    val expandedLabel = stringResource(if (expanded) R.string.settings_suite_expanded else R.string.settings_suite_collapsed)
    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 52.dp)
                .clip(PairingCardShape)
                .background(colors.card)
                .clickable(
                    role = Role.Button,
                    onClick = onToggleExpanded,
                )
                .semantics {
                    stateDescription = expandedLabel
                }
                .padding(horizontal = 16.dp, vertical = 12.dp),
        ) {
            Text(
                text = stringResource(R.string.settings_suite_advanced),
                style = PairingText.base,
                color = colors.foreground,
                modifier = Modifier.weight(1f),
            )
            Icon(
                imageVector = if (expanded) Icons.Rounded.KeyboardArrowUp else Icons.Rounded.KeyboardArrowDown,
                contentDescription = null,
                tint = colors.foregroundTertiary,
                modifier = Modifier.size(20.dp),
            )
        }

        if (expanded) {
            Column(
                modifier = Modifier.fillMaxWidth(),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                PairingSectionLabel(text = tr("Or paste a Pen pairing link"))
                PairingCard(
                    contentPadding = PaddingValues(0.dp),
                    verticalSpacing = 0.dp,
                ) {
                    PairingInputRow(
                        label = tr("Pen link"),
                        value = penLinkInput,
                        onValueChange = onChangePenLink,
                        placeholder = "goat2://pair?pen=…",
                        keyboardType = KeyboardType.Uri,
                        imeAction = ImeAction.Go,
                        onSubmit = {
                            if (!penSubmitDisabled) onSubmitPenLink()
                        },
                        onFocus = onFocusPenInput,
                        focusRequester = penInputFocus,
                    )
                }
                Box(modifier = Modifier.padding(horizontal = 4.dp)) {
                    PairingPill(
                        label = tr("Pair with link"),
                        tone = PairingPillTone.Primary,
                        enabled = !penSubmitDisabled,
                        onClick = onSubmitPenLink,
                    )
                }
                PairingCaption(
                    text = tr("Paste a goat2://pair?pen=… link from GOAT Desktop to verify a 6-digit code without using the camera."),
                )
            }
        }
    }
}
