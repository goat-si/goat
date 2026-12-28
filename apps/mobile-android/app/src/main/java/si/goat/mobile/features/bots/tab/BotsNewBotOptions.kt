package si.goat.mobile.features.bots.tab

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.result.PickVisualMediaRequest
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.selected
import kotlinx.coroutines.CancellationException
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.features.bots.BOT_NEUTRAL_COLOR
import si.goat.mobile.features.bots.BotFaceContractBridge
import si.goat.mobile.features.bots.BotPaletteColor
import si.goat.mobile.features.bots.BotRosterEntry
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.features.bots.BotCreationCapabilities
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.designsystem.components.GoatRosterTextInput
import si.goat.mobile.designsystem.components.GoatProfileColorSwatch
import si.goat.mobile.features.devtools.diff.ReviewCommentPasteLogic

/** RN MobileBotProfileSheet.tsx:359-381. */
@Composable
internal fun BotsAvatarTabs(caps: BotCreationCapabilities, activeTab: String, enabled: Boolean, select: (String) -> Unit) {
    if (!caps.generateAvatar && !caps.uploadAvatar) return
    Row {
        TextButton(onClick = { select("face") }, enabled = enabled, modifier = Modifier.semantics { this.selected = activeTab == "face" }) { Text(stringResource(R.string.bot_profile_face)) }
        if (caps.generateAvatar) TextButton(onClick = { select("ai") }, enabled = enabled, modifier = Modifier.semantics { this.selected = activeTab == "ai" }) { Text(stringResource(R.string.bot_profile_generate_ai)) }
        if (caps.uploadAvatar) TextButton(onClick = { select("upload") }, enabled = enabled, modifier = Modifier.semantics { this.selected = activeTab == "upload" }) { Text(stringResource(R.string.bot_profile_upload)) }
    }
}

