package si.goat.mobile.designsystem.components

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.ModalBottomSheetDefaults
import androidx.compose.material3.ModalBottomSheetProperties
import androidx.compose.material3.SheetState
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.iconMuted
import si.goat.mobile.designsystem.theme.sheet

private const val SheetGrabberAlpha = 0.4f
private const val SheetScrimAlpha = 0.32f

/**
 * Centered top drag grabber for GOAT bottom sheets.
 *
 * Mirrors the iOS system sheet grabber enabled via `.presentationDragIndicator(.visible)`
 * (`ThreadComposerComponents.swift:812`, UIKit 36x5pt pill; `GoatLayout.SheetGrabberWidth` /
 * `GoatLayout.SheetGrabberHeight`). Rendered in `colors.iconMuted` at 40% opacity with 8dp top
 * and 4dp bottom padding.
 *
 * Android deviation: clears TalkBack semantics (`clearAndSetSemantics`) because the grabber is
 * decorative; when hosted inside [GoatModalSheet], the outer Material3 drag-handle container
 * still provides system sheet accessibility actions.
 */
@Composable
fun GoatSheetGrabber(
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Box(
        modifier = modifier
            .fillMaxWidth()
            .padding(top = 8.dp, bottom = 4.dp)
            .clearAndSetSemantics { },
        contentAlignment = Alignment.Center,
    ) {
        Box(
            modifier = Modifier
                .size(
                    width = GoatLayout.SheetGrabberWidth,
                    height = GoatLayout.SheetGrabberHeight,
                )
                .clip(CircleShape)
                .background(colors.iconMuted.copy(alpha = SheetGrabberAlpha)),
        )
    }
}

/**
 * The one header of every sheet (`MOB-CRAFT-06`): a centered title, close on the leading side and at most one control
 * on the trailing side. [closeIsBack] draws an arrow for a page inside the sheet. [parentPadding] is the horizontal
 * padding the parent already has, so the close button stands at the same place in every sheet.
 */
