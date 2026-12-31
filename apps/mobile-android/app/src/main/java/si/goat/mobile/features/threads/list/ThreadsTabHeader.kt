package si.goat.mobile.features.threads.list

import androidx.compose.material3.IconButton
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.WifiOff
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.focus.FocusRequester
import si.goat.mobile.designsystem.components.requestFocusSafely
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommand
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommandEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.components.GoatWorkspaceSearchField
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.navigation.WorkspaceHeaderIconButton

/**
 * Threads tab header title: GOAT brand lockup plus the quiet connection pill beside it
 * (RN features/workspace/ThreadsTabHeader.tsx:25-34, components/CompactBrandTitle.tsx:20-70,
 * features/home/WorkspaceConnectionTitle.tsx:197-256).
 *
 * Tap on the connection pill opens RN `SettingsEnvironments` via [LocalGoatNavigator]; when that
 * destination is not registered (`canOpen` is false), the pill renders without a tap target.
 */
@Composable
fun ThreadsTabHeaderTitle(
    connectionState: CoreConnectionState,
    isOffline: Boolean,
    isLoading: Boolean,
    hasMachines: Boolean,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val navigator = LocalGoatNavigator.current
    val canOpenEnvironments = navigator.canOpen(GoatRouteName.SettingsEnvironments)
    val brandDescription = stringResource(
        R.string.threads_brand_a11y,
        stringResource(R.string.tab_threads),
    )
    val pill = resolveThreadsConnectionPill(
        connectionState = connectionState,
        isOffline = isOffline,
        isLoading = isLoading,
        hasMachines = hasMachines,
    )

    val nameStyle = MaterialTheme.typography.titleLarge.copy(fontWeight = FontWeight.Bold, letterSpacing = 0.72.sp)
    val measurer = rememberTextMeasurer()
    val nameWidth = with(LocalDensity.current) { remember(measurer, nameStyle) { measurer.measure("GOAT", nameStyle).size.width }.toDp() }
    BoxWithConstraints(modifier = modifier, contentAlignment = Alignment.Center) {
        // The narrow list beside a thread on an upright tablet has no room for the mark, the name and the connection. The name is
        // never cut: first the mark goes, and while there is something to say about the connection, that takes the name's place.
        val markAndName = MarkWidth + 6.dp + nameWidth
        val hasRoomForMark = maxWidth >= markAndName
        val showsName = pill == null || maxWidth >= markAndName + ReadablePillWidth
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (showsName) {
                Row(
                    modifier = Modifier.semantics(mergeDescendants = true) {
                        heading()
                        contentDescription = brandDescription
                    },
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    if (hasRoomForMark) {
                        Icon(
                            painter = painterResource(R.drawable.ic_goat_wordmark),
                            contentDescription = null,
                            tint = colors.foreground,
                            modifier = Modifier.size(width = MarkWidth, height = 15.dp),
                        )
                    }
                    Text(
                        text = "GOAT",
                        style = nameStyle,
                        color = colors.foreground,
                        maxLines = 1,
                        softWrap = false,
                    )
                }
            }

            if (pill != null) {
                val label = localizedConnectionPillLabel(pill)
                val pillSurface: @Composable () -> Unit = {
                    Surface(
                        shape = CircleShape,
                        color = colors.groupedCard,
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 10.dp, vertical = 3.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(5.dp),
                        ) {
                            if (pill.kind == ThreadsConnectionPillKind.DEGRADED) {
                                Icon(
                                    imageVector = Icons.Outlined.WifiOff,
                                    contentDescription = null,
                                    tint = colors.foregroundMuted,
                                    modifier = Modifier.size(13.dp),
                                )
                            }
                            Text(
                                text = label,
                                style = MaterialTheme.typography.labelMedium,
                                color = colors.foregroundMuted,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }

                if (canOpenEnvironments) {
                    Box(
                        modifier = Modifier
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .semantics(mergeDescendants = true) { contentDescription = label }
                            .clickable(role = Role.Button) { navigator.openSettingsEnvironments() },
                        contentAlignment = Alignment.Center,
                    ) {
                        pillSurface()
                    }
                } else {
                    Box(
                        modifier = Modifier.semantics(mergeDescendants = true) { contentDescription = label },
                        contentAlignment = Alignment.Center,
                    ) {
                        pillSurface()
                    }
                }
            }
        }
    }
}

private val MarkWidth = 26.dp
private val ReadablePillWidth = 88.dp

/** Threads tab trailing header control. The search takes the place of the header (RN features/workspace/ThreadsTabHeader.tsx:83-89). */
@Composable
fun ThreadsTabHeaderTrailing(onOpenSearch: () -> Unit, modifier: Modifier = Modifier) {
    WorkspaceHeaderIconButton(
        imageVector = Icons.Rounded.Search,
        contentDescription = stringResource(R.string.threads_search),
        onClick = onOpenSearch,
        modifier = modifier,
    )
}

/**
 * The search of a tab, in the place of its header while it is open
 * (RN features/workspace/ThreadsTabHeader.tsx:68-117, WorkspaceSearchField.tsx Android).
 *
 * Autofocuses on open, clear refocuses the input, IME Search hides the keyboard, and Android
 * hardware Back hides the keyboard first and cancels search on the next press.
 */
@Composable
fun WorkspaceSearchHeader(
    query: String,
    onQueryChange: (String) -> Unit,
    onClear: () -> Unit,
    onCancelSearch: () -> Unit,
    modifier: Modifier = Modifier,
    isKeyboardVisible: (() -> Boolean)? = null,
    placeholder: String = stringResource(R.string.threads_search),
    clearLabel: String = stringResource(R.string.threads_clear_search),
) {
    val density = LocalDensity.current
    val imeBottomPx = WindowInsets.ime.getBottom(density)
    val focus = remember { FocusRequester() }
    HardwareKeyboardCommandEffect(HardwareKeyboardCommand.FocusSearch) {
        focus.requestFocusSafely()
        true
    }
    val focusManager = LocalFocusManager.current
    val keyboardController = LocalSoftwareKeyboardController.current
    val field = remember { ThreadsSearchFieldState(query) }
    LaunchedEffect(query) { field.queryChanged(query) }

    BackHandler(enabled = true) {
        val keyboardOpen = isKeyboardVisible?.invoke() ?: (imeBottomPx > 0)
        when (threadsSearchBack(searchOpen = true, keyboardVisible = keyboardOpen)) {
            ThreadsSearchBack.DISMISS_KEYBOARD -> {
                keyboardController?.hide()
                focusManager.clearFocus()
            }
            ThreadsSearchBack.CANCEL_SEARCH -> {
                keyboardController?.hide()
                focusManager.clearFocus()
                onCancelSearch()
            }
            ThreadsSearchBack.IGNORE -> Unit
        }
    }

    Row(
        modifier = modifier.fillMaxWidth().padding(start = 4.dp, end = GoatTokens.HeaderEdgePadding),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        IconButton(
            onClick = {
                keyboardController?.hide()
                focusManager.clearFocus()
                onCancelSearch()
            },
            modifier = Modifier.size(GoatTokens.MinTouchTarget),
        ) {
            Icon(Icons.AutoMirrored.Outlined.ArrowBack, contentDescription = stringResource(R.string.threads_cancel_search), tint = GoatTheme.colors.foreground)
        }
        GoatWorkspaceSearchField(
            query = field.text,
            placeholder = placeholder,
            clearContentDescription = clearLabel,
            onQueryChange = { field.typed(it); onQueryChange(it) },
            onClear = { field.cleared(); onClear() },
            autoFocus = true,
            focusRequester = focus,
            onExit = onCancelSearch,
        )
    }
}

@Composable
private fun localizedConnectionPillLabel(pill: ThreadsConnectionPill): String = when {
    pill.label == "Offline" -> stringResource(R.string.threads_status_offline)
    pill.label == "Syncing…" -> stringResource(R.string.threads_status_syncing)
    pill.label == "Reconnecting to computer…" -> stringResource(R.string.threads_status_reconnecting_hub)
    pill.label == "Reconnecting…" -> stringResource(R.string.threads_status_reconnecting)
    pill.label == "Computer unreachable" -> stringResource(R.string.threads_status_hub_unreachable)
    pill.label == "Machine unreachable" -> stringResource(R.string.threads_status_machine_unreachable)
    pill.label == "Not connected" -> stringResource(R.string.threads_status_not_connected)
    pill.label.startsWith("Reconnecting to ") -> stringResource(
        R.string.threads_status_reconnecting_to,
        pill.label.removePrefix("Reconnecting to "),
    )
    else -> pill.label
}

private fun GoatNavigator.openSettingsEnvironments(): Boolean {
    val page = GoatRoute.settingsPageRoute(GoatRouteName.SettingsEnvironments) ?: return false
    return if (canOpen(GoatRouteName.Settings)) openSettings(page) else navigate(page)
}