/** RN MobileBotProfileSheet.tsx:430-550 and MobileNewBotModel.tsx. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun BotsNewBotOptions(service: GoatBotRosterClient, environment: String, busy: Boolean, tab: String, name: String,
    color: String?, image: String?, crop: String, onColor: (String?) -> Unit, onImage: (String?) -> Unit, onCrop: (String) -> Unit, onPending: (Boolean) -> Unit) {
    val caps = service.botCreationCapabilities(environment)
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    var error by remember(environment) { mutableStateOf<String?>(null) }
    LaunchedEffect(tab) { error = null }
    var pending by remember(environment) { mutableStateOf(false) }
    LaunchedEffect(pending) { onPending(pending) }
    var prompt by remember(environment) { mutableStateOf("") }
    var candidate by remember(environment) { mutableStateOf<String?>(null) }
    var styleIndex by remember(environment) { mutableIntStateOf(0) }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri ->
        if (uri != null && !pending && !busy) {
            pending = true
            scope.launch {
                error = null
                try {
                    val bytes = withContext(Dispatchers.IO) { context.contentResolver.openInputStream(uri)?.use { ReviewCommentPasteLogic.readBoundedBytes(it, LivePenHttp.MAX_AVATAR_BYTES + 1) } ?: throw IllegalStateException("Could not read the selected photo.") }
                    onImage(service.uploadBotAvatar(environment, bytes, context.contentResolver.getType(uri) ?: "image/jpeg"))
                } catch (e: CancellationException) { throw e }
                catch (e: Exception) { error = e.message ?: "Could not upload image." }
                catch (_: OutOfMemoryError) { error = "Could not upload image." }
                finally { pending = false }
            }
        }
    }
    if (image != null) {
        TextButton(onClick = { onImage(null) }, enabled = !busy && !pending) { Text(stringResource(R.string.bot_profile_use_face)) }
    }
    if (tab == "face" && caps.accent) {
        Text(stringResource(R.string.bot_profile_color))
        FlowRow {
            // A color picked on Web is saved by its name.
            val chosen = BotFaceContractBridge.isExplicitHexColor(color)
            GoatProfileColorSwatch(
                stringResource(R.string.bot_profile_neutral), Color(android.graphics.Color.parseColor(BOT_NEUTRAL_COLOR)),
                chosen == null || chosen.equals(BOT_NEUTRAL_COLOR, ignoreCase = true), !busy && !pending,
            ) { onColor(BOT_NEUTRAL_COLOR) }
            BotFaceContractBridge.palette.forEach { entry ->
                GoatProfileColorSwatch(entry.localLabel(), Color(android.graphics.Color.parseColor(entry.hex)), entry.hex == chosen, !busy && !pending) { onColor(entry.hex) }
            }
        }
    }
    if (tab == "ai" && caps.generateAvatar) {
        FlowRow { avatarStyles.forEachIndexed { index, style ->
            TextButton(onClick = { styleIndex = index }, enabled = !busy && !pending,
                modifier = Modifier.semantics { selected = styleIndex == index }) { Text(stringResource(style.first)) }
        } }
        GoatRosterTextInput(value = prompt, onValueChange = { prompt = it }, enabled = !busy && !pending,
            label = stringResource(R.string.bot_profile_describe), placeholder = stringResource(R.string.bot_profile_describe_hint))
        candidate?.let { preview ->
            BotRosterAvatar(BotRosterEntry("candidate", "", avatarImageUrl = preview, avatarCrop = crop), 96.dp, false, false, service, environment)
            Row {
                TextButton(onClick = { onImage(preview); candidate = null }, enabled = !busy && !pending) { Text(stringResource(R.string.bot_profile_apply)) }
                TextButton(onClick = { candidate = null }, enabled = !busy && !pending) { Text(stringResource(R.string.bot_profile_discard)) }
            }
        }
        TextButton(onClick = {
            if (!pending && !busy) {
                pending = true
                scope.launch {
                    error = null
                    try { candidate = service.generateBotAvatar(environment, "${prompt.trim().ifEmpty { "${name.trim().ifEmpty { "assistant" }} bot character" }}, ${avatarStyles[styleIndex].second}") }
                    catch (e: CancellationException) { throw e }
                    catch (e: Exception) { error = e.message ?: "Could not generate image." }
                    finally { pending = false }
                }
            }
        }, enabled = !busy && !pending) { Text(stringResource(if (pending) R.string.bot_profile_generating else if (candidate == null) R.string.bot_profile_generate else R.string.bot_profile_regenerate)) }
    }
    if (tab == "upload" && caps.uploadAvatar) {
        TextButton(onClick = { picker.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) }, enabled = !busy && !pending) { Text(stringResource(if (pending) R.string.bot_profile_uploading else R.string.bot_profile_choose_image)) }
        if (image != null) {
            Text(stringResource(R.string.bot_profile_frame))
            Row { listOf("circle" to R.string.bot_profile_circle, "rounded" to R.string.bot_profile_rounded, "square" to R.string.bot_profile_square).forEach { (value, label) ->
                TextButton(onClick = { onCrop(value) }, enabled = !busy && !pending,
                    modifier = Modifier.semantics { selected = crop == value }) { Text(stringResource(label)) }
            } }
        }
    }
    error?.let { Text(it) }
}

@Composable
internal fun BotsNewBotModels(service: GoatBotRosterClient, environment: String, mainName: String, model: String?, busy: Boolean, onModel: (String?) -> Unit) {
    if (service.botCreationCapabilities(environment).models) {
        Text(stringResource(R.string.bot_profile_model))
        TextButton(onClick = { onModel(null) }, enabled = !busy, modifier = Modifier.semantics { selected = model == null }) { Text(stringResource(R.string.bot_profile_inherit_model, mainName)) }
        service.botCreationModels(environment).forEach { item ->
            TextButton(onClick = { onModel(item.id) }, enabled = !busy, modifier = Modifier.semantics { selected = model == item.id }) { Text(item.label) }
        }
    }
}

/** The name of a palette color in the phone's language. A color this version does not know keeps the core's name. */
@Composable
private fun BotPaletteColor.localLabel(): String = when (id) {
    "zinc" -> stringResource(R.string.bot_profile_color_zinc)
    "slate" -> stringResource(R.string.bot_profile_color_slate)
    "stone" -> stringResource(R.string.bot_profile_color_stone)
    "clay" -> stringResource(R.string.bot_profile_color_clay)
    "ember" -> stringResource(R.string.bot_profile_color_ember)
    "wheat" -> stringResource(R.string.bot_profile_color_wheat)
    "moss" -> stringResource(R.string.bot_profile_color_moss)
    "glacier" -> stringResource(R.string.bot_profile_color_glacier)
    "goat" -> stringResource(R.string.bot_profile_color_goat)
    "dusk" -> stringResource(R.string.bot_profile_color_dusk)
    "heather" -> stringResource(R.string.bot_profile_color_heather)
    else -> label
}

private val avatarStyles = listOf(
    R.string.bot_profile_style_minimal to "minimal clean character mascot portrait, centered, plain neutral background, crisp vector lines, no text",
    R.string.bot_profile_style_soft to "soft matte 3D character avatar portrait, studio lighting, centered, subtle neutral backdrop, no text",
    R.string.bot_profile_style_pixel to "crisp 16-bit pixel art character avatar, centered square portrait, clean background, no text",
    R.string.bot_profile_style_ink to "minimal editorial ink line illustration avatar portrait, expressive face, clean background, no text",
    R.string.bot_profile_style_watercolor to "gentle watercolor character avatar portrait, clean edges, centered, light neutral background, no text",
)
