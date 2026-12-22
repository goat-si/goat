package si.goat.mobile.features.richcontent.mermaid

import android.content.Context
import androidx.compose.ui.graphics.Color
import java.security.SecureRandom
import java.util.Locale
import kotlin.math.roundToInt
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import si.goat.mobile.features.richcontent.genui.GenUiJsonValue
import si.goat.mobile.features.richcontent.genui.parseStrictGenUiJson

/** Bundled offline `pele 1.8.0` (MIT) UMD/global renderer asset path under `app/src/main/assets/`. */
const val MERMAID_PELE_ASSET_PATH: String = "pele-mermaid-1.8.0.js"

/** Zero-origin sandbox base URL matching `LiveVisualProtocol.kt`. */
const val MERMAID_PELE_BASE_URL: String = "about:blank"

/** Android `@JavascriptInterface` bridge name for the sandboxed Pele renderer. */
internal const val MERMAID_PELE_ANDROID_BRIDGE_NAME: String = "GoatMermaidPeleBridge"

/**
 * Strict zero-network Content Security Policy for offline Mermaid rendering:
 * - No network fetches (`default-src 'none'`, `connect-src 'none'`, `frame-src 'none'`).
 * - Inline script/style only for the locally bundled `pele-mermaid-1.8.0.js` bootstrap + `--pele-*` theme CSS.
 * - Zero workers, objects, base-uri hijacking, or form submissions.
 */
const val MERMAID_PELE_CSP: String =
    "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; " +
        "img-src data:; font-src data:; connect-src 'none'; " +
        "worker-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none';"

internal const val MERMAID_PELE_MIN_DIMENSION_PX: Float = 1f
internal const val MERMAID_PELE_MAX_DIMENSION_PX: Float = 20_000f
internal const val MERMAID_PELE_DEFAULT_INLINE_HEIGHT_DP: Float = 180f

private const val BRIDGE_SECRET_HEX_LENGTH: Int = 32
private const val MAX_BRIDGE_PAYLOAD_BYTES: Int = 16 * 1024
private const val MAX_ERROR_MESSAGE_LENGTH: Int = 500
private val BRIDGE_SECRET_RANDOM = SecureRandom()
private val CLOSING_SCRIPT_TAG_REGEX = Regex("""</script""", RegexOption.IGNORE_CASE)

/**
 * Exact 33-diagram detector table matching `pele 1.8.0` (`dist/detect.d.ts` / `pele.global.js`).
 * Order preserves `pele`'s detector precedence (`flowchart-elk` before `flowchart`, etc.).
 */
private val PELE_DIAGRAM_DETECTORS: List<Pair<MermaidDiagramType, Regex>> = listOf(
    MermaidDiagramType.FLOWCHART to Regex("""^\s*flowchart-elk\b"""),
    MermaidDiagramType.MINDMAP to Regex("""^\s*mindmap\b"""),
    MermaidDiagramType.ARCHITECTURE to Regex("""^\s*architecture\b"""),
    MermaidDiagramType.AGENTFLOW to Regex("""^\s*agentflow-beta\b"""),
    MermaidDiagramType.C4 to Regex("""^\s*(?:C4Context|C4Container|C4Component|C4Dynamic|C4Deployment)\b"""),
    MermaidDiagramType.KANBAN to Regex("""^\s*kanban\b"""),
    MermaidDiagramType.CLASS_DIAGRAM to Regex("""^\s*classDiagram\b"""),
    MermaidDiagramType.ER_DIAGRAM to Regex("""^\s*erDiagram\b"""),
    MermaidDiagramType.GANTT to Regex("""^\s*gantt\b"""),
    MermaidDiagramType.INFO to Regex("""^\s*info\b"""),
    MermaidDiagramType.PIE to Regex("""^\s*pie\b"""),
    MermaidDiagramType.REQUIREMENT to Regex("""^\s*requirement(?:Diagram)?\b"""),
    MermaidDiagramType.SEQUENCE to Regex("""^\s*sequenceDiagram\b"""),
    MermaidDiagramType.SWIMLANE to Regex("""^\s*swimlane-beta\b"""),
    MermaidDiagramType.FLOWCHART to Regex("""^\s*(?:graph|flowchart)(?:\b|-)"""),
    MermaidDiagramType.TIMELINE to Regex("""^\s*timeline\b"""),
    MermaidDiagramType.GIT_GRAPH to Regex("""^\s*gitGraph\b"""),
    MermaidDiagramType.STATE to Regex("""^\s*stateDiagram(?:-v2)?\b"""),
    MermaidDiagramType.JOURNEY to Regex("""^\s*journey\b"""),
    MermaidDiagramType.QUADRANT_CHART to Regex("""^\s*quadrantChart\b"""),
    MermaidDiagramType.SANKEY to Regex("""^\s*sankey(?:-beta)?\b"""),
    MermaidDiagramType.PACKET to Regex("""^\s*packet(?:-beta)?\b"""),
    MermaidDiagramType.XY_CHART to Regex("""^\s*xychart(?:-beta)?\b"""),
    MermaidDiagramType.BLOCK to Regex("""^\s*block(?:-beta)?\b"""),
    MermaidDiagramType.EVENT_MODELING to Regex("""^\s*eventmodeling\b"""),
    MermaidDiagramType.TREE_VIEW to Regex("""^\s*treeView-beta\b"""),
    MermaidDiagramType.RADAR to Regex("""^\s*radar-beta\b"""),
    MermaidDiagramType.ISHIKAWA to Regex("""^\s*ishikawa(?:-beta)?\b""", RegexOption.IGNORE_CASE),
    MermaidDiagramType.TREEMAP to Regex("""^\s*treemap(?:-beta)?\b"""),
    MermaidDiagramType.RAILROAD to Regex(
        """^\s*railroad(?:-(?:ebnf|abnf|peg))?-beta\b""",
        RegexOption.IGNORE_CASE,
    ),
    MermaidDiagramType.VENN to Regex("""^\s*venn-beta\b"""),
    MermaidDiagramType.WARDLEY to Regex("""^\s*wardley-beta\b""", RegexOption.IGNORE_CASE),
    MermaidDiagramType.CYNEFIN to Regex("""^\s*cynefin-beta(?:[\s:]|$)"""),
    MermaidDiagramType.USECASE to Regex("""^\s*usecase-beta(?:\s|$)"""),
)

