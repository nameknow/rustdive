package com.rustdive.app

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.graphics.PixelFormat
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.view.Gravity
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.WindowInsets
import android.view.WindowManager
import android.view.inputmethod.InputMethodManager
import androidx.compose.animation.animateColorAsState
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalMinimumInteractiveComponentSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.changedToDown
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.ViewCompositionStrategy
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.ViewModelStoreOwner
import androidx.lifecycle.setViewTreeLifecycleOwner
import androidx.lifecycle.setViewTreeViewModelStoreOwner
import androidx.savedstate.SavedStateRegistry
import androidx.savedstate.SavedStateRegistryController
import androidx.savedstate.SavedStateRegistryOwner
import androidx.savedstate.setViewTreeSavedStateRegistryOwner
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.util.concurrent.CountDownLatch
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import kotlin.math.roundToInt

private data class OverlayUiState(
    val inputText: String = "",
    val lastCommand: String? = null,
    val sttLocale: String = AppConfig.DEFAULT_STT_LOCALE,
    val localeNotice: String? = null,
    val isListening: Boolean = false,
    val isRunningAgent: Boolean = false,
    val step: Int = 0,
    val statusText: String = "",
    val responseText: String? = null,
    val responseIsError: Boolean = false,
    val usageBadge: String = "",
    val handledLocally: Boolean = false,
    val askQuestion: String? = null,
    val clearFocusTick: Int = 0
)

private class OverlayLifecycleOwner :
    LifecycleOwner,
    ViewModelStoreOwner,
    SavedStateRegistryOwner {

    private val lifecycleRegistry = LifecycleRegistry(this)
    private val store = ViewModelStore()
    private val savedStateController = SavedStateRegistryController.create(this)

    override val lifecycle: Lifecycle
        get() = lifecycleRegistry

    override val viewModelStore: ViewModelStore
        get() = store

    override val savedStateRegistry: SavedStateRegistry
        get() = savedStateController.savedStateRegistry

    fun onCreate() {
        savedStateController.performRestore(null)
        lifecycleRegistry.handleLifecycleEvent(Lifecycle.Event.ON_CREATE)
        lifecycleRegistry.handleLifecycleEvent(Lifecycle.Event.ON_START)
        lifecycleRegistry.handleLifecycleEvent(Lifecycle.Event.ON_RESUME)
    }

    fun onDestroy() {
        lifecycleRegistry.handleLifecycleEvent(Lifecycle.Event.ON_PAUSE)
        lifecycleRegistry.handleLifecycleEvent(Lifecycle.Event.ON_STOP)
        lifecycleRegistry.handleLifecycleEvent(Lifecycle.Event.ON_DESTROY)
        store.clear()
    }
}

class OverlayService : Service() {
    private val mainHandler = Handler(Looper.getMainLooper())
    private val serviceScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    private lateinit var windowManager: WindowManager
    private lateinit var configStore: ConfigStore
    private lateinit var layoutParams: WindowManager.LayoutParams
    private lateinit var speechHelper: SpeechHelper

    private var overlayView: ComposeView? = null
    private var lifecycleOwner: OverlayLifecycleOwner? = null
    private var agentJob: Job? = null
    private var localeNoticeJob: Job? = null
    private var bottomOverscrollPx: Float = 0f
    private var wasImeVisible: Boolean = false
    private var savedYBeforeIme: Int? = null

    private val uiState = MutableStateFlow(OverlayUiState())
    private val pendingAskLock = Any()
    private var pendingAskLatch: CountDownLatch? = null
    private var pendingAskReply: AtomicReference<String>? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        windowManager = getSystemService(WINDOW_SERVICE) as WindowManager
        configStore = ConfigStore(this)
        ShizukuExecutor.init(this)

        // Warm up the launcher app cache once in background for 0-token app lookup.
        serviceScope.launch {
            ShizukuExecutor.getInstalledLauncherApps()
        }

        val initialConfig = configStore.load()
        uiState.update { it.copy(sttLocale = initialConfig.sttLocale) }

        speechHelper = SpeechHelper(
            context = this,
            onListeningChanged = { listening ->
                uiState.update { it.copy(isListening = listening) }
            },
            onPartialResult = { partial ->
                uiState.update { it.copy(inputText = partial) }
            },
            onFinalResult = { finalText ->
                uiState.update { it.copy(inputText = finalText) }
            },
            onError = { err ->
                uiState.update {
                    it.copy(
                        responseText = err,
                        responseIsError = true,
                        usageBadge = "",
                        handledLocally = false
                    )
                }
            }
        )

        ShizukuExecutor.setAskUserHandler { question ->
            awaitUserReply(question)
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            emergencyStop()
            stopSelf()
            return START_NOT_STICKY
        }

