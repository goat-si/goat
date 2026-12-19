package si.goat.mobile.features.richcontent.markdown

import android.content.res.Resources
import androidx.annotation.StringRes
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.BarChart
import androidx.compose.material.icons.rounded.ChatBubbleOutline
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.Language
import androidx.compose.material.icons.rounded.Layers
import androidx.compose.material.icons.rounded.PhotoCamera
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Supported artifact template kinds matching RN `CODEX_ARTIFACT_TEMPLATE_KINDS`
 * (`packages/goat2-client/src/shared/codexArtifactTemplates.ts`).
 */
enum class CodexArtifactTemplateKind(
    val wireName: String,
    @StringRes val presentationLabelRes: Int,
    @StringRes val usePromptRes: Int,
) {
    DOCUMENT("document", R.string.rich_template_kind_document, R.string.rich_template_prompt_document),
    PRESENTATION("presentation", R.string.rich_template_kind_presentation, R.string.rich_template_prompt_presentation),
    SPREADSHEET("spreadsheet", R.string.rich_template_kind_spreadsheet, R.string.rich_template_prompt_spreadsheet),
    SITE("site", R.string.rich_template_kind_site, R.string.rich_template_prompt_site),
    GOOGLE_DOCS("google-docs", R.string.rich_template_kind_google_docs, R.string.rich_template_prompt_google_docs),
    GOOGLE_SLIDES("google-slides", R.string.rich_template_kind_google_slides, R.string.rich_template_prompt_google_slides),
    GOOGLE_SHEETS("google-sheets", R.string.rich_template_kind_google_sheets, R.string.rich_template_prompt_google_sheets),
    IMAGE("image", R.string.rich_template_kind_image, R.string.rich_template_prompt_image),
    EMAIL("email", R.string.rich_template_kind_email, R.string.rich_template_prompt_email),
    SLACK("slack", R.string.rich_template_kind_slack, R.string.rich_template_prompt_slack);

    companion object {
        fun fromWireName(value: String?): CodexArtifactTemplateKind? =
            entries.firstOrNull { it.wireName == value }
    }
}

enum class CodexArtifactTemplateGalleryKind(val wireName: String) {
    IMAGEGEN("imagegen"),
    PRODUCT_DESIGN("product-design");

    companion object {
        fun fromWireName(value: String?): CodexArtifactTemplateGalleryKind? =
            entries.firstOrNull { it.wireName == value }
    }
}

/** Validated `::artifact-template{...}` directive payload. */
data class CodexArtifactTemplate(
    val artifactKind: CodexArtifactTemplateKind,
    val displayName: String,
    val skillDirectory: String,
    val skillName: String,
    val galleryKind: CodexArtifactTemplateGalleryKind? = null,
)

/** Segment returned by [splitCodexArtifactTemplateMarkdown]. */
sealed interface CodexArtifactTemplateSegment {
    val sourceOffset: Int

    data class Markdown(val markdown: String, override val sourceOffset: Int) : CodexArtifactTemplateSegment

    data class ArtifactTemplate(
        val template: CodexArtifactTemplate,
        override val sourceOffset: Int,
    ) : CodexArtifactTemplateSegment
}

private val WINDOWS_DRIVE_PATH = Regex("""^[A-Za-z]:[\\/]""")
private val WINDOWS_UNC_PATH = Regex("""^(?:\\\\[^\\]+\\[^\\]+|//[^/]+/[^/]+)""")
private val LEAF_DIRECTIVE_LINE = Regex("""^ {0,3}::artifact-template(?:\[[^\]]*])?\{([^}]*)\}[ \t]*$""")
private val DIRECTIVE_ATTR = Regex("""([A-Za-z_][A-Za-z0-9_-]*)(?:\s*=\s*(?:"((?:[^"\\]|\\.)*)"|'((?:[^'\\]|\\.)*)'|([^\s}]+)))?""")
private val TEMPLATE_FENCE_OPEN = Regex("""^ {0,3}(`{3,}|~{3,})([^\r\n]*)$""")

fun codexArtifactTemplatePresentationLabel(
    kind: CodexArtifactTemplateKind,
    resources: Resources,
): String = resources.getString(kind.presentationLabelRes)

fun codexArtifactTemplateUsePrompt(
    template: CodexArtifactTemplate,
    resources: Resources,
): String = resources.getString(template.artifactKind.usePromptRes, "$${template.skillName}")