internal fun detectPeleDiagramTypeFromFirstLine(firstLine: String): MermaidDiagramType {
    for ((diagramType, regex) in PELE_DIAGRAM_DETECTORS) {
        if (regex.containsMatchIn(firstLine)) {
            return diagramType
        }
    }
    return MermaidDiagramType.UNKNOWN
}

/** Authenticated bridge messages posted by the sandboxed Pele WebView bootstrap script. */
internal sealed interface MermaidPeleBridgeMessage {
    data class Ready(val width: Float, val height: Float) : MermaidPeleBridgeMessage
    data class Error(val message: String) : MermaidPeleBridgeMessage
}

/** Generates a per-WebView 128-bit lowercase hex secret (32 hex chars). */
internal fun generateMermaidBridgeSecret(): String {
    val bytes = ByteArray(16)
    BRIDGE_SECRET_RANDOM.nextBytes(bytes)
    val hex = StringBuilder(BRIDGE_SECRET_HEX_LENGTH)
    for (byte in bytes) {
        val unsigned = byte.toInt() and 0xFF
        hex.append("0123456789abcdef"[unsigned ushr 4])
        hex.append("0123456789abcdef"[unsigned and 0x0F])
    }
    return hex.toString()
}

/** Constant-time string equality check for bridge secret verification. */
internal fun timingSafeEqualSecret(left: String, right: String): Boolean {
    if (left.length != right.length) return false
    var diff = 0
    for (i in left.indices) {
        diff = diff or (left[i].code xor right[i].code)
    }
    return diff == 0
}

/**
 * Encodes [value] as an inline-`<script>`-safe JSON string literal. Escapes `<`, `>`, `&`,
 * U+2028, U+2029, quotes, backslashes, and control characters so arbitrary Mermaid source text
 * (including `</script><img src=x onerror=alert(1)>`) can never break out of `<script>`.
 */
internal fun encodeScriptSafeJsonString(value: String): String {
    val sb = StringBuilder(value.length + 16)
    sb.append('"')
    for (ch in value) {
        when (ch) {
            '"' -> sb.append("\\\"")
            '\\' -> sb.append("\\\\")
            '\b' -> sb.append("\\b")
            '\u000C' -> sb.append("\\f")
            '\n' -> sb.append("\\n")
            '\r' -> sb.append("\\r")
            '\t' -> sb.append("\\t")
            '<' -> sb.append("\\u003c")
            '>' -> sb.append("\\u003e")
            '&' -> sb.append("\\u0026")
            '\u2028' -> sb.append("\\u2028")
            '\u2029' -> sb.append("\\u2029")
            else -> {
                val code = ch.code
                if (code < 0x20) {
                    sb.append("\\u")
                    sb.append(code.toString(16).padStart(4, '0'))
                } else {
                    sb.append(ch)
                }
            }
        }
    }
    sb.append('"')
    return sb.toString()
}

