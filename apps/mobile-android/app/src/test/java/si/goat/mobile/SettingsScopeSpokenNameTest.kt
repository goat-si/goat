package si.goat.mobile

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.machines.SettingsHubScreen
import si.goat.mobile.features.settings.SettingsScopeFilter
import si.goat.mobile.features.settings.SettingsSuiteViewModel

/** The filter button of Settings has no text, so TalkBack has only its name. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "ko-w411dp-h891dp-xhdpi", application = android.app.Application::class)
class SettingsScopeSpokenNameTest {
    @Test
    fun theFilterIsNamedInTheLanguageOfThePhone() {
        val viewModel = SettingsSuiteViewModel(PreviewSettingsSuiteService()).also { it.load() }
        val screen = Beta25TestScreen { GoatNativeTheme { SettingsHubScreen(viewModel = viewModel, actions = SettingsActions(canOpen = { true }, open = {}, back = {})) } }
        try {
            assertTrue(screen.settleUntil { screen.has("설정의 환경 및 프로젝트 필터") || screen.has(SettingsScopeFilter.A11Y) })
            assertFalse(screen.has(SettingsScopeFilter.A11Y))
            screen.click("설정의 환경 및 프로젝트 필터")
            screen.settle()
            assertTrue("${screen.states()}", "하위 메뉴" in screen.states() && "Submenu" !in screen.states())
        } finally { screen.close() }
    }
}
