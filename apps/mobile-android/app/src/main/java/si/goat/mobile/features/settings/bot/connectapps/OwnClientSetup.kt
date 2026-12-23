package si.goat.mobile.features.settings.bot.connectapps

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.components.GoatTextField
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType

private const val GOOGLE_CLOUD_URL = "https://console.cloud.google.com/apis/credentials"
private const val GOOGLE_CLIENT_ENDING = ".apps.googleusercontent.com"

/** True for text that can be a Google client ID. A project number or an email pasted by mistake is caught before it is saved. */
internal fun looksLikeGoogleClientId(text: String): Boolean = text.trim().let { it.endsWith(GOOGLE_CLIENT_ENDING) && it.length > GOOGLE_CLIENT_ENDING.length && it.none(Char::isWhitespace) }

/**
 * The person's own sign-in client. Google needs one until GOAT's own client is verified: [ConnectApp.signInMode] then turns to one
 * tap and this page is no longer opened for Google. Every word is a string resource, so the wording can change without code.
 */
@Composable
internal fun OwnClientSetup(app: ConnectApp, computer: String, busy: Boolean, controller: ConnectAppsController, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    val uri = LocalUriHandler.current
    val google = app.signInMode == ConnectSignInMode.GUIDED_CLIENT
    var clientId by remember(app.id) { mutableStateOf("") }
    var secret by remember(app.id) { mutableStateOf("") }
    val wrong = google && clientId.isNotBlank() && !looksLikeGoogleClientId(clientId)
    Column(
        modifier.fillMaxWidth().verticalScroll(rememberScrollState()).imePadding().navigationBarsPadding().padding(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        PageTitle(stringResource(if (google) R.string.connect_apps_setup_google_title else R.string.connect_apps_own_client))
        Text(
            if (google) stringResource(R.string.connect_apps_setup_google_body) else stringResource(R.string.connect_apps_setup_other_body, app.name),
            style = GoatType.Body, color = colors.foregroundMuted,
        )
        if (google) {
            PageCard {
                Steps(
                    stringResource(R.string.connect_apps_setup_step_project),
                    stringResource(R.string.connect_apps_setup_step_api, app.name),
                    stringResource(R.string.connect_apps_setup_step_client),
                    stringResource(R.string.connect_apps_setup_step_copy),
                )
                GoatSecondaryButton(stringResource(R.string.connect_apps_setup_open_google), onClick = { runCatching { uri.openUri(GOOGLE_CLOUD_URL) } }, fullWidth = true)
            }
        }
        PageCard {
            GoatTextField(
                clientId, { clientId = it }, stringResource(R.string.connect_apps_setup_client_id), enabled = !busy,
                errorMessage = if (wrong) stringResource(R.string.connect_apps_setup_client_id_error) else null,
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, autoCorrectEnabled = false),
            )
            GoatTextField(secret, { secret = it }, stringResource(R.string.connect_apps_setup_client_secret), enabled = !busy, secure = true)
            Text(stringResource(R.string.connect_apps_setup_stored, computer), style = GoatType.Caption, color = colors.foregroundMuted)
            GoatPrimaryButton(
                stringResource(R.string.connect_apps_setup_save), enabled = !busy && clientId.isNotBlank() && !wrong, fullWidth = true,
                onClick = {
                    val typed = secret
                    secret = ""
                    controller.saveClientAndSignIn(app, clientId, typed)
                },
            )
            // The computer never says whether a client is saved, so the way on is always here.
            GoatSecondaryButton(stringResource(R.string.connect_apps_setup_saved), enabled = !busy, fullWidth = true, onClick = { controller.startSignIn(app) })
        }
    }
}