private fun encodeScriptSafeStringMap(entries: Map<String, String>): String {
    val sb = StringBuilder()
    sb.append('{')
    var first = true
    for ((k, v) in entries) {
        if (!first) sb.append(',')
        first = false
        sb.append(encodeScriptSafeJsonString(k))
        sb.append(':')
        sb.append(encodeScriptSafeJsonString(v))
    }
    sb.append('}')
    return sb.toString()
}

/** Formats a Compose [Color] as a locale-independent CSS color (`#rrggbb` or `rgba(...)`). */
internal fun formatCssColor(color: Color): String {
    val r = (color.red * 255f).roundToInt().coerceIn(0, 255)
    val g = (color.green * 255f).roundToInt().coerceIn(0, 255)
    val b = (color.blue * 255f).roundToInt().coerceIn(0, 255)
    val a = color.alpha.coerceIn(0f, 1f)
    if (a >= 0.999f) {
        return String.format(Locale.US, "#%02x%02x%02x", r, g, b)
    }
    val formattedAlpha = String.format(Locale.US, "%.4f", a).trimEnd('0').trimEnd('.')
    return String.format(Locale.US, "rgba(%d, %d, %d, %s)", r, g, b, formattedAlpha)
}

/**
 * Exact RN `--pele-*` CSS variables mapped from [MermaidThemePalette]
 * (`apps/mobile/src/native/MermaidCodeBlock.tsx:67-77`).
 */
internal fun buildPeleCssVariables(theme: MermaidThemePalette): Map<String, String> = linkedMapOf(
    "--pele-bg" to formatCssColor(theme.background),
    "--pele-fg" to formatCssColor(theme.foreground),
    "--pele-muted" to formatCssColor(theme.muted),
    "--pele-line" to formatCssColor(theme.line),
    "--pele-surface" to formatCssColor(theme.surface),
    "--pele-surface-alt" to formatCssColor(theme.surfaceAlt),
    "--pele-border" to formatCssColor(theme.border),
    "--pele-accent" to formatCssColor(theme.accent),
    "--pele-font" to "sans-serif",
    "--pele-font-mono" to "monospace",
)

internal fun sanitizeInlineScriptBody(script: String): String =
    CLOSING_SCRIPT_TAG_REGEX.replace(script, "<\\/script")

/**
 * Builds an offline, CSP-hardened HTML document that executes bundled `pele 1.8.0` synchronously
 * inside a zero-network sandbox (`about:blank`) and mounts the sanitized SVG with RN's exact
 * `--pele-*` Light/Dark CSS custom properties.
 */