        ensureNotificationChannel()
        val notification = buildNotification()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            val hasMicPermission = ContextCompat.checkSelfPermission(
                this,
                Manifest.permission.RECORD_AUDIO
            ) == PackageManager.PERMISSION_GRANTED
            val fgsType = if (hasMicPermission) {
                ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE or
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
            } else {
                ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE
            }
            startForeground(NOTIFICATION_ID, notification, fgsType)
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }

        if (overlayView == null) {
            attachOverlayView()
        }
        _isRunning.value = true
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        _isRunning.value = false
        emergencyStop()
        ShizukuExecutor.setAskUserHandler(null)
        speechHelper.destroy()
        detachOverlayView()
        serviceScope.cancel()
        super.onDestroy()
    }

    private fun attachOverlayView() {
        val density = resources.displayMetrics.density
        // CRITICAL: Always include FLAG_NOT_TOUCH_MODAL so touches outside the overlay bar
        // ALWAYS pass through to the home screen / underlying apps even while typing.
        // Do NOT set FLAG_LAYOUT_IN_SCREEN so the window respects IME / system bar bounds.
        layoutParams = WindowManager.LayoutParams(
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL or
                WindowManager.LayoutParams.FLAG_WATCH_OUTSIDE_TOUCH,
            PixelFormat.TRANSLUCENT
        ).apply {
            gravity = Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL
            x = 0
            y = (12f * density).roundToInt()
            softInputMode = WindowManager.LayoutParams.SOFT_INPUT_ADJUST_PAN
        }

        val owner = OverlayLifecycleOwner()
        owner.onCreate()
        lifecycleOwner = owner

        val view = ComposeView(this).apply {
            setViewCompositionStrategy(ViewCompositionStrategy.DisposeOnViewTreeLifecycleDestroyed)
            setViewTreeLifecycleOwner(owner)
            setViewTreeViewModelStoreOwner(owner)
            setViewTreeSavedStateRegistryOwner(owner)
            setOnTouchListener { _, event ->
                if (event.action == MotionEvent.ACTION_OUTSIDE && uiState.value.askQuestion == null) {
                    releaseFocusAndHideIme()
                }
                false
            }
            setOnKeyListener { _, keyCode, event ->
                if (keyCode == KeyEvent.KEYCODE_BACK &&
                    event.action == KeyEvent.ACTION_UP &&
                    uiState.value.askQuestion == null
                ) {
                    releaseFocusAndHideIme()
                    true
                } else {
                    false
                }
            }
            setOnApplyWindowInsetsListener { v, insets ->
                val imeVisible = insets.isVisible(WindowInsets.Type.ime())
                val imeBottom = insets.getInsets(WindowInsets.Type.ime()).bottom
                handleImeInsetsChanged(v, imeVisible, imeBottom)
                v.onApplyWindowInsets(insets)
            }
            setContent {
                MaterialTheme(
                    colorScheme = darkColorScheme(
                        primary = Color(0xFFF97316),
                        secondary = Color(0xFF38BDF8),
                        surface = Color(0xF012141B),
                        onSurface = Color(0xFFF1F5F9),
                        error = Color(0xFFEF4444)
                    )
                ) {
                    val state by uiState.collectAsState()
                    GeminiBottomOverlay(
                        state = state,
                        onTextChange = { text -> uiState.update { it.copy(inputText = text) } },
                        onRequestInputFocus = { onReady -> setFocusable(true, onReady) },
                        onFocusChanged = { focused -> setFocusable(focused || state.askQuestion != null) },
                        onToggleLocale = { toggleLocale() },
                        onMicClick = {
                            releaseFocusAndHideIme()
                            toggleMic()
                        },
                        onSend = { submitCommand() },
                        onEmergencyStop = { emergencyStop() },
                        onClose = { stopSelf() },
                        onDismissResponse = {
                            uiState.update {
                                it.copy(
                                    lastCommand = null,
                                    responseText = null,
                                    responseIsError = false,
                                    usageBadge = "",
                                    handledLocally = false
                                )
                            }
                        },
                        onCopyResponse = { text -> copyToClipboard(text) },
                        onAskReply = { reply -> resolveUserReply(reply) },
                        onDragStart = {
                            bottomOverscrollPx = 0f
                            releaseFocusAndHideIme()
                        },
                        onDrag = { dx, dy -> moveOverlay(dx, dy) },
                        onDragEnd = { finishOverlayDrag() }
                    )
                }
            }
        }

        overlayView = view
        windowManager.addView(view, layoutParams)
    }

    private fun handleImeInsetsChanged(view: android.view.View, imeVisible: Boolean, imeBottomPx: Int) {
        val density = resources.displayMetrics.density
        if (imeVisible && imeBottomPx > 0) {
            wasImeVisible = true
            // Check whether the OEM (e.g., HiOS/MIUI) failed to pan our overlay above the IME.
            val loc = IntArray(2)
            view.getLocationOnScreen(loc)
            val viewBottomOnScreen = loc[1] + view.height
            val screenHeight = resources.displayMetrics.heightPixels
            val imeTopOnScreen = screenHeight - imeBottomPx
            val minGapPx = (8f * density).roundToInt()
            if (view.height > 0 && viewBottomOnScreen > imeTopOnScreen - minGapPx) {
                if (savedYBeforeIme == null) {
                    savedYBeforeIme = layoutParams.y
                }
                val targetY = (imeBottomPx + (12f * density).roundToInt())
                    .coerceAtLeast(savedYBeforeIme ?: 0)
                if (layoutParams.y != targetY) {
                    layoutParams.y = targetY
                    try {
                        windowManager.updateViewLayout(view, layoutParams)
                    } catch (_: Exception) {
                    }
                }
            }
        } else if (wasImeVisible && !imeVisible) {
            wasImeVisible = false
            restoreYAfterIme()
            if (uiState.value.askQuestion == null) {
                uiState.update { it.copy(clearFocusTick = it.clearFocusTick + 1) }
                setFocusable(false)
            }
        }
    }

    private fun restoreYAfterIme() {
        val savedY = savedYBeforeIme ?: return
        savedYBeforeIme = null
        val view = overlayView ?: return
        if (layoutParams.y != savedY) {
            layoutParams.y = savedY
            try {
                windowManager.updateViewLayout(view, layoutParams)
            } catch (_: Exception) {
            }
        }
    }

    private fun releaseFocusAndHideIme() {
        mainHandler.post {
            val view = overlayView
            if (view != null) {
                try {
                    val imm = getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
                    imm.hideSoftInputFromWindow(view.windowToken, 0)
                } catch (_: Exception) {
                }
            }
            restoreYAfterIme()
            uiState.update { it.copy(clearFocusTick = it.clearFocusTick + 1) }
            setFocusable(false)
        }
    }

    private fun detachOverlayView() {
        val view = overlayView
        overlayView = null
        if (view != null) {
            try {
                windowManager.removeView(view)
            } catch (_: Exception) {
            }
        }
        lifecycleOwner?.onDestroy()
        lifecycleOwner = null
    }

    private fun setFocusable(focusable: Boolean, onUpdated: (() -> Unit)? = null) {
        mainHandler.post {
            val view = overlayView ?: return@post
            val currentFlags = layoutParams.flags
            val baseFlags = currentFlags or
                WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL or
                WindowManager.LayoutParams.FLAG_WATCH_OUTSIDE_TOUCH
            val targetFlags = if (focusable) {
                baseFlags and WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE.inv()
            } else {
                baseFlags or WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
            }
            if (currentFlags != targetFlags) {
                layoutParams.flags = targetFlags
                try {
                    windowManager.updateViewLayout(view, layoutParams)
                } catch (_: Exception) {
                }
            }
            onUpdated?.invoke()
        }
    }

    private fun moveOverlay(dx: Float, dy: Float) {
        val view = overlayView ?: return
        val density = resources.displayMetrics.density
        val bottomThresholdPx = (16f * density).roundToInt()
        if (dy > 0f && layoutParams.y <= bottomThresholdPx) {
            bottomOverscrollPx += dy
        } else if (dy < 0f) {
            bottomOverscrollPx = 0f
        }
        layoutParams.x += dx.roundToInt()
        // With Gravity.BOTTOM, dragging UP (negative dy) increases bottom margin y.
        layoutParams.y = (layoutParams.y - dy.roundToInt()).coerceAtLeast(0)
        savedYBeforeIme = null
        try {
            windowManager.updateViewLayout(view, layoutParams)
        } catch (_: Exception) {
        }
    }

    private fun finishOverlayDrag() {
        val closeThresholdPx = 60f * resources.displayMetrics.density
        val shouldClose = bottomOverscrollPx >= closeThresholdPx
        bottomOverscrollPx = 0f
        if (shouldClose) {
            stopSelf()
        }
    }

    private fun copyToClipboard(text: String) {
        mainHandler.post {
            try {
                val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                cm.setPrimaryClip(ClipData.newPlainText("rustdive_response", text))
            } catch (_: Exception) {
            }
        }
    }

    private fun toggleLocale() {
        val current = uiState.value.sttLocale
        val next = if (current == AppConfig.DEFAULT_STT_LOCALE) {
            AppConfig.EN_STT_LOCALE
        } else {
            AppConfig.DEFAULT_STT_LOCALE
        }
        val notice = if (next == AppConfig.DEFAULT_STT_LOCALE) "Ses dili: TR" else "Ses dili: EN"
        uiState.update { it.copy(sttLocale = next, localeNotice = notice) }
        val cfg = configStore.load().copy(sttLocale = next)
        configStore.save(cfg)
        localeNoticeJob?.cancel()
        localeNoticeJob = serviceScope.launch {
            delay(1800)
            uiState.update { state ->
                if (state.localeNotice == notice) state.copy(localeNotice = null) else state
            }
        }
    }

    private fun toggleMic() {
        speechHelper.toggle(uiState.value.sttLocale)
    }

    private fun submitCommand() {
        val command = uiState.value.inputText.trim()
        if (command.isEmpty() || uiState.value.isRunningAgent || ConversationStore.activeRunState.value.isRunning) return

        val config = configStore.load()
        if (config.activeApiKey().isBlank() || config.activeModelId().isBlank()) {
            uiState.update {
                it.copy(
                    lastCommand = command,
                    responseText = "API anahtarı veya Model ID eksik. Uygulamadan ayarlayın.",
                    responseIsError = true,
                    usageBadge = "",
                    handledLocally = false
                )
            }
            return
        }

        speechHelper.stop()
        // Immediately restore FLAG_NOT_FOCUSABLE and dismiss keyboard so taps/pastes hit underlying apps.
        releaseFocusAndHideIme()

        ConversationStore.appendUser(command, source = "overlay")
        val recordedAssistant = AtomicBoolean(false)
        val latestBadge = AtomicReference("")
        val latestLocal = AtomicBoolean(false)
        val recordOnce = { text: String, isError: Boolean, badge: String, local: Boolean ->
            if (recordedAssistant.compareAndSet(false, true)) {
                ConversationStore.appendAssistant(
                    text = text,
                    isError = isError,
                    usageBadge = badge.ifBlank { latestBadge.get() },
                    handledLocally = local || latestLocal.get(),
                    source = "overlay"
                )
            }
            ConversationStore.updateActiveRun(ActiveRunState())
        }

        uiState.update {
            it.copy(
                inputText = "",
                lastCommand = command,
                isRunningAgent = true,
                step = 0,
                statusText = "Başlatılıyor...",
                responseText = null,
                responseIsError = false,
                usageBadge = "",
                handledLocally = false,
                askQuestion = null
            )
        }
        ConversationStore.updateActiveRun(
            ActiveRunState(isRunning = true, step = 0, statusText = "Başlatılıyor...", source = "overlay")
        )

        val callback = object : RustBridge.AgentStatusCallback {
            override fun onStatus(step: Int, phase: String, message: String) {
                uiState.update {
                    it.copy(
                        step = step,
                        statusText = message
                    )
                }
                ConversationStore.updateActiveRun(
                    ActiveRunState(
                        isRunning = true,
                        step = step,
                        statusText = message,
                        usageBadge = latestBadge.get(),
                        handledLocally = latestLocal.get(),
                        source = "overlay"
                    )
                )
            }

            override fun onUsage(
                apiRequests: Int,
                inputTokens: Long,
                outputTokens: Long,
                handledLocally: Boolean,
                badge: String
            ) {
                latestBadge.set(badge)
                latestLocal.set(handledLocally)
                uiState.update {
                    it.copy(
                        usageBadge = badge,
                        handledLocally = handledLocally
                    )
                }
                val cur = ConversationStore.activeRunState.value
                if (cur.isRunning && cur.source == "overlay") {
                    ConversationStore.updateActiveRun(
                        cur.copy(usageBadge = badge, handledLocally = handledLocally)
                    )
                }
            }

            override fun onFinished(summary: String) {
                uiState.update {
                    it.copy(
                        isRunningAgent = false,
                        statusText = "",
                        askQuestion = null,
                        responseText = summary,
                        responseIsError = false
                    )
                }
            }

            override fun onError(error: String) {
                uiState.update {
                    it.copy(
                        isRunningAgent = false,
                        statusText = "",
                        askQuestion = null,
                        responseText = error,
                        responseIsError = true
                    )
                }
            }
        }

        agentJob = serviceScope.launch {
            try {
                val installedApps = ShizukuExecutor.getInstalledLauncherApps()
                val configJson = config.toRustConfigJson(installedApps)
                val rawResult = RustBridge.nativeRunAgent(
                    configJson = configJson,
                    command = command,
                    executor = ShizukuExecutor,
                    callback = callback
                )
                val json = JSONObject(rawResult)
                val badge = json.optString("usage_badge", "")
                val local = json.optBoolean("handled_locally", false)
                if (json.optBoolean("ok", false)) {
                    val summary = json.optString("summary", "Tamamlandı.")
                    uiState.update {
                        it.copy(
                            isRunningAgent = false,
                            statusText = "",
                            askQuestion = null,
                            responseText = summary,
                            responseIsError = false,
                            usageBadge = badge.ifBlank { it.usageBadge },
                            handledLocally = local || it.handledLocally
                        )
                    }
                    recordOnce(summary, false, badge, local)
                } else {
                    val err = json.optString("error", "İşlem başarısız.")
                    uiState.update {
                        it.copy(
                            isRunningAgent = false,
                            statusText = "",
                            askQuestion = null,
                            responseText = err,
                            responseIsError = true,
                            usageBadge = badge.ifBlank { it.usageBadge },
                            handledLocally = local
                        )
                    }
                    recordOnce(err, true, badge, local)
                }
            } catch (t: Throwable) {
                val msg = t.message ?: "Beklenmeyen hata"
                uiState.update {
                    it.copy(
                        isRunningAgent = false,
                        statusText = "",
                        askQuestion = null,
                        responseText = msg,
                        responseIsError = true
                    )
                }
                recordOnce(msg, true, "", false)
            } finally {
                if (ConversationStore.activeRunState.value.source == "overlay") {
                    ConversationStore.updateActiveRun(ActiveRunState())
                }
                setFocusable(false)
            }
        }
    }

    private fun awaitUserReply(question: String): String {
        val latch = CountDownLatch(1)
        val replyRef = AtomicReference("Kullanıcı iptal etti.")
        synchronized(pendingAskLock) {
            pendingAskLatch?.countDown()
            pendingAskLatch = latch
            pendingAskReply = replyRef
        }

        uiState.update { it.copy(askQuestion = question, statusText = "Onay bekleniyor...") }
        setFocusable(true)

        latch.await()

        uiState.update { it.copy(askQuestion = null) }
        releaseFocusAndHideIme()
        return replyRef.get()
    }

    private fun resolveUserReply(reply: String) {
        synchronized(pendingAskLock) {
            pendingAskReply?.set(reply.ifBlank { "Tamam" })
            pendingAskLatch?.countDown()
            pendingAskLatch = null
            pendingAskReply = null
        }
        uiState.update { it.copy(askQuestion = null) }
        releaseFocusAndHideIme()
    }

    private fun emergencyStop() {
        val wasRunning = uiState.value.isRunningAgent ||
            ConversationStore.activeRunState.value.source == "overlay"
        try {
            RustBridge.nativeCancelAgent()
        } catch (_: Throwable) {
        }
        synchronized(pendingAskLock) {
            pendingAskReply?.set("İşlem kullanıcı tarafından durduruldu.")
            pendingAskLatch?.countDown()
            pendingAskLatch = null
            pendingAskReply = null
        }
        agentJob?.cancel()
        agentJob = null
        if (wasRunning && ConversationStore.activeRunState.value.source == "overlay") {
            ConversationStore.updateActiveRun(ActiveRunState())
        }
        if (uiState.value.isListening) {
            speechHelper.stop()
        }
        releaseFocusAndHideIme()
        uiState.update {
            it.copy(
                isRunningAgent = false,
                statusText = "",
                askQuestion = null,
                responseText = "Durduruldu.",
                responseIsError = true
            )
        }
    }

    private fun ensureNotificationChannel() {
        val nm = getSystemService(NotificationManager::class.java)
        val channel = NotificationChannel(
            CHANNEL_ID,
            "RustDive Yüzen Çubuk",
            NotificationManager.IMPORTANCE_LOW
        ).apply {
            description = "Yalnızca kullanıcı açıkken çalışan ekran üstü komut çubuğu."
        }
        nm.createNotificationChannel(channel)
    }

    private fun buildNotification(): Notification {
        val stopIntent = Intent(this, OverlayService::class.java).apply { action = ACTION_STOP }
        val stopPending = PendingIntent.getService(
            this,
            0,
            stopIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setContentTitle(getString(R.string.overlay_notification_title))
            .setContentText(getString(R.string.overlay_notification_text))
            .setSmallIcon(android.R.drawable.ic_menu_compass)
            .setOngoing(true)
            .addAction(android.R.drawable.ic_media_pause, "Kapat", stopPending)
            .build()
    }

    companion object {
        private const val CHANNEL_ID = "rustdive_overlay"
        private const val NOTIFICATION_ID = 1001
        private const val ACTION_STOP = "com.rustdive.app.ACTION_STOP"

        private val _isRunning = MutableStateFlow(false)
        val isRunning: StateFlow<Boolean> = _isRunning.asStateFlow()
    }
}