private fun isAbsoluteSkillDirectory(value: String): Boolean =
    (value.startsWith("/") && !value.startsWith("//")) ||
        WINDOWS_DRIVE_PATH.containsMatchIn(value) ||
        WINDOWS_UNC_PATH.containsMatchIn(value)

/**
 * Validates `::artifact-template{...}` directive attributes using the exact RN rules
 * (`resolveCodexArtifactTemplate`, `codexArtifactTemplates.ts:53-81`).
 */
fun resolveCodexArtifactTemplate(attributes: Map<String, String?>?): CodexArtifactTemplate? {
    if (attributes == null) return null
    val kind = CodexArtifactTemplateKind.fromWireName(attributes["artifact_kind"]) ?: return null
    val displayName = attributes["display_name"]?.trim()?.takeIf { it.isNotEmpty() } ?: return null
    val skillDirectory = attributes["skill_directory"] ?: return null
    if (!isAbsoluteSkillDirectory(skillDirectory)) return null
    val skillName = attributes["skill_name"] ?: return null
    if (!skillName.startsWith("artifact-template-")) return null
    val rawGallery = attributes["gallery_kind"]
    val galleryKind = if (rawGallery != null) {
        CodexArtifactTemplateGalleryKind.fromWireName(rawGallery) ?: return null
    } else {
        null
    }
    return CodexArtifactTemplate(
        artifactKind = kind,
        displayName = displayName,
        skillDirectory = skillDirectory,
        skillName = skillName,
        galleryKind = galleryKind,
    )
}

internal fun parseArtifactTemplateDirectiveLine(line: String): CodexArtifactTemplate? {
    val match = LEAF_DIRECTIVE_LINE.matchEntire(line) ?: return null
    val attrBody = match.groupValues[1]
    val attrs = mutableMapOf<String, String?>()
    for (attr in DIRECTIVE_ATTR.findAll(attrBody)) {
        val key = attr.groupValues[1]
        val rawValue = when {
            attr.groups[2] != null -> unescapeDirectiveValue(attr.groupValues[2])
            attr.groups[3] != null -> unescapeDirectiveValue(attr.groupValues[3])
            attr.groups[4] != null -> attr.groupValues[4]
            else -> null
        }
        attrs[key] = rawValue
    }
    return resolveCodexArtifactTemplate(attrs)
}

private fun unescapeDirectiveValue(raw: String): String {
    if (!raw.contains('\\') && !raw.contains('&')) return raw
    val unescaped = StringBuilder(raw.length)
    var i = 0
    while (i < raw.length) {
        if (raw[i] == '\\' && i + 1 < raw.length) {
            unescaped.append(raw[i + 1])
            i += 2
        } else {
            unescaped.append(raw[i])
            i++
        }
    }
    return decodeHtmlEntities(unescaped.toString())
}

/**
 * Splits valid top-level `::artifact-template{...}` leaf directives out of Markdown while keeping
 * directives inside fenced code blocks and malformed directives as plain Markdown.
 * Ported from RN `splitCodexArtifactTemplateMarkdown` (`packages/shared/src/codexMarkdownDirectives.ts:366-403`).
 */
fun splitCodexArtifactTemplateMarkdown(markdown: String): List<CodexArtifactTemplateSegment> {
    if (!markdown.contains("::artifact-template")) {
        return listOf(CodexArtifactTemplateSegment.Markdown(markdown, 0))
    }

    val segments = mutableListOf<CodexArtifactTemplateSegment>()
    var activeFenceChar: Char? = null
    var activeFenceLen = 0
    var cursor = 0
    var offset = 0
    val rawLines = markdown.split('\n')

    for (rawLine in rawLines) {
        val line = rawLine.removeSuffix("\r")
        val lineStart = offset
        val lineEnd = offset + rawLine.length
        offset += rawLine.length + 1

        if (activeFenceChar != null) {
            if (isClosingFence(line, activeFenceChar, activeFenceLen)) {
                activeFenceChar = null
                activeFenceLen = 0
            }
            continue
        }

        val fence = TEMPLATE_FENCE_OPEN.matchEntire(line)
        if (fence != null) {
            val marker = fence.groupValues[1]
            val rest = fence.groupValues[2]
            if (!(marker[0] == '`' && rest.contains('`'))) {
                activeFenceChar = marker[0]
                activeFenceLen = marker.length
                continue
            }
        }

        val template = parseArtifactTemplateDirectiveLine(line) ?: continue
        if (lineStart > cursor) {
            segments += CodexArtifactTemplateSegment.Markdown(
                markdown = markdown.substring(cursor, lineStart),
                sourceOffset = cursor,
            )
        }
        segments += CodexArtifactTemplateSegment.ArtifactTemplate(
            template = template,
            sourceOffset = lineStart,
        )
        cursor = lineEnd
    }

    if (segments.isEmpty()) {
        return listOf(CodexArtifactTemplateSegment.Markdown(markdown, 0))
    }
    if (cursor < markdown.length) {
        segments += CodexArtifactTemplateSegment.Markdown(
            markdown = markdown.substring(cursor),
            sourceOffset = cursor,
        )
    }
    return segments
}