internal fun buildMermaidPeleHtmlDocument(
    mermaidSource: String,
    peleScript: String,
    theme: MermaidThemePalette,
    isDark: Boolean,
    bridgeSecret: String,
    fullscreen: Boolean = false,
): String {
    val cssVars = buildPeleCssVariables(theme)
    val rootVarCss = buildString {
        append(":root{color-scheme:")
        append(if (isDark) "dark" else "light")
        append(';')
        for ((name, value) in cssVars) {
            append(name).append(':').append(value).append(';')
        }
        append('}')
    }
    val viewportMeta = if (fullscreen) {
        "width=device-width,initial-scale=1,minimum-scale=0.5,maximum-scale=5,user-scalable=yes"
    } else {
        "width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no"
    }
    val bodyCss = if (fullscreen) {
        "html,body{margin:0;padding:0;min-height:100%;width:100%;background:var(--pele-bg);color:var(--pele-fg);font-family:var(--pele-font);}" +
            "#mermaid-root{box-sizing:border-box;width:100%;min-height:100vh;padding:16px;display:flex;justify-content:center;align-items:center;}" +
            "#mermaid-root>svg{display:block;width:100%;height:auto;max-width:100%;}"
    } else {
        "html,body{margin:0;padding:0;overflow:hidden;width:100%;background:var(--pele-bg);color:var(--pele-fg);font-family:var(--pele-font);}" +
            "#mermaid-root{width:100%;display:flex;justify-content:center;align-items:center;}" +
            "#mermaid-root>svg{display:block;width:100%;height:auto;}"
    }

    val safePeleScript = sanitizeInlineScriptBody(peleScript)
    val encodedSource = encodeScriptSafeJsonString(mermaidSource)
    val encodedSecret = encodeScriptSafeJsonString(bridgeSecret)
    val bridgeName = MERMAID_PELE_ANDROID_BRIDGE_NAME

    val bootstrapJs = """
(function(){
  var SECRET=$encodedSecret;
  var INITIAL_SOURCE=$encodedSource;
  var BLOCKED_TAGS={"script":1,"foreignobject":1,"iframe":1,"object":1,"embed":1,"link":1,"meta":1,"base":1};
  function notify(payload){
    try{
      var bridge=window.$bridgeName;
      if(bridge&&typeof bridge.postMessage==="function"){
        payload.secret=SECRET;
        bridge.postMessage(JSON.stringify(payload));
      }
    }catch(_){}
  }
  function isUnsafeHref(val){
    var norm=String(val||"").replace(/[\u0000-\u0020]+/g,"").toLowerCase();
    return norm.indexOf("javascript:")===0||norm.indexOf("vbscript:")===0||norm.indexOf("http:")===0||norm.indexOf("https:")===0||norm.indexOf("//")===0;
  }
  function sanitizeNode(el){
    if(!el||el.nodeType!==1)return;
    var attrs=el.attributes;
    if(attrs){
      for(var i=attrs.length-1;i>=0;i--){
        var attr=attrs[i];
        var name=attr.name.toLowerCase();
        if(name.indexOf("on")===0){el.removeAttribute(attr.name);continue;}
        if((name==="href"||name==="xlink:href"||name==="src")&&isUnsafeHref(attr.value)){
          el.removeAttribute(attr.name);
        }
      }
    }
    var children=el.childNodes;
    for(var j=children.length-1;j>=0;j--){
      var child=children[j];
      if(child.nodeType===1){
        var tag=(child.localName||child.tagName||"").toLowerCase();
        if(BLOCKED_TAGS[tag]){el.removeChild(child);}else{sanitizeNode(child);}
      }
    }
  }
  window.__goatMermaidApplyTheme=function(vars,isDark){
    try{
      var root=document.documentElement;
      root.style.colorScheme=isDark?"dark":"light";
      for(var key in vars){
        if(Object.prototype.hasOwnProperty.call(vars,key)&&key.indexOf("--pele-")===0){
          root.style.setProperty(key,vars[key]);
        }
      }
      if(vars["--pele-bg"])document.body.style.background=vars["--pele-bg"];
      if(vars["--pele-fg"])document.body.style.color=vars["--pele-fg"];
    }catch(_){}
  };
  window.__goatMermaidRender=function(source){
    var root=document.getElementById("mermaid-root");
    if(!root)return;
    if(typeof pele!=="object"||typeof pele.render!=="function"){
      notify({type:"mermaid/error",message:"The offline diagram renderer failed to initialize."});
      return;
    }
    try{
      var res=pele.render(String(source||""),{links:false,images:false,autoDirection:false});
      if(!res||typeof res.svg!=="string"||!res.svg){
        notify({type:"mermaid/error",message:"Diagram renderer returned empty SVG."});
        return;
      }
      var parser=new DOMParser();
      var doc=parser.parseFromString(res.svg,"image/svg+xml");
      var svgEl=doc&&doc.documentElement;
      var rootTag=svgEl?(svgEl.localName||svgEl.tagName||"").toLowerCase():"";
      if(!svgEl||rootTag!=="svg"||doc.getElementsByTagName("parsererror").length>0){
        notify({type:"mermaid/error",message:"Rendered SVG markup could not be parsed."});
        return;
      }
      sanitizeNode(svgEl);
      var imported=document.importNode(svgEl,true);
      imported.style.display="block";
      imported.style.width="100%";
      imported.style.height="auto";
      while(root.firstChild)root.removeChild(root.firstChild);
      root.appendChild(imported);
      var w=Number(res.width);
      var h=Number(res.height);
      if(!(w>0)||!isFinite(w)||!(h>0)||!isFinite(h)){
        var rect=imported.getBoundingClientRect();
        w=rect.width||320;
        h=rect.height||180;
      }
      notify({type:"mermaid/ready",width:w,height:h});
    }catch(err){
      while(root.firstChild)root.removeChild(root.firstChild);
      var msg=(err&&err.message)?String(err.message):String(err||"The diagram could not be rendered.");
      notify({type:"mermaid/error",message:msg});
    }
  };
  window.onerror=function(message){
    notify({type:"mermaid/error",message:String(message||"Unexpected diagram render error.")});
    return true;
  };
  window.__goatMermaidRender(INITIAL_SOURCE);
})();
    """.trim()

    return "<!doctype html>" +
        "<html><head>" +
        """<meta charset="utf-8">""" +
        """<meta name="viewport" content="$viewportMeta">""" +
        """<meta http-equiv="x-dns-prefetch-control" content="off">""" +
        """<meta http-equiv="Content-Security-Policy" content="$MERMAID_PELE_CSP">""" +
        """<style id="goat-pele-theme">$rootVarCss$bodyCss</style>""" +
        "</head>" +
        """<body><div id="mermaid-root"></div>""" +
        "<script>$safePeleScript</script>" +
        "<script>$bootstrapJs</script>" +
        "</body></html>"
}

