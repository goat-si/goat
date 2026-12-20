package si.goat.mobile.contactsheet

import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.material3.Text
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.tab.BotsRefreshNoticeText
import si.goat.mobile.features.bots.tab.BotsPairCard
import si.goat.mobile.features.bots.tab.localizedBotStatus
import si.goat.mobile.designsystem.theme.GoatNativeTheme

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "ko-w411dp-h891dp-xhdpi")
class BotsLocalizationTest {
    @Test fun refreshNoticeUsesKoreanSyncCopy() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        controller.get().setContent { GoatNativeTheme { BotsRefreshNoticeText(null) } }
        val ui = ComposeWindowDriver()
        ui.settle()
        ui.assertShows("봇과 최근 활동을 동기화하는 중입니다.")
        controller.pause().stop().destroy()
    }
    @Test fun pairingAndRosterStatusUseRnKoreanTranslations() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        controller.get().setContent { GoatNativeTheme {
            androidx.compose.foundation.layout.Column {
                BotsPairCard(onOpenPairing = {})
                Text(localizedBotStatus(BotRosterEntry("id", "Helper", waiting = true), "Mac", 0).subtitle)
            }
        } }
        val ui = ComposeWindowDriver()
        ui.settle()
        ui.assertShows("GOAT 기기를 연결해 보세요")
        ui.assertShows("확인 필요 · Mac")
        controller.pause().stop().destroy()
    }
}