@Composable
fun GoatSheetHeader(
    title: String,
    modifier: Modifier = Modifier,
    onClose: (() -> Unit)?,
    closeEnabled: Boolean = true,
    closeIsBack: Boolean = false,
    closeContentDescription: String = stringResource(if (closeIsBack) R.string.action_back else R.string.action_close),
    subtitle: String? = null,
    subtitleColor: Color = GoatTheme.colors.foregroundMuted,
    parentPadding: Dp = 0.dp,
    trailing: (@Composable () -> Unit)? = null,
) = GoatSheetHeaderRow(modifier, onClose, closeEnabled, closeIsBack, closeContentDescription, parentPadding, trailing) {
    Column(horizontalAlignment = Alignment.CenterHorizontally) {
        Text(
            text = title,
            style = GoatType.HeaderTitle,
            color = GoatTheme.colors.foreground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.semantics { heading() },
        )
        if (!subtitle.isNullOrBlank()) {
            Text(text = subtitle, style = GoatType.Caption, color = subtitleColor, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

/** [GoatSheetHeader] for a sheet whose title is a control, such as a segmented control. */
@Composable
fun GoatSheetHeaderRow(
    modifier: Modifier = Modifier,
    onClose: (() -> Unit)? = null,
    closeEnabled: Boolean = true,
    closeIsBack: Boolean = false,
    closeContentDescription: String = stringResource(if (closeIsBack) R.string.action_back else R.string.action_close),
    parentPadding: Dp = 0.dp,
    trailing: (@Composable () -> Unit)? = null,
    title: @Composable () -> Unit,
) {
    Layout(
        contents = listOf(
            {
                if (onClose != null) {
                    GoatHeaderCircleButton(
                        icon = if (closeIsBack) Icons.AutoMirrored.Rounded.ArrowBack else Icons.Rounded.Close,
                        contentDescription = closeContentDescription,
                        onClick = onClose,
                        enabled = closeEnabled,
                    )
                }
            },
            { Box { title() } },
            { Box { trailing?.invoke() } },
        ),
        modifier = modifier.fillMaxWidth(),
    ) { (closeSlot, titleSlot, trailingSlot), constraints ->
        val edge = (GoatLayout.ScreenHorizontalPadding - HeaderSlotInset - parentPadding).roundToPx()
        val gap = GoatLayout.HeaderSpacing.roundToPx()
        val loose = constraints.copy(minWidth = 0, minHeight = 0)
        val width = constraints.maxWidth
        val leading = closeSlot.firstOrNull()?.measure(loose)
        val action = trailingSlot.first().measure(loose)
        val start = edge + (leading?.width?.plus(gap) ?: 0)
        val end = width - edge - (if (action.width > 0) action.width + gap else 0)
        val center = titleSlot.first().measure(loose.copy(maxWidth = (end - start).coerceAtLeast(0)))
        val height = maxOf(GoatLayout.HeaderHeight.roundToPx(), center.height, action.height)
        layout(width, height) {
            leading?.placeRelative(edge, (height - leading.height) / 2)
            // Centered in the sheet. Only a wide control pushes the title aside.
            center.placeRelative(((width - center.width) / 2).coerceIn(start, maxOf(start, end - center.width)), (height - center.height) / 2)
            action.placeRelative(width - edge - action.width, (height - action.height) / 2)
        }
    }
}

/**
 * Static, non-modal visual shell of a GOAT bottom sheet for embedded layouts and headless renders.
 *
 * Mirrors iOS sheet chrome: top corner radius `GoatRadius.Sheet` (`ComposerPickerState.swift:418`,
 * applied at `ThreadComposerComponents.swift:813`), flat opaque `colors.sheet` fill
 * (`GoatTokens.swift:111` light / `GoatTokens.swift:148` dark, applied at
 * `ThreadComposerComponents.swift:814`), optional [GoatSheetGrabber], and optional
 * [GoatSheetHeader].
 *
 * Android deviation: provides a standalone non-modal container so callers and Robolectric render
 * tests can compose the sheet chrome without presenting a dialog window.
 */
@Composable
fun GoatSheetSurface(
    modifier: Modifier = Modifier,
    showGrabber: Boolean = true,
    title: String? = null,
    onClose: (() -> Unit)? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(
        topStart = GoatRadius.Sheet,
        topEnd = GoatRadius.Sheet,
    )
    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(shape)
            .background(colors.sheet, shape),
    ) {
        CompositionLocalProvider(LocalContentColor provides colors.foreground) {
            if (showGrabber) {
                GoatSheetGrabber()
            }
            if (title != null) {
                GoatSheetHeader(
                    title = title,
                    onClose = onClose,
                )
            }
            content()
        }
    }
}

/**
 * Modal bottom sheet styled to match the native iOS sheet chrome while keeping Android system
 * bottom sheet behaviour.
 *
 * Mirrors iOS `.sheet` presentation styling (`ThreadComposerComponents.swift:811-814`): top corner
 * radius `GoatRadius.Sheet` (`ComposerPickerState.swift:418`), `colors.sheet` container
 * (`GoatTokens.swift:111` / `:148`), `colors.foreground` ink, zero tonal elevation, and a top drag
 * grabber ([GoatSheetGrabber]).
 *
 * Android deviation: wraps Material3 [ModalBottomSheet] so drag gestures, scrim dismissal, IME
 * insets, and Android predictive back navigation remain native.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun GoatModalSheet(
    onDismissRequest: () -> Unit,
    modifier: Modifier = Modifier,
    sheetState: SheetState = rememberModalBottomSheetState(),
    title: String? = null,
    onClose: (() -> Unit)? = null,
    closeEnabled: Boolean = true,
    properties: ModalBottomSheetProperties = ModalBottomSheetDefaults.properties,
    contentWindowInsets: @Composable () -> WindowInsets = {
        WindowInsets.navigationBars.union(WindowInsets.ime).only(WindowInsetsSides.Bottom)
    },
    content: @Composable ColumnScope.() -> Unit,
) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(
        topStart = GoatRadius.Sheet,
        topEnd = GoatRadius.Sheet,
    )
    ModalBottomSheet(
        onDismissRequest = onDismissRequest,
        modifier = modifier.clearFocusOnOutsideTouch(),
        sheetState = sheetState,
        shape = shape,
        containerColor = colors.sheet,
        contentColor = colors.foreground,
        tonalElevation = 0.dp,
        scrimColor = Color.Black.copy(alpha = SheetScrimAlpha),
        dragHandle = { GoatSheetGrabber() },
        contentWindowInsets = contentWindowInsets,
        // Guarded flows pass shouldDismissOnBackPress = false and block the scrim themselves.
        properties = properties,
    ) {
        if (title != null) {
            GoatSheetHeader(
                title = title,
                onClose = onClose,
                closeEnabled = closeEnabled,
            )
        }
        content()
    }
}
