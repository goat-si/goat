package si.goat.mobile.features.settings.about

import android.annotation.SuppressLint
import android.graphics.Bitmap
import android.graphics.Color as AndroidColor
import android.webkit.CookieManager
import android.webkit.WebChromeClient
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.outlined.Language
import androidx.compose.material.icons.outlined.WarningAmber
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.designsystem.components.leaveAfterRendererLoss
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.features.settings.localizedSettingsText

/**
 * Full-screen modal displaying GOAT legal documents in an incognito-like [WebView]
 * (RN features/settings/SettingsLegalRouteScreen.tsx:7,
 * components/SettingsLegalDocumentRouteScreen.tsx:29-176).
 */
@Composable
fun SettingsLegalScreen(
    actions: SettingsActions,
    modifier: Modifier = Modifier,
    documentName: String = SettingsLegalCopy.DOCUMENT_NAME,
    documentUrl: String = LegalDocumentUrl.LEGAL_URL,
) {
    var uiState by remember(documentName, documentUrl) {
        mutableStateOf(
            SettingsLegalUiState(
                documentName = documentName,
                documentUrl = documentUrl,
                externalUrl = documentUrl,
            ),
        )
    }
    val colors = GoatTheme.colors
    var webViewRef by remember { mutableStateOf<WebView?>(null) }
    var canGoBack by remember { mutableStateOf(false) }
    val openExternal: (String) -> Unit = { url ->
        if (LegalDocumentUrl.isAllowedExternalScheme(url)) {
            runCatching { actions.open(SettingsTarget.Url(url)) }
        }
    }
    BackHandler(enabled = canGoBack) {
        webViewRef?.goBack()
    }

    Column(
        modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.HeaderRowHeight)
                .padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(
                onClick = {
                    val view = webViewRef
                    if (view != null && view.canGoBack()) {
                        view.goBack()
                    } else {
                        actions.back()
                    }
                },
            ) {
                Icon(
                    imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                    contentDescription = localizedSettingsText("Back"),
                    tint = colors.foreground,
                )
            }
            Text(
                text = localizedSettingsText(uiState.documentName),
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
                modifier = Modifier.weight(1f),
            )
            IconButton(onClick = { openExternal(uiState.safeExternalUrl) }) {
                Icon(
                    imageVector = Icons.Outlined.Language,
                    contentDescription = localizedSettingsText(SettingsLegalCopy.OPEN_EXTERNAL_HEADER_A11Y),
                    tint = colors.foreground,
                )
            }
        }

        val error = uiState.loadError
        if (error != null) {
            LegalDocumentErrorBody(
                documentName = uiState.documentName,
                errorDetail = error,
                onRetry = { uiState = uiState.retry() },
                onOpenInBrowser = { openExternal(uiState.documentUrl) },
            )
        } else {
            Box(Modifier.fillMaxSize()) {
                LegalIncognitoWebView(
                    documentUrl = uiState.documentUrl,
                    reloadKey = uiState.reloadKey,
                    onWebViewBound = { webViewRef = it },
                    onHistoryChanged = { canGoBack = it },
                    onLoadStart = { uiState = uiState.onLoadStart() },
                    onLoadProgress = { progress -> uiState = uiState.onLoadProgress(progress) },
                    onLoadEnd = { url -> uiState = uiState.onLoadEnd(url) },
                    onError = { description -> uiState = uiState.onError(description) },
                    onHttpError = { code, url -> uiState = uiState.onHttpError(code, url) },
                    onOpenExternal = openExternal,
                    modifier = Modifier.fillMaxSize(),
                )
                if (uiState.showProgressStrip) {
                    LinearProgressIndicator(
                        progress = { uiState.loadProgress },
                        color = colors.primary,
                        trackColor = colors.divider,
                        modifier = Modifier
                            .fillMaxWidth()
                            .align(Alignment.TopCenter),
                    )
                }
                if (uiState.isInitialLoading && uiState.loadProgress < 0.1f) {
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .background(colors.screen),
                        contentAlignment = Alignment.Center,
                    ) {
                        CircularProgressIndicator(
                            color = colors.foreground,
                            strokeWidth = 2.dp,
                            modifier = Modifier.size(28.dp),
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun LegalDocumentErrorBody(
    documentName: String,
    errorDetail: String,
    onRetry: () -> Unit,
    onOpenInBrowser: () -> Unit,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(horizontal = 32.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(16.dp, Alignment.CenterVertically),
    ) {
        Icon(
            imageVector = Icons.Outlined.WarningAmber,
            contentDescription = null,
            tint = colors.foreground,
            modifier = Modifier.size(32.dp),
        )
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = localizedSettingsText(SettingsLegalCopy.errorTitle(documentName)),
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
                textAlign = TextAlign.Center,
            )
            GoatSelectionContainer {
                Text(
                    text = localizedSettingsText(errorDetail),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                    textAlign = TextAlign.Center,
                )
            }
        }
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .widthIn(max = 320.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Button(
                onClick = onRetry,
                shape = RoundedCornerShape(GoatTokens.CardRadius),
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.primary,
                    contentColor = colors.onPrimary,
                ),
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Text(text = localizedSettingsText(SettingsLegalCopy.TRY_AGAIN))
            }
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clip(RoundedCornerShape(12.dp))
                    .clickable(role = Role.Button, onClick = onOpenInBrowser)
                    .padding(horizontal = 16.dp, vertical = 12.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = localizedSettingsText(SettingsLegalCopy.OPEN_IN_BROWSER),
                    style = MaterialTheme.typography.bodyLarge,
                    color = colors.foregroundMuted,
                )
            }
        }
    }
}