private fun artifactTemplateIcon(kind: CodexArtifactTemplateKind): ImageVector = when (kind) {
    CodexArtifactTemplateKind.DOCUMENT,
    CodexArtifactTemplateKind.GOOGLE_DOCS,
    -> Icons.Rounded.Description
    CodexArtifactTemplateKind.PRESENTATION,
    CodexArtifactTemplateKind.SPREADSHEET,
    CodexArtifactTemplateKind.GOOGLE_SLIDES,
    CodexArtifactTemplateKind.GOOGLE_SHEETS,
    -> Icons.Rounded.BarChart
    CodexArtifactTemplateKind.SITE -> Icons.Rounded.Language
    CodexArtifactTemplateKind.IMAGE -> Icons.Rounded.PhotoCamera
    CodexArtifactTemplateKind.EMAIL,
    CodexArtifactTemplateKind.SLACK,
    -> Icons.Rounded.ChatBubbleOutline
}

/**
 * Renders a `::artifact-template` card matching RN `ArtifactTemplateCard`
 * (`AssistantMarkdownBlocks.tsx:71-117`). When [onUse] is null, the "Use template" button is hidden.
 */
@Composable
fun ArtifactTemplateCard(
    template: CodexArtifactTemplate,
    modifier: Modifier = Modifier,
    onUse: ((CodexArtifactTemplate) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    Surface(
        modifier = modifier.fillMaxWidth().padding(vertical = 4.dp),
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Box(modifier = Modifier.size(40.dp)) {
                Box(
                    modifier = Modifier
                        .size(40.dp)
                        .clip(RoundedCornerShape(12.dp))
                        .background(colors.groupedCard)
                        .border(GoatTokens.BorderWidth, colors.border, RoundedCornerShape(12.dp)),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = artifactTemplateIcon(template.artifactKind),
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(20.dp),
                    )
                }
                Box(
                    modifier = Modifier
                        .align(Alignment.BottomEnd)
                        .offset(x = 4.dp, y = 4.dp)
                        .size(16.dp)
                        .clip(CircleShape)
                        .background(colors.primary),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = Icons.Rounded.Layers,
                        contentDescription = null,
                        tint = colors.onPrimary,
                        modifier = Modifier.size(10.dp),
                    )
                }
            }

            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = template.displayName,
                    style = MaterialTheme.typography.titleSmall.copy(
                        fontWeight = FontWeight.Bold,
                        color = colors.foreground,
                    ),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = stringResource(template.artifactKind.presentationLabelRes),
                    style = MaterialTheme.typography.bodySmall.copy(color = colors.foregroundMuted),
                )
            }

            if (onUse != null) {
                val useA11yLabel = stringResource(R.string.rich_template_use_a11y, template.displayName)
                Box(
                    modifier = Modifier
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .clip(RoundedCornerShape(10.dp))
                        .background(colors.secondarySurface)
                        .border(GoatTokens.BorderWidth, colors.border, RoundedCornerShape(10.dp))
                        .clickable(
                            role = Role.Button,
                            onClickLabel = useA11yLabel,
                            onClick = { onUse(template) },
                        )
                        .semantics {
                            role = Role.Button
                            contentDescription = useA11yLabel
                        }
                        .padding(horizontal = 14.dp, vertical = 10.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = stringResource(R.string.rich_template_use),
                        style = MaterialTheme.typography.labelLarge.copy(
                            color = colors.onSecondarySurface,
                            fontWeight = FontWeight.Medium,
                        ),
                    )
                }
            }
        }
    }
}