private val GlassSurface = Color(0xF012141B)
private val GlassBorder = Color(0x24FFFFFF)
private val UserBubbleBg = Color(0xFF222838)
private val InputBg = Color(0xFF1A1F2B)
private val AccentOrange = Color(0xFFF97316)

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun GeminiBottomOverlay(
    state: OverlayUiState,
    onTextChange: (String) -> Unit,
    onRequestInputFocus: (() -> Unit) -> Unit,
    onFocusChanged: (Boolean) -> Unit,
    onToggleLocale: () -> Unit,
    onMicClick: () -> Unit,
    onSend: () -> Unit,
    onEmergencyStop: () -> Unit,
    onClose: () -> Unit,
    onDismissResponse: () -> Unit,
    onCopyResponse: (String) -> Unit,
    onAskReply: (String) -> Unit,
    onDragStart: () -> Unit,
    onDrag: (Float, Float) -> Unit,
    onDragEnd: () -> Unit
) {
    var askInput by remember { mutableStateOf("") }
    var copiedRecently by remember { mutableStateOf(false) }
    val mainFocusRequester = remember { FocusRequester() }
    val askFocusRequester = remember { FocusRequester() }
    val focusManager = LocalFocusManager.current
    val keyboardController = LocalSoftwareKeyboardController.current
    val haptic = LocalHapticFeedback.current
    val screenWidth = LocalConfiguration.current.screenWidthDp.dp
    val targetWidth = if (screenWidth < 360.dp) {
        (screenWidth - 12.dp).coerceAtLeast(280.dp)
    } else {
        (screenWidth - 20.dp).coerceIn(340.dp, 460.dp)
    }

    val micBg by animateColorAsState(
        targetValue = if (state.isListening) Color(0xFFEF4444) else Color(0xFF232836),
        label = "micBg"
    )

    LaunchedEffect(state.clearFocusTick) {
        if (state.clearFocusTick > 0) {
            focusManager.clearFocus(force = true)
            keyboardController?.hide()
        }
    }

    LaunchedEffect(copiedRecently) {
        if (copiedRecently) {
            delay(1500)
            copiedRecently = false
        }
    }

    LaunchedEffect(state.responseText) {
        copiedRecently = false
    }

    CompositionLocalProvider(LocalMinimumInteractiveComponentSize provides Dp.Unspecified) {
        Column(
            modifier = Modifier
                .width(targetWidth)
                .widthIn(min = 280.dp, max = 460.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            // Brief locale toggle pill when long-pressing the mic button
            state.localeNotice?.let { notice ->
                Surface(
                    shape = RoundedCornerShape(14.dp),
                    color = Color(0xE6151821),
                    border = BorderStroke(1.dp, Color(0x4438BDF8)),
                    shadowElevation = 6.dp
                ) {
                    Text(
                        text = notice,
                        color = Color(0xFF38BDF8),
                        fontSize = 11.sp,
                        fontWeight = FontWeight.SemiBold,
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 5.dp)
                    )
                }
            }

            // Expandable Mini AI Chat Card above the bottom bar
            val showChatCard = state.askQuestion != null || state.isRunningAgent || state.responseText != null
            if (showChatCard) {
                val borderColor = when {
                    state.askQuestion != null -> Color(0x66F97316)
                    state.responseIsError -> Color(0x66EF4444)
                    else -> GlassBorder
                }
                Surface(
                    shape = RoundedCornerShape(26.dp),
                    color = GlassSurface,
                    border = BorderStroke(1.dp, borderColor),
                    shadowElevation = 14.dp,
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Column(modifier = Modifier.fillMaxWidth()) {
                        Column(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 14.dp, vertical = 12.dp),
                            verticalArrangement = Arrangement.spacedBy(10.dp)
                        ) {
                            // Top right-aligned compact user command bubble
                            val cmd = state.lastCommand?.trim().orEmpty()
                            if (cmd.isNotEmpty()) {
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    horizontalArrangement = Arrangement.End
                                ) {
                                    Surface(
                                        shape = RoundedCornerShape(
                                            topStart = 18.dp,
                                            topEnd = 18.dp,
                                            bottomStart = 18.dp,
                                            bottomEnd = 6.dp
                                        ),
                                        color = UserBubbleBg,
                                        modifier = Modifier.widthIn(max = targetWidth * 0.82f)
                                    ) {
                                        Text(
                                            text = cmd,
                                            color = Color(0xFFE2E8F0),
                                            fontSize = 13.sp,
                                            lineHeight = 18.sp,
                                            maxLines = 3,
                                            overflow = TextOverflow.Ellipsis,
                                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 7.dp)
                                        )
                                    }
                                }
                            }

                            // Left-aligned RustDive live / confirmation / response area
                            if (state.askQuestion != null) {
                                Box(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .heightIn(max = 200.dp)
                                        .verticalScroll(rememberScrollState())
                                ) {
                                    Text(
                                        text = state.askQuestion,
                                        color = Color(0xFFF8FAFC),
                                        fontSize = 14.sp,
                                        lineHeight = 20.sp,
                                        fontWeight = FontWeight.Medium
                                    )
                                }
                                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                    Button(
                                        onClick = {
                                            askInput = ""
                                            onAskReply("Evet")
                                        },
                                        colors = ButtonDefaults.buttonColors(containerColor = Color(0xFF22C55E)),
                                        modifier = Modifier.weight(1f)
                                    ) {
                                        Text("Evet", fontSize = 12.sp)
                                    }
                                    OutlinedButton(
                                        onClick = {
                                            askInput = ""
                                            onAskReply("Hayır")
                                        },
                                        modifier = Modifier.weight(1f)
                                    ) {
                                        Text("Hayır", fontSize = 12.sp, color = Color(0xFFFCA5A5))
                                    }
                                    Button(
                                        onClick = onEmergencyStop,
                                        colors = ButtonDefaults.buttonColors(containerColor = Color(0xFFEF4444))
                                    ) {
                                        Text("Durdur", fontSize = 12.sp)
                                    }
                                }
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .background(InputBg, RoundedCornerShape(16.dp))
                                        .pointerInput(Unit) {
                                            awaitPointerEventScope {
                                                while (true) {
                                                    val event = awaitPointerEvent(PointerEventPass.Initial)
                                                    if (event.changes.any { it.changedToDown() }) {
                                                        onRequestInputFocus {
                                                            try {
                                                                askFocusRequester.requestFocus()
                                                                keyboardController?.show()
                                                            } catch (_: Exception) {
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        .padding(horizontal = 12.dp, vertical = 8.dp)
                                ) {
                                    BasicTextField(
                                        value = askInput,
                                        onValueChange = { askInput = it },
                                        singleLine = true,
                                        textStyle = TextStyle(color = Color.White, fontSize = 13.sp),
                                        cursorBrush = SolidColor(AccentOrange),
                                        modifier = Modifier
                                            .weight(1f)
                                            .focusRequester(askFocusRequester)
                                            .onFocusChanged { onFocusChanged(it.isFocused) },
                                        decorationBox = { inner ->
                                            if (askInput.isEmpty()) {
                                                Text(
                                                    text = "Özel yanıt yazın...",
                                                    color = Color(0xFF7B8599),
                                                    fontSize = 13.sp
                                                )
                                            }
                                            inner()
                                        }
                                    )
                                    Surface(
                                        onClick = {
                                            val r = askInput.trim()
                                            askInput = ""
                                            onAskReply(r)
                                        },
                                        shape = CircleShape,
                                        color = Color(0xFF282E3E),
                                        modifier = Modifier.size(30.dp)
                                    ) {
                                        Box(contentAlignment = Alignment.Center) {
                                            Icon(
                                                imageVector = Icons.AutoMirrored.Filled.Send,
                                                contentDescription = "Yanıtla",
                                                tint = AccentOrange,
                                                modifier = Modifier.size(16.dp)
                                            )
                                        }
                                    }
                                }
                            } else if (state.isRunningAgent) {
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(vertical = 4.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                                ) {
                                    Box(
                                        modifier = Modifier
                                            .size(8.dp)
                                            .background(AccentOrange, CircleShape)
                                    )
                                    Text(
                                        text = if (state.step > 0) {
                                            "Adım ${state.step} · ${state.statusText}"
                                        } else {
                                            state.statusText
                                        },
                                        color = Color(0xFFF1F5F9),
                                        fontSize = 14.sp,
                                        lineHeight = 20.sp,
                                        modifier = Modifier.weight(1f)
                                    )
                                }
                            } else if (state.responseText != null) {
                                Box(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .heightIn(min = 72.dp, max = 320.dp)
                                        .verticalScroll(rememberScrollState())
                                ) {
                                    Text(
                                        text = state.responseText,
                                        color = if (state.responseIsError) Color(0xFFFCA5A5) else Color(0xFFF1F5F9),
                                        fontSize = 14.sp,
                                        lineHeight = 21.sp
                                    )
                                }
                            }
                        }

                        // Footer strip: live token badge (left) + Copy & Clear ONLY (right)
                        val showFooter = state.askQuestion == null &&
                            (state.usageBadge.isNotBlank() || (!state.isRunningAgent && state.responseText != null))
                        if (showFooter) {
                            HorizontalDivider(color = Color(0x18FFFFFF), thickness = 1.dp)
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 12.dp, vertical = 8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.SpaceBetween
                            ) {
                                if (state.usageBadge.isNotBlank()) {
                                    UsageBadgePill(
                                        badge = state.usageBadge,
                                        handledLocally = state.handledLocally
                                    )
                                } else {
                                    Spacer(modifier = Modifier.width(1.dp))
                                }
                                if (!state.isRunningAgent && state.responseText != null) {
                                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                        Surface(
                                            onClick = {
                                                onCopyResponse(state.responseText)
                                                copiedRecently = true
                                            },
                                            shape = CircleShape,
                                            color = Color(0xFF232836),
                                            modifier = Modifier.size(32.dp)
                                        ) {
                                            Box(contentAlignment = Alignment.Center) {
                                                Icon(
                                                    imageVector = if (copiedRecently) {
                                                        Icons.Filled.Check
                                                    } else {
                                                        Icons.Filled.ContentCopy
                                                    },
                                                    contentDescription = "Kopyala",
                                                    tint = if (copiedRecently) Color(0xFF4ADE80) else Color(0xFFCBD5E1),
                                                    modifier = Modifier.size(16.dp)
                                                )
                                            }
                                        }
                                        Surface(
                                            onClick = onDismissResponse,
                                            shape = CircleShape,
                                            color = Color(0xFF232836),
                                            modifier = Modifier.size(32.dp)
                                        ) {
                                            Box(contentAlignment = Alignment.Center) {
                                                Icon(
                                                    imageVector = Icons.Filled.Close,
                                                    contentDescription = "Temizle",
                                                    tint = Color(0xFF94A3B8),
                                                    modifier = Modifier.size(16.dp)
                                                )
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Wide bottom Gemini-style input bar (max 2 buttons on right: Smart Primary + Close)
            val isTr = state.sttLocale == AppConfig.DEFAULT_STT_LOCALE
            Surface(
                shape = RoundedCornerShape(30.dp),
                color = GlassSurface,
                border = BorderStroke(1.dp, GlassBorder),
                shadowElevation = 14.dp,
                modifier = Modifier.fillMaxWidth()
            ) {
                Column(modifier = Modifier.fillMaxWidth()) {
                    // Subtle drag handle: reposition or pull down >= 60dp at bottom to close
                    Box(
                        contentAlignment = Alignment.Center,
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(18.dp)
                            .pointerInput(Unit) {
                                detectDragGestures(
                                    onDragStart = { onDragStart() },
                                    onDragEnd = { onDragEnd() },
                                    onDragCancel = { onDragEnd() }
                                ) { change, dragAmount ->
                                    change.consume()
                                    onDrag(dragAmount.x, dragAmount.y)
                                }
                            }
                    ) {
                        Box(
                            modifier = Modifier
                                .size(width = 36.dp, height = 4.dp)
                                .background(Color(0x4DFFFFFF), RoundedCornerShape(2.dp))
                        )
                    }

                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(start = 12.dp, end = 8.dp, top = 0.dp, bottom = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        Box(
                            modifier = Modifier
                                .weight(1f)
                                .background(InputBg, RoundedCornerShape(20.dp))
                                .pointerInput(Unit) {
                                    awaitPointerEventScope {
                                        while (true) {
                                            val event = awaitPointerEvent(PointerEventPass.Initial)
                                            if (event.changes.any { it.changedToDown() }) {
                                                onRequestInputFocus {
                                                    try {
                                                        mainFocusRequester.requestFocus()
                                                        keyboardController?.show()
                                                    } catch (_: Exception) {
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                .padding(horizontal = 14.dp, vertical = 10.dp)
                        ) {
                            BasicTextField(
                                value = state.inputText,
                                onValueChange = onTextChange,
                                singleLine = true,
                                textStyle = TextStyle(color = Color.White, fontSize = 14.sp),
                                cursorBrush = SolidColor(AccentOrange),
                                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
                                keyboardActions = KeyboardActions(onSend = { onSend() }),
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .focusRequester(mainFocusRequester)
                                    .onFocusChanged { onFocusChanged(it.isFocused) },
                                decorationBox = { inner ->
                                    if (state.inputText.isEmpty()) {
                                        Text(
                                            text = if (state.isListening) {
                                                "Dinleniyor (${if (isTr) "TR" else "EN"})..."
                                            } else {
                                                "RustDive'a sor veya görev ver..."
                                            },
                                            color = if (state.isListening) Color(0xFFFCA5A5) else Color(0xFF7B8599),
                                            fontSize = 14.sp,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis
                                        )
                                    }
                                    inner()
                                }
                            )
                        }

                        // Button 1: Single Smart Primary Action (40.dp circle)
                        when {
                            state.isRunningAgent -> {
                                Surface(
                                    onClick = onEmergencyStop,
                                    shape = CircleShape,
                                    color = Color(0xFFEF4444),
                                    modifier = Modifier.size(40.dp)
                                ) {
                                    Box(contentAlignment = Alignment.Center) {
                                        Icon(
                                            imageVector = Icons.Filled.Stop,
                                            contentDescription = "Durdur",
                                            tint = Color.White,
                                            modifier = Modifier.size(20.dp)
                                        )
                                    }
                                }
                            }
                            state.inputText.isNotBlank() -> {
                                Surface(
                                    onClick = onSend,
                                    shape = CircleShape,
                                    color = AccentOrange,
                                    modifier = Modifier.size(40.dp)
                                ) {
                                    Box(contentAlignment = Alignment.Center) {
                                        Icon(
                                            imageVector = Icons.AutoMirrored.Filled.Send,
                                            contentDescription = "Gönder",
                                            tint = Color(0xFF0B0D12),
                                            modifier = Modifier.size(18.dp)
                                        )
                                    }
                                }
                            }
                            else -> {
                                Box(
                                    contentAlignment = Alignment.Center,
                                    modifier = Modifier
                                        .size(40.dp)
                                        .clip(CircleShape)
                                        .background(micBg)
                                        .combinedClickable(
                                            onClick = onMicClick,
                                            onLongClick = {
                                                haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                                                onToggleLocale()
                                            }
                                        )
                                ) {
                                    Icon(
                                        imageVector = Icons.Filled.Mic,
                                        contentDescription = "Sesli komut (uzun bas: dil)",
                                        tint = Color.White,
                                        modifier = Modifier.size(20.dp)
                                    )
                                }
                            }
                        }

                        // Button 2: Subtle Close (X) button (34.dp translucent circle)
                        Surface(
                            onClick = onClose,
                            shape = CircleShape,
                            color = Color(0x1AFFFFFF),
                            modifier = Modifier.size(34.dp)
                        ) {
                            Box(contentAlignment = Alignment.Center) {
                                Icon(
                                    imageVector = Icons.Filled.Close,
                                    contentDescription = "Çubuğu kapat",
                                    tint = Color(0xFF94A3B8),
                                    modifier = Modifier.size(16.dp)
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun UsageBadgePill(
    badge: String,
    handledLocally: Boolean
) {
    val bgColor = if (handledLocally) Color(0x2622C55E) else Color(0x2638BDF8)
    val textColor = if (handledLocally) Color(0xFF86EFAC) else Color(0xFF93C5FD)
    val borderColor = if (handledLocally) Color(0x4422C55E) else Color(0x4438BDF8)
    Surface(
        shape = RoundedCornerShape(12.dp),
        color = bgColor,
        border = BorderStroke(1.dp, borderColor)
    ) {
        Text(
            text = badge,
            color = textColor,
            fontSize = 11.sp,
            fontWeight = FontWeight.Medium,
            modifier = Modifier.padding(horizontal = 9.dp, vertical = 4.dp)
        )
    }
}
