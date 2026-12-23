package si.goat.mobile.features.richcontent.livehtml

/** The largest text the host keeps for one artifact (goat2-contracts ARTIFACT_MAX_TEXT_BYTES), so every stored page has a preview. */
const val ARTIFACT_PREVIEW_MAX_BYTES: Int = 1024 * 1024

private val REFRESH_TAG = Regex("""<meta\b[^<>]*\bhttp-equiv\s*=\s*["']?\s*refresh\b[^<>]*>""", RegexOption.IGNORE_CASE)

/** Whether [html] is over the [maxBytes] of UTF-8 a surface shows. It is then not shown at all: a cut page has broken scripts. */
fun exceedsLiveVisualLimit(html: String, maxBytes: Int): Boolean = utf8ByteCountUpTo(html, maxBytes) > maxBytes

private const val DOCTYPE = "<!doctype"
private val PAGE_TAGS = listOf("<html", "<head", "<body")

/** Where the first tag of [html] starts, after white space, a byte order mark and comments. */
private fun firstTagIndex(html: String): Int {
    var at = 0
    while (at < html.length) {
        if (html[at].isWhitespace() || html[at] == '\uFEFF') {
            at += 1
        } else if (html.startsWith("<!--", at)) {
            val end = html.indexOf("-->", at + 4)
            if (end < 0) return html.length
            at = end + 3
        } else {
            return at
        }
    }
    return at
}

/** Whether [html] is a page of its own. Anything else is a fragment, which needs GOAT's styles around it. */
fun isHtmlPage(html: String): Boolean {
    val at = firstTagIndex(html)
    return hasHtmlDoctypeAt(html, at) || PAGE_TAGS.any { startsWithWord(html, it, at) }
}

private fun startsWithWord(html: String, word: String, at: Int): Boolean =
    html.startsWith(word, at, ignoreCase = true) && html.getOrNull(at + word.length)?.isLetterOrDigit() != true

private fun hasHtmlDoctypeAt(html: String, at: Int): Boolean {
    if (!html.startsWith(DOCTYPE, at, ignoreCase = true)) return false
    var name = at + DOCTYPE.length
    while (html.getOrNull(name)?.isWhitespace() == true) name += 1
    return startsWithWord(html, "html", name)
}

/**
 * The page an author wrote, with GOAT's content policy, network lockdown and bridge in front of its first byte. The host
 * does the same for the web's frame (goat2-host-assets artifact_render, with_bootstrap). None of GOAT's own styles are
 * added, so scrolling, sticky elements and load events work as in a browser. Two things are taken out: a refresh, which
 * would load an empty page here, and the address of a chart library that is built in.
 */
internal fun buildLiveVisualPage(html: String, bridgeSecret: String, chartRuntime: () -> String = { "" }): String {
    val usesCharts = needsChartRuntime(html)
    val author = (if (usesCharts) rewriteExternalChartScripts(html) else html).trimStart { it.isWhitespace() || it == '\uFEFF' }
    // Only the head is searched, so a page that writes about refresh tags keeps its text. A refresh elsewhere is refused by the surface.
    val bodyAt = author.indexOf("<body", ignoreCase = true).let { if (it < 0) author.length else it }
    val page = author.substring(0, bodyAt).replace(REFRESH_TAG, "") + author.substring(bodyAt)
    val library = if (usesCharts) chartRuntime() else ""
    return buildString(page.length + library.length + 8_192) {
        // The page's own doctype comes too late to count, so it is repeated here to keep the page out of quirks mode.
        if (hasHtmlDoctypeAt(html, firstTagIndex(html))) append("<!doctype html>")
        append("""<meta http-equiv="Content-Security-Policy" content="$LIVE_VISUAL_CSP">""")
        append("""<meta http-equiv="x-dns-prefetch-control" content="off">""")
        append("<script>").append(SANDBOX_EGRESS_LOCKDOWN_SNIPPET).append(pageRuntimeJs(serializeScriptValue(bridgeSecret))).append("</script>")
        if (library.isNotEmpty()) append("<script>").append(library).append("</script>")
        append(page)
    }
}

/**
 * Takes the bridge away from the page before any script of the page runs, then reports three things: the page can be
 * shown, something in it failed, or the person tapped a web link. Android checks the secret and the touch again.
 */
private fun pageRuntimeJs(encodedSecret: String): String = """(function(){"use strict";
var own=document.currentScript;if(own&&own.parentNode)own.parentNode.removeChild(own);
var secret=$encodedSecret,name="$LIVE_VISUAL_ANDROID_BRIDGE_NAME",bridge=window[name];
var postFn=bridge&&typeof bridge.postMessage==="function"?bridge.postMessage:null;
try{delete window[name];}catch(_e){}
try{Object.defineProperty(window,name,{value:undefined,writable:false,configurable:false});}catch(_e){}
var apply=Reflect.apply,create=Object.create,stringify=JSON.stringify,decode=decodeURIComponent,later=window.setTimeout;
var listen=EventTarget.prototype.addEventListener,attr=Element.prototype.getAttribute,closest=Element.prototype.closest;
var prevent=Event.prototype.preventDefault,byId=Document.prototype.getElementById,reveal=Element.prototype.scrollIntoView;
function send(type,key,value,kind,line){
  if(!postFn)return;
  var out=create(null);out.secret=secret;out.type=type;out[key]=value;
  if(kind!==undefined)out.kind=kind;
  if(typeof line==="number")out.line=line;
  try{apply(postFn,bridge,[stringify(out)]);}catch(_e){}
}
function fail(kind,message,line){
  var text=String(message||"Render error");
  if(text.indexOf("ResizeObserver loop")!==-1)return;
  send("goat/error","message",text.slice(0,500),kind,line);
}
apply(listen,window,["error",function(e){if(e&&(e.message||e.error))fail("runtime",e.message||e.error,e.lineno);}]);
apply(listen,window,["unhandledrejection",function(e){var r=e&&e.reason;fail("promise",r&&r.message?r.message:r||"Unhandled rejection");}]);
apply(listen,document,["securitypolicyviolation",function(e){
  if(/^script-src/.test(e.effectiveDirective)&&/^https?:/i.test(e.blockedURI))fail("script","External script blocked in offline mode: "+e.blockedURI);
}]);
apply(listen,document,["DOMContentLoaded",function(){send("goat/ready","height",0);}]);
function anchorTarget(id){
  var found=apply(byId,document,[id]);
  if(!found){try{found=apply(byId,document,[decode(id)]);}catch(_e){}}
  return found;
}
apply(listen,window,["click",function(e){
  if(e.defaultPrevented)return;
  var from=e.target&&e.target.nodeType===1?e.target:e.target&&e.target.parentElement;
  var link=from?apply(closest,from,["a[href],area[href]"]):null;
  if(!link)return;
  var href=String(apply(attr,link,["href"])||"").trim();
  if(href.charAt(0)==="#"){
    // The browser follows it, for routes and :target. Where the address does not move, at least scroll there.
    var before=location.href,id=href.slice(1);
    apply(later,window,[function(){
      if(e.defaultPrevented||location.href!==before)return;
      var to=id?anchorTarget(id):null;
      if(to)apply(reveal,to,[]);
      else if(id===""||id.toLowerCase()==="top")window.scrollTo(0,0);
    },0]);
    return;
  }
  apply(prevent,e,[]);
  if(e.isTrusted&&/^https?:\/\//i.test(href)){
    send("goat/open-link","href",href);
  }
}]);
})();"""