/** Builds a lightweight JS call updating `--pele-*` theme variables in-place without reloading. */
internal fun buildMermaidPeleThemeScript(
    theme: MermaidThemePalette,
    isDark: Boolean,
): String {
    val encodedVars = encodeScriptSafeStringMap(buildPeleCssVariables(theme))
    val darkLiteral = if (isDark) "true" else "false"
    return "(function(){if(typeof window.__goatMermaidApplyTheme===\"function\"){" +
        "window.__goatMermaidApplyTheme($encodedVars,$darkLiteral);}})();true;"
}

/** Builds a lightweight JS call re-rendering [mermaidSource] in-place without reloading `pele`. */
internal fun buildMermaidPeleRenderScript(mermaidSource: String): String {
    val encodedSource = encodeScriptSafeJsonString(mermaidSource)
    return "(function(){if(typeof window.__goatMermaidRender===\"function\"){" +
        "window.__goatMermaidRender($encodedSource);}})();true;"
}

/**
 * Validates the 128-bit [expectedSecret] and parses canonical `mermaid/ready` or `mermaid/error`
 * messages using the shared iterative [parseStrictGenUiJson] parser (zero reflection).
 */
internal fun parseMermaidPeleBridgeMessage(
    raw: String,
    expectedSecret: String,
): MermaidPeleBridgeMessage? {
    if (expectedSecret.length != BRIDGE_SECRET_HEX_LENGTH) return null
    val root = runCatching {
        parseStrictGenUiJson(raw, maxBytes = MAX_BRIDGE_PAYLOAD_BYTES, maxDepth = 8)
    }.getOrNull() as? GenUiJsonValue.Obj ?: return null
    val secret = (root.entries["secret"] as? GenUiJsonValue.Str)?.value ?: return null
    if (!timingSafeEqualSecret(secret, expectedSecret)) return null

    return when ((root.entries["type"] as? GenUiJsonValue.Str)?.value) {
        "mermaid/ready" -> {
            val width = (root.entries["width"] as? GenUiJsonValue.Num)?.value?.toFloat()
                ?.takeIf { it.isFinite() && it > 0f } ?: return null
            val height = (root.entries["height"] as? GenUiJsonValue.Num)?.value?.toFloat()
                ?.takeIf { it.isFinite() && it > 0f } ?: return null
            MermaidPeleBridgeMessage.Ready(
                width = width.coerceIn(MERMAID_PELE_MIN_DIMENSION_PX, MERMAID_PELE_MAX_DIMENSION_PX),
                height = height.coerceIn(MERMAID_PELE_MIN_DIMENSION_PX, MERMAID_PELE_MAX_DIMENSION_PX),
            )
        }

        "mermaid/error" -> {
            val message = (root.entries["message"] as? GenUiJsonValue.Str)?.value
                ?.trim()
                ?.takeIf { it.isNotEmpty() }
                ?.take(MAX_ERROR_MESSAGE_LENGTH)
                ?: return null
            MermaidPeleBridgeMessage.Error(message = message)
        }

        else -> null
    }
}

/** Thread-safe lazy loader caching `assets/pele-mermaid-1.8.0.js` off the main thread. */
internal object MermaidPeleAssetLoader {
    @Volatile
    private var cachedScript: String? = null

    fun loadSync(context: Context): String? {
        cachedScript?.let { return it }
        val loaded = runCatching {
            context.applicationContext.assets.open(MERMAID_PELE_ASSET_PATH)
                .bufferedReader(Charsets.UTF_8)
                .use { it.readText() }
        }.getOrNull()?.takeIf { it.isNotEmpty() }
        if (loaded != null) {
            cachedScript = loaded
        }
        return loaded
    }

    suspend fun loadAsync(
        context: Context,
        dispatcher: CoroutineDispatcher = Dispatchers.IO,
    ): String? {
        cachedScript?.let { return it }
        return withContext(dispatcher) { loadSync(context) }
    }

    internal fun clearCacheForTest() {
        cachedScript = null
    }
}
