package si.goat.mobile

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.isActive
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import androidx.lifecycle.viewModelScope
import org.junit.After
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.bots.chat.GoatBotViewModelHolder
import si.goat.mobile.features.settings.SettingsSuiteViewModelHolder

/** Settings and GOAT Bot view models are replaced when the client changes. */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave12F2SettingsNavigationTest {
    private val dispatcher = StandardTestDispatcher()

    @Before fun setUp() { Dispatchers.setMain(dispatcher) }

    @After fun tearDown() { Dispatchers.resetMain() }

    @Test
    fun settingsViewModelIsSharedPerClientAndReplacedWithTheClient() {
        val holder = SettingsSuiteViewModelHolder()
        val first = PreviewGoatCoreClient()
        val model = holder.forClient(first)
        assertSame(model, holder.forClient(first))
        val next = holder.forClient(PreviewGoatCoreClient())
        assertNotSame(model, next)
        assertFalse("the old client's model is cleared", model.viewModelScope.isActive)
        assertTrue(next.viewModelScope.isActive)
    }

    @Test
    fun goatBotViewModelsAreKeptPerBot() {
        val holder = GoatBotViewModelHolder()
        val client = PreviewGoatCoreClient()
        val goat = holder.forBot(client, null, null)
        assertSame(goat, holder.forBot(client, null, null))
        val member = holder.forBot(client, "bot-docs", "env-1")
        assertNotSame(goat, member)
        holder.forBot(PreviewGoatCoreClient(), null, null)
        assertFalse(goat.viewModelScope.isActive)
        assertFalse(member.viewModelScope.isActive)
    }
}