@SuppressLint("SetJavaScriptEnabled")
@Composable
private fun LegalIncognitoWebView(
    documentUrl: String,
    reloadKey: Int,
    onWebViewBound: (WebView?) -> Unit,
    onHistoryChanged: (Boolean) -> Unit,
    onLoadStart: () -> Unit,
    onLoadProgress: (Float) -> Unit,
    onLoadEnd: (String?) -> Unit,
    onError: (String?) -> Unit,
    onHttpError: (Int, String?) -> Unit,
    onOpenExternal: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val webViewHolder = remember { arrayOfNulls<WebView>(1) }
    var lastLoadedKey by remember { mutableStateOf(-1) }
    val lifecycleOwner = LocalLifecycleOwner.current

    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            val current = webViewHolder[0] ?: return@LifecycleEventObserver
            when (event) {
                Lifecycle.Event.ON_PAUSE, Lifecycle.Event.ON_STOP -> runCatching { current.onPause() }
                Lifecycle.Event.ON_RESUME -> runCatching { current.onResume() }
                else -> Unit
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

    DisposableEffect(Unit) {
        onDispose {
            onWebViewBound(null)
            onHistoryChanged(false)
            webViewHolder[0]?.let { view ->
                runCatching {
                    view.onPause()
                    view.stopLoading()
                    view.clearCache(true)
                    view.clearHistory()
                    view.clearFormData()
                    view.destroy()
                }
            }
            webViewHolder[0] = null
        }
    }

    AndroidView(
        modifier = modifier,
        factory = { context ->
            WebView(context).apply {
                setBackgroundColor(AndroidColor.TRANSPARENT)
                configureIncognitoSettings(this)
                webChromeClient = object : WebChromeClient() {
                    override fun onProgressChanged(view: WebView?, newProgress: Int) {
                        onLoadProgress(newProgress / 100f)
                        onHistoryChanged(view?.canGoBack() == true)
                    }
                }
                webViewClient = object : WebViewClient() {
                    override fun onRenderProcessGone(view: WebView?, detail: RenderProcessGoneDetail?): Boolean {
                        if (view != null && webViewHolder[0] === view) {
                            webViewHolder[0] = null
                            onWebViewBound(null)
                            onHistoryChanged(false)
                            view.leaveAfterRendererLoss()
                            // The error screen replaces the page, and "Try again" opens a new one.
                            onError(null)
                        }
                        return true
                    }

                    override fun shouldOverrideUrlLoading(
                        view: WebView?,
                        request: WebResourceRequest?,
                    ): Boolean {
                        val url = request?.url?.toString().orEmpty()
                        if (LegalDocumentUrl.isLegalDocumentUrl(url)) return false
                        onOpenExternal(url)
                        return true
                    }

                    override fun onPageStarted(view: WebView?, url: String?, favicon: Bitmap?) {
                        onLoadStart()
                        onHistoryChanged(view?.canGoBack() == true)
                    }

                    override fun onPageFinished(view: WebView?, url: String?) {
                        onLoadEnd(url)
                        onHistoryChanged(view?.canGoBack() == true)
                    }

                    override fun onReceivedError(
                        view: WebView?,
                        request: WebResourceRequest?,
                        error: WebResourceError?,
                    ) {
                        if (request?.isForMainFrame == true) {
                            onError(error?.description?.toString())
                        }
                    }

                    override fun onReceivedHttpError(
                        view: WebView?,
                        request: WebResourceRequest?,
                        errorResponse: WebResourceResponse?,
                    ) {
                        if (request?.isForMainFrame == true) {
                            onHttpError(errorResponse?.statusCode ?: 0, request.url?.toString())
                        }
                    }
                }
                webViewHolder[0] = this
                onWebViewBound(this)
                if (!lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)) {
                    runCatching { onPause() }
                }
                lastLoadedKey = reloadKey
                loadUrl(documentUrl)
            }
        },
        update = { webView ->
            if (lastLoadedKey != reloadKey) {
                lastLoadedKey = reloadKey
                webView.loadUrl(documentUrl)
            }
        },
    )
}

/** Matches RN incognito WebView props (SettingsLegalDocumentRouteScreen.tsx:128-136). */
private fun configureIncognitoSettings(webView: WebView) {
    webView.settings.apply {
        javaScriptEnabled = false
        domStorageEnabled = false
        cacheMode = WebSettings.LOAD_NO_CACHE
        setSupportMultipleWindows(false)
        allowFileAccess = false
        allowContentAccess = false
    }
    runCatching {
        val cookies = CookieManager.getInstance()
        cookies.setAcceptCookie(false)
        cookies.setAcceptThirdPartyCookies(webView, false)
    }
    runCatching {
        webView.clearCache(true)
        webView.clearHistory()
        webView.clearFormData()
    }
}
