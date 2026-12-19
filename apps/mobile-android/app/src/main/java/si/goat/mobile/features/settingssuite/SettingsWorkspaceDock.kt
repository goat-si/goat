package si.goat.mobile.features.settingssuite

import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

/**
 * Whether the workspace dock is drawn over the Settings list, and the bottom space it takes.
 *
 * RN Android opens Settings as a workspace tab: the root page has no Back and the bottom workspace dock stays
 * visible (SettingsScreen.tsx:44-49 androidPhoneSettingsDock and workspaceRoot, :90 onBack undefined, :99-106
 * museDockBottomClearance). The navigation host owns the dock (lane A1), so this is the hook: while
 * `GoatNavigator.isSettingsOpen` on a compact layout, the host draws its dock above the Settings routes and
 * provides `SettingsWorkspaceDock(visible = true, bottomClearance = <dock height + bottom inset>)`.
 *
 * Until the host provides it, the Settings list draws a header Back instead, so the page is never left without
 * a visible way out (pass-4 N5-305).
 */
@Immutable
data class SettingsWorkspaceDock(
    val visible: Boolean = false,
    val bottomClearance: Dp = 0.dp,
)

val LocalSettingsWorkspaceDock = staticCompositionLocalOf { SettingsWorkspaceDock() }

/** The Settings list shows a header Back only while no workspace dock is drawn over it. */
internal fun settingsHubShowsBack(dock: SettingsWorkspaceDock): Boolean = !dock.visible
