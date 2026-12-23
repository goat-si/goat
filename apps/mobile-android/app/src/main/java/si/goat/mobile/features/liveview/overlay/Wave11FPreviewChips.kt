package si.goat.mobile.features.liveview.overlay

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Public
import androidx.compose.material.icons.rounded.Smartphone
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleStartEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatEntryKey
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

private val PREVIEW_CHIPS_END_CLEARANCE = 112.dp

/**
 * The device and browser preview buttons of RN's FloatingWorkingControl (floating-working-control.tsx:237-241,
 * device/browser-preview-button.tsx:15, ThreadDetailScreen.tsx:1638-1647): a floating control over the feed's bottom
 * edge with no layout height, so it never takes rows from the feed. The end stays clear for the feed's jump-to-latest
 * button, which RN draws in the same control.
 */
@Composable
internal fun visiblePreviewChips(surfaces: Wave11FThreadSurfaces): List<Wave11FPreviewChipModel> {
    val navigator = LocalGoatNavigator.current
    val devices by surfaces.devicePreviewDevices.collectAsStateWithLifecycle()
    val browserTabs by surfaces.browserTabs.collectAsStateWithLifecycle()
    WatchThreadDevices(surfaces)
    return wave11fPreviewChips(
        environmentId = surfaces.environmentId,
        threadId = surfaces.threadId,
        devices = devices,
        browserTabs = browserTabs,
        canOpenDevicePreview = navigator.canOpen(GoatRouteName.ThreadDevicePreview),
        canOpenBrowserPreview = navigator.canOpen(GoatRouteName.ThreadBrowserPreview),
    ).filter { navigator.canDraw(it.route) }
}

/** Keeps the thread's devices current while the thread is on top and the app is open. */
@Composable
private fun WatchThreadDevices(surfaces: Wave11FThreadSurfaces) {
    val source = surfaces.services.devicePreviewSource ?: return
    val focused = wave11fNavigationFocused(LocalGoatNavigator.current.stack, LocalGoatEntryKey.current)
    if (focused) LifecycleStartEffect(source, surfaces.scopedThreadKey) {
        val watch = source.watchDevices(surfaces.scopedThreadKey)
        onStopOrDispose { watch.close() }
    }
}

@Composable
internal fun Wave11FPreviewChipsBar(
    chips: List<Wave11FPreviewChipModel>,
    modifier: Modifier = Modifier,
) {
    if (chips.isEmpty()) return
    val navigator = LocalGoatNavigator.current
    val colors = GoatTheme.colors
    Row(
        modifier = modifier
            .padding(horizontal = 12.dp, vertical = 4.dp)
            .horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        for (chip in chips) {
            val icon = when (chip.kind) {
                Wave11FPreviewChipKind.DEVICE -> Icons.Rounded.Smartphone
                Wave11FPreviewChipKind.BROWSER -> Icons.Rounded.Public
            }
            Surface(
                onClick = { navigator.navigate(chip.route) },
                shape = CircleShape,
                color = colors.card,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                shadowElevation = 2.dp,
                modifier = Modifier.defaultMinSize(
                    minWidth = GoatTokens.MinTouchTarget,
                    minHeight = GoatTokens.MinTouchTarget,
                ),
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Icon(
                        imageVector = icon,
                        contentDescription = null,
                        tint = colors.foreground,
                        modifier = Modifier.size(16.dp),
                    )
                    Text(
                        text = chip.label.resolve(),
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.foreground,
                        maxLines = 1,
                        softWrap = false,
                    )
                }
            }
        }
    }
}

@Composable
internal fun BoxScope.Wave11FPreviewChips(chips: List<Wave11FPreviewChipModel>) {
    if (chips.isEmpty()) return
    Wave11FPreviewChipsBar(
        chips = chips,
        modifier = Modifier
            .align(Alignment.BottomStart)
            .padding(end = PREVIEW_CHIPS_END_CLEARANCE, bottom = 4.dp),
    )
}
