package si.goat.mobile.features.prs.sheets

import si.goat.mobile.navigation.GoatBeforeRemove
import si.goat.mobile.designsystem.components.GoatDiscardDialog
import si.goat.mobile.designsystem.components.GoatSegmentedControl
import si.goat.mobile.designsystem.components.rememberDiscardGuard
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.components.GoatSheetHeader
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * Shared Android sheet and full-screen modal container for pull request forms.
 * Port of `apps/mobile/src/features/pull-requests/PullRequestSheetContent.tsx:10-68` (Android branch:
 * inline sheet header, scrollable body with the submit footer inside the scroll container so partial-height
 * sheets keep the submit button reachable above the IME, and dismiss disabled while busy).
 *
 * [dirty]: the form holds words that closing would throw away, so every way out asks first.
 */
@Composable
internal fun PullRequestSheetContent(
    title: String,
    subtitle: String,
    onClose: () -> Unit,
    busy: Boolean = false,
    dirty: Boolean = false,
    fullScreen: Boolean = false,
    modifier: Modifier = Modifier,
    footer: (@Composable () -> Unit)? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    // Block hardware/predictive back while an async submission is in flight (RN gestureEnabled = !busy),
    // and the sheet's scrim tap and drag dismissal through the navigator's beforeRemove guard (N7-307).
    val discard = rememberDiscardGuard(isDirty = dirty, isBusy = busy, onClose = onClose)
    BackHandler(enabled = busy || dirty) { if (!busy) discard.close() }
    GoatBeforeRemove { busy || discard.holds() }
    GoatDiscardDialog(discard)

    val colors = GoatTheme.colors
    val containerModifier = if (fullScreen) {
        modifier
            .fillMaxSize()
            .background(colors.card)
            .windowInsetsPadding(WindowInsets.statusBars)
            .windowInsetsPadding(
                WindowInsets.ime.union(WindowInsets.navigationBars).only(WindowInsetsSides.Bottom),
            )
    } else {
        modifier.fillMaxWidth()
    }

    Column(containerModifier) {
        GoatSheetHeader(
            title = appCopy().phrase(title),
            subtitle = subtitle,
            onClose = discard::close,
            closeEnabled = !busy,
        )
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .then(if (fullScreen) Modifier.weight(1f) else Modifier)
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp)
                .padding(top = 16.dp, bottom = 20.dp)
                .alpha(if (busy) 0.72f else 1f),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            content()
            // Android partial-height sheets keep submit actions within the scrollable form
            // (`PullRequestSheetContent.tsx:58-60`).
            if (footer != null) {
                Box(
                    Modifier
                        .fillMaxWidth()
                        .padding(top = 4.dp)
                        .heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    footer()
                }
            }
        }
    }
}

/**
 * Primary neutral-ink full-width submit button (`PullRequestReviewSheet.tsx:149-162`,
 * `PullRequestEditScreen.tsx:129-137`, `PullRequestInlineCommentScreen.tsx:96-112`).
 */
@Composable
internal fun PullRequestPrimaryButton(
    label: String,
    enabled: Boolean,
    loading: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Button(
        onClick = onClick,
        enabled = enabled && !loading,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        colors = ButtonDefaults.buttonColors(
            containerColor = colors.primary,
            contentColor = colors.onPrimary,
            disabledContainerColor = colors.groupedCard,
            disabledContentColor = colors.foregroundMuted,
        ),
        elevation = ButtonDefaults.buttonElevation(defaultElevation = 0.dp, pressedElevation = 0.dp),
        modifier = modifier
            .fillMaxWidth()
            .height(GoatTokens.MinTouchTarget),
    ) {
        if (loading) {
            CircularProgressIndicator(
                color = colors.onPrimary,
                strokeWidth = 2.dp,
                modifier = Modifier
                    .padding(end = 8.dp)
                    .size(16.dp),
            )
        }
        Text(
            text = tr(label),
            style = MaterialTheme.typography.labelLarge,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/**
 * Capsule segmented control matching the iOS trunk shape (used for review verdict selection in
 * `PullRequestReviewSheet.tsx:166-176`).
 */
@Composable
internal fun <T> PullRequestCapsuleSegmentedControl(
    options: List<Pair<T, String>>,
    selected: T,
    enabled: Boolean,
    onSelect: (T) -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = appCopy()
    // Lane A4's shared segmented control; a disabled control dims and ignores taps.
    GoatSegmentedControl(
        options = options.map { tr(it.second) },
        selectedIndex = options.indexOfFirst { it.first == selected }.coerceAtLeast(0),
        onSelect = { index -> if (enabled) onSelect(options[index].first) },
        modifier = modifier.fillMaxWidth().alpha(if (enabled) 1f else 0.4f),
    )
}

/**
 * Rounded grouped-card text field used across review, comment, edit and inline-comment forms
 * (`rounded-[20px] bg-grouped-card p-4`).
 */
@Composable
internal fun PullRequestFormTextField(
    value: TextFieldValue,
    onValueChange: (TextFieldValue) -> Unit,
    placeholder: String,
    accessibilityLabel: String,
    enabled: Boolean,
    singleLine: Boolean,
    minHeight: Dp,
    maxLength: Int,
    modifier: Modifier = Modifier,
    onBlur: (() -> Unit)? = null,
    keyboardOptions: KeyboardOptions = KeyboardOptions.Default,
    keyboardActions: KeyboardActions = KeyboardActions.Default,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    OutlinedTextField(
        value = value,
        onValueChange = { next ->
            if (next.text.length <= maxLength) {
                onValueChange(next)
            } else {
                val clipped = next.text.take(maxLength)
                onValueChange(next.copy(text = clipped))
            }
        },
        enabled = enabled,
        singleLine = singleLine,
        placeholder = {
            Text(
                text = tr(placeholder),
                style = MaterialTheme.typography.bodyLarge,
                color = colors.foregroundMuted,
            )
        },
        textStyle = MaterialTheme.typography.bodyLarge.copy(color = colors.foreground),
        shape = RoundedCornerShape(20.dp),
        colors = OutlinedTextFieldDefaults.colors(
            focusedBorderColor = colors.focus,
            unfocusedBorderColor = colors.groupedCard,
            disabledBorderColor = colors.groupedCard,
            focusedContainerColor = colors.groupedCard,
            unfocusedContainerColor = colors.groupedCard,
            disabledContainerColor = colors.groupedCard,
            focusedTextColor = colors.foreground,
            unfocusedTextColor = colors.foreground,
            disabledTextColor = colors.foregroundMuted,
        ),
        keyboardOptions = keyboardOptions,
        keyboardActions = keyboardActions,
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = minHeight)
            .semantics { contentDescription = tr(accessibilityLabel) }
            .onFocusChanged { focusState -> if (!focusState.isFocused) onBlur?.invoke() },
    )
}
