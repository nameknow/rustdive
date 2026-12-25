package com.rustdive.app

import android.Manifest
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.AutoAwesome
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.DeleteOutline
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material.icons.filled.Visibility
import androidx.compose.material.icons.filled.VisibilityOff
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.util.concurrent.CountDownLatch
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import kotlin.math.roundToInt

private val AppBg = Color(0xFF0B0D12)
private val CardBg = Color(0xFF151821)
private val CardBgAlt = Color(0xFF1D2230)
private val CardBorder = Color(0x1FFFFFFF)
private val UserBubbleColor = Color(0xFF22293A)
private val AccentOrange = Color(0xFFF97316)
private val AccentBlue = Color(0xFF38BDF8)
private val ReadyGreen = Color(0xFF22C55E)
private val ErrorRed = Color(0xFFEF4444)
private val TextPrimary = Color(0xFFF1F5F9)
private val TextSecondary = Color(0xFF94A3B8)

private val RustDiveColors = darkColorScheme(
    primary = AccentOrange,
    onPrimary = AppBg,
    secondary = AccentBlue,
    background = AppBg,
    surface = CardBg,
    surfaceVariant = CardBgAlt,
    onBackground = TextPrimary,
    onSurface = TextPrimary,
    error = ErrorRed
)

class MainActivity : ComponentActivity() {
    private lateinit var configStore: ConfigStore
    private val appScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var appAgentJob: Job? = null

    private val pendingAskLock = Any()
    private var pendingAskLatch: CountDownLatch? = null
    private var pendingAskReply: AtomicReference<String>? = null
    private val _pendingQuestion = MutableStateFlow<String?>(null)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        configStore = ConfigStore(this)
        ShizukuExecutor.init(this)

        setContent {
            MaterialTheme(colorScheme = RustDiveColors) {
                Surface(
                    modifier = Modifier.fillMaxSize(),
                    color = AppBg
                ) {
                    RustDiveAppRoot(
                        configStore = configStore,
                        pendingQuestionFlow = _pendingQuestion.asStateFlow(),
                        onSendCommand = { cmd, onMissingConfig ->
                            runCommandFromApp(cmd, onMissingConfig)
                        },
                        onStopAgent = { stopAppAgent() },
                        onAskReply = { reply -> resolveAppUserReply(reply) }
                    )
                }
            }
        }
    }

    override fun onResume() {
        super.onResume()
        ShizukuExecutor.refreshState()
    }

    override fun onDestroy() {
        if (ConversationStore.activeRunState.value.source == "app") {
            stopAppAgent()
        }
        appScope.cancel()
        super.onDestroy()
    }

    private fun runCommandFromApp(command: String, onMissingConfig: () -> Unit) {
        val trimmed = command.trim()
        if (trimmed.isEmpty() || ConversationStore.activeRunState.value.isRunning) return

        val config = configStore.load()
        if (config.activeApiKey().isBlank() || config.activeModelId().isBlank()) {
            onMissingConfig()
            return
        }

        ConversationStore.appendUser(trimmed, source = "app")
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
                    source = "app"
                )
            }
            ConversationStore.updateActiveRun(ActiveRunState())
        }

        ConversationStore.updateActiveRun(
            ActiveRunState(isRunning = true, step = 0, statusText = "Başlatılıyor...", source = "app")
        )

        val callback = object : RustBridge.AgentStatusCallback {
            override fun onStatus(step: Int, phase: String, message: String) {
                ConversationStore.updateActiveRun(
                    ActiveRunState(
                        isRunning = true,
                        step = step,
                        statusText = message,
                        usageBadge = latestBadge.get(),
                        handledLocally = latestLocal.get(),
                        source = "app"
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
                val cur = ConversationStore.activeRunState.value
                if (cur.isRunning && cur.source == "app") {
                    ConversationStore.updateActiveRun(
                        cur.copy(usageBadge = badge, handledLocally = handledLocally)
                    )
                }
            }

            override fun onFinished(summary: String) {
                _pendingQuestion.value = null
            }

            override fun onError(error: String) {
                _pendingQuestion.value = null
            }
        }

        appAgentJob = appScope.launch {
            val installedAskHandler = !OverlayService.isRunning.value
            if (installedAskHandler) {
                ShizukuExecutor.setAskUserHandler { q -> awaitAppUserReply(q) }
            }
            try {
                val installedApps = ShizukuExecutor.getInstalledLauncherApps()
                val configJson = config.toRustConfigJson(installedApps)
                val rawResult = RustBridge.nativeRunAgent(
                    configJson = configJson,
                    command = trimmed,
                    executor = ShizukuExecutor,
                    callback = callback
                )
                val json = JSONObject(rawResult)
                val badge = json.optString("usage_badge", "")
                val local = json.optBoolean("handled_locally", false)
                if (json.optBoolean("ok", false)) {
                    recordOnce(json.optString("summary", "Tamamlandı."), false, badge, local)
                } else {
                    recordOnce(json.optString("error", "İşlem başarısız."), true, badge, local)
                }
            } catch (t: Throwable) {
                recordOnce(t.message ?: "Beklenmeyen hata", true, "", false)
            } finally {
                _pendingQuestion.value = null
                if (installedAskHandler && !OverlayService.isRunning.value) {
                    ShizukuExecutor.setAskUserHandler(null)
                }
                if (ConversationStore.activeRunState.value.source == "app") {
                    ConversationStore.updateActiveRun(ActiveRunState())
                }
            }
        }
    }

    private fun awaitAppUserReply(question: String): String {
        val latch = CountDownLatch(1)
        val replyRef = AtomicReference("Kullanıcı iptal etti.")
        synchronized(pendingAskLock) {
            pendingAskLatch?.countDown()
            pendingAskLatch = latch
            pendingAskReply = replyRef
        }
        _pendingQuestion.value = question
        latch.await()
        _pendingQuestion.value = null
        return replyRef.get()
    }

    private fun resolveAppUserReply(reply: String) {
        synchronized(pendingAskLock) {
            pendingAskReply?.set(reply.ifBlank { "Tamam" })
            pendingAskLatch?.countDown()
            pendingAskLatch = null
            pendingAskReply = null
        }
        _pendingQuestion.value = null
    }

    private fun stopAppAgent() {
        val wasAppRun = ConversationStore.activeRunState.value.source == "app"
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
        _pendingQuestion.value = null
        appAgentJob?.cancel()
        appAgentJob = null
        if (wasAppRun) {
            ConversationStore.updateActiveRun(ActiveRunState())
        }
    }
}

@Composable
private fun RustDiveAppRoot(
    configStore: ConfigStore,
    pendingQuestionFlow: kotlinx.coroutines.flow.StateFlow<String?>,
    onSendCommand: (String, () -> Unit) -> Unit,
    onStopAgent: () -> Unit,
    onAskReply: (String) -> Unit
) {
    val context = LocalContext.current
    val shizukuState by ShizukuExecutor.state.collectAsState()
    val overlayRunning by OverlayService.isRunning.collectAsState()
    val messages by ConversationStore.messages.collectAsState()
    val activeRun by ConversationStore.activeRunState.collectAsState()
    val pendingQuestion by pendingQuestionFlow.collectAsState()

    var showSettings by remember { mutableStateOf(false) }
    var config by remember { mutableStateOf(configStore.load()) }
    var settingsBanner by remember { mutableStateOf<String?>(null) }

    var hasOverlay by remember { mutableStateOf(Settings.canDrawOverlays(context)) }
    var hasMic by remember {
        mutableStateOf(
            ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO) ==
                PackageManager.PERMISSION_GRANTED
        )
    }

    val coreVersion = remember {
        try {
            "rust-core v${RustBridge.nativeVersion()}"
        } catch (_: Throwable) {
            "rust-core yüklenemedi"
        }
    }

    val micLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions()
    ) { grants ->
        hasMic = grants[Manifest.permission.RECORD_AUDIO] == true ||
            ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO) ==
            PackageManager.PERMISSION_GRANTED
    }

    val lifecycleOwner = LocalLifecycleOwner.current
    DisposableEffect(lifecycleOwner, context) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) {
                config = configStore.load()
                hasOverlay = Settings.canDrawOverlays(context)
                hasMic = ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO) ==
                    PackageManager.PERMISSION_GRANTED
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
        }
    }

    BackHandler(enabled = showSettings) {
        showSettings = false
    }

    if (showSettings) {
        SettingsScreen(
            config = config,
            onConfigChange = { config = it },
            onSaveConfig = { updated ->
                config = updated
                configStore.save(updated)
            },
            banner = settingsBanner,
            onBannerChange = { settingsBanner = it },
            coreVersion = coreVersion,
            shizukuState = shizukuState,
            hasOverlay = hasOverlay,
            hasMic = hasMic,
            onRequestOverlay = {
                val intent = Intent(
                    Settings.ACTION_MANAGE_OVERLAY_PERMISSION,
                    Uri.parse("package:${context.packageName}")
                )
                context.startActivity(intent)
            },
            onRequestMic = {
                val perms = buildList {
                    add(Manifest.permission.RECORD_AUDIO)
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                        add(Manifest.permission.POST_NOTIFICATIONS)
                    }
                }
                micLauncher.launch(perms.toTypedArray())
            },
            onBack = {
                config = configStore.load()
                showSettings = false
            }
        )
    } else {
        ChatHomeScreen(
            messages = messages,
            activeRun = activeRun,
            pendingQuestion = pendingQuestion,
            shizukuState = shizukuState,
            overlayRunning = overlayRunning,
            onShizukuClick = {
                when (shizukuState) {
                    ShizukuState.PermissionRequired -> ShizukuExecutor.requestPermission()
                    else -> ShizukuExecutor.refreshState()
                }
            },
            onOpenSettings = {
                config = configStore.load()
                settingsBanner = null
                showSettings = true
            },
            onSubmitCommand = { cmd ->
                onSendCommand(cmd) {
                    settingsBanner = "Devam etmek için API anahtarı ve Model ID girin."
                    showSettings = true
                }
            },
            onStopAgent = onStopAgent,
            onAskReply = onAskReply,
            onCopyText = { text ->
                try {
                    val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                    cm.setPrimaryClip(ClipData.newPlainText("rustdive_response", text))
                } catch (_: Exception) {
                }
            },
            onToggleOverlay = {
                val latest = configStore.load()
                config = latest
                val svcIntent = Intent(context, OverlayService::class.java)
                if (overlayRunning) {
                    context.stopService(svcIntent)
                } else {
                    if (!Settings.canDrawOverlays(context)) {
                        val intent = Intent(
                            Settings.ACTION_MANAGE_OVERLAY_PERMISSION,
                            Uri.parse("package:${context.packageName}")
                        )
                        context.startActivity(intent)
                        return@ChatHomeScreen
                    }
                    if (latest.activeApiKey().isBlank() || latest.activeModelId().isBlank()) {
                        settingsBanner = "Yüzen asistan için API anahtarı ve Model ID girin."
                        showSettings = true
                        return@ChatHomeScreen
                    }
                    ContextCompat.startForegroundService(context, svcIntent)
                }
            }
        )
    }
}

@Composable
private fun ChatHomeScreen(
    messages: List<ChatMessage>,
    activeRun: ActiveRunState,
    pendingQuestion: String?,
    shizukuState: ShizukuState,
    overlayRunning: Boolean,
    onShizukuClick: () -> Unit,
    onOpenSettings: () -> Unit,
    onSubmitCommand: (String) -> Unit,
    onStopAgent: () -> Unit,
    onAskReply: (String) -> Unit,
    onCopyText: (String) -> Unit,
    onToggleOverlay: () -> Unit
) {
    var inputText by remember { mutableStateOf("") }
    var askInput by remember { mutableStateOf("") }
    val listState = rememberLazyListState()

    val itemCount = messages.size +
        (if (activeRun.isRunning) 1 else 0) +
        (if (pendingQuestion != null) 1 else 0)

    LaunchedEffect(itemCount) {
        if (itemCount > 0) {
            listState.animateScrollToItem(itemCount - 1)
        }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(AppBg)
            .statusBarsPadding()
            .navigationBarsPadding()
            .imePadding()
    ) {
        // Minimal Top Bar
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                Text(
                    text = "RustDive",
                    fontSize = 22.sp,
                    fontWeight = FontWeight.Bold,
                    color = TextPrimary
                )
                val isReady = shizukuState is ShizukuState.Ready
                val dotColor = if (isReady) ReadyGreen else ErrorRed
                Surface(
                    shape = RoundedCornerShape(20.dp),
                    color = CardBg,
                    border = BorderStroke(1.dp, CardBorder),
                    modifier = Modifier
                        .clip(RoundedCornerShape(20.dp))
                        .clickable { onShizukuClick() }
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 5.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        Box(
                            modifier = Modifier
                                .size(7.dp)
                                .background(dotColor, CircleShape)
                        )
                        Text(
                            text = if (isReady) "Hazır" else "Bağlı değil",
                            color = if (isReady) Color(0xFF86EFAC) else Color(0xFFFCA5A5),
                            fontSize = 11.sp,
                            fontWeight = FontWeight.Medium
                        )
                    }
                }
            }

            IconButton(onClick = onOpenSettings) {
                Icon(
                    imageVector = Icons.Filled.Settings,
                    contentDescription = "Ayarlar",
                    tint = TextSecondary
                )
            }
        }

        HorizontalDivider(color = Color(0x12FFFFFF), thickness = 1.dp)

        // Main Chat / Welcome Area
        Box(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth()
        ) {
            if (messages.isEmpty() && !activeRun.isRunning && pendingQuestion == null) {
                WelcomeEmptyState(onChipClick = onSubmitCommand)
            } else {
                LazyColumn(
                    state = listState,
                    modifier = Modifier.fillMaxSize(),
                    contentPadding = PaddingValues(horizontal = 14.dp, vertical = 14.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp)
                ) {
                    items(messages, key = { it.id }) { msg ->
                        if (msg.role == ChatRole.USER) {
                            UserChatBubble(text = msg.text)
                        } else {
                            AssistantChatCard(
                                message = msg,
                                onCopy = { onCopyText(msg.text) }
                            )
                        }
                    }

                    if (pendingQuestion != null) {
                        item(key = "ask_user_card") {
                            InlineAskCard(
                                question = pendingQuestion,
                                askInput = askInput,
                                onAskInputChange = { askInput = it },
                                onReply = { r ->
                                    askInput = ""
                                    onAskReply(r)
                                },
                                onStop = {
                                    askInput = ""
                                    onStopAgent()
                                }
                            )
                        }
                    } else if (activeRun.isRunning) {
                        item(key = "active_run_bubble") {
                            LiveStatusBubble(activeRun = activeRun)
                        }
                    }
                }
            }
        }

        // Bottom Dock: Direct command bar + primary floating assistant capsule
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 14.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            Surface(
                shape = RoundedCornerShape(26.dp),
                color = CardBg,
                border = BorderStroke(1.dp, CardBorder),
                modifier = Modifier.fillMaxWidth()
            ) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = 16.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    BasicTextField(
                        value = inputText,
                        onValueChange = { inputText = it },
                        singleLine = true,
                        textStyle = TextStyle(color = TextPrimary, fontSize = 14.sp),
                        cursorBrush = SolidColor(AccentOrange),
                        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
                        keyboardActions = KeyboardActions(
                            onSend = {
                                val cmd = inputText.trim()
                                if (cmd.isNotEmpty() && !activeRun.isRunning) {
                                    inputText = ""
                                    onSubmitCommand(cmd)
                                }
                            }
                        ),
                        modifier = Modifier.weight(1f),
                        decorationBox = { inner ->
                            if (inputText.isEmpty()) {
                                Text(
                                    text = "RustDive'a komut yaz...",
                                    color = Color(0xFF64748B),
                                    fontSize = 14.sp,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis
                                )
                            }
                            inner()
                        }
                    )

                    if (activeRun.isRunning) {
                        Surface(
                            onClick = onStopAgent,
                            shape = CircleShape,
                            color = ErrorRed,
                            modifier = Modifier.size(38.dp)
                        ) {
                            Box(contentAlignment = Alignment.Center) {
                                Icon(
                                    imageVector = Icons.Filled.Stop,
                                    contentDescription = "Durdur",
                                    tint = Color.White,
                                    modifier = Modifier.size(18.dp)
                                )
                            }
                        }
                    } else {
                        val canSend = inputText.isNotBlank()
                        Surface(
                            onClick = {
                                val cmd = inputText.trim()
                                if (cmd.isNotEmpty()) {
                                    inputText = ""
                                    onSubmitCommand(cmd)
                                }
                            },
                            enabled = canSend,
                            shape = CircleShape,
                            color = if (canSend) AccentOrange else CardBgAlt,
                            modifier = Modifier.size(38.dp)
                        ) {
                            Box(contentAlignment = Alignment.Center) {
                                Icon(
                                    imageVector = Icons.AutoMirrored.Filled.Send,
                                    contentDescription = "Gönder",
                                    tint = if (canSend) AppBg else Color(0xFF64748B),
                                    modifier = Modifier.size(17.dp)
                                )
                            }
                        }
                    }
                }
            }

            Button(
                onClick = onToggleOverlay,
                colors = ButtonDefaults.buttonColors(
                    containerColor = if (overlayRunning) ErrorRed else AccentOrange,
                    contentColor = if (overlayRunning) Color.White else AppBg
                ),
                shape = RoundedCornerShape(25.dp),
                modifier = Modifier
                    .fillMaxWidth()
                    .height(50.dp)
            ) {
                Text(
                    text = if (overlayRunning) "Yüzen Asistanı Durdur" else "Yüzen Asistanı Başlat",
                    fontSize = 15.sp,
                    fontWeight = FontWeight.SemiBold
                )
            }
        }
    }
}

@Composable
private fun WelcomeEmptyState(onChipClick: (String) -> Unit) {
    val suggestions = listOf(
        "Satranç oyna",
        "Wi-Fi kapat",
        "Ekranı özetle",
        "Parlaklığı %50 yap"
    )
    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(horizontal = 24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center
    ) {
        Surface(
            shape = CircleShape,
            color = Color(0x1FF97316),
            border = BorderStroke(1.dp, Color(0x44F97316)),
            modifier = Modifier.size(56.dp)
        ) {
            Box(contentAlignment = Alignment.Center) {
                Icon(
                    imageVector = Icons.Filled.AutoAwesome,
                    contentDescription = null,
                    tint = AccentOrange,
                    modifier = Modifier.size(26.dp)
                )
            }
        }
        Spacer(modifier = Modifier.height(16.dp))
        Text(
            text = "Merhaba, ben RustDive",
            fontSize = 22.sp,
            fontWeight = FontWeight.Bold,
            color = TextPrimary,
            textAlign = TextAlign.Center
        )
        Spacer(modifier = Modifier.height(6.dp))
        Text(
            text = "BYOK · Shizuku · Yerel & Hızlı Asistan",
            fontSize = 13.sp,
            color = TextSecondary,
            textAlign = TextAlign.Center
        )
        Spacer(modifier = Modifier.height(26.dp))

        // Clean 2x2 quick-start chip grid
        Column(
            modifier = Modifier.fillMaxWidth(),
            verticalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            suggestions.chunked(2).forEach { pair ->
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(10.dp)
                ) {
                    pair.forEach { label ->
                        Surface(
                            onClick = { onChipClick(label) },
                            shape = RoundedCornerShape(16.dp),
                            color = CardBg,
                            border = BorderStroke(1.dp, CardBorder),
                            modifier = Modifier.weight(1f)
                        ) {
                            Text(
                                text = label,
                                color = Color(0xFFE2E8F0),
                                fontSize = 13.sp,
                                fontWeight = FontWeight.Medium,
                                textAlign = TextAlign.Center,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.padding(horizontal = 12.dp, vertical = 14.dp)
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun UserChatBubble(text: String) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.End
    ) {
        Surface(
            shape = RoundedCornerShape(
                topStart = 20.dp,
                topEnd = 20.dp,
                bottomStart = 20.dp,
                bottomEnd = 6.dp
            ),
            color = UserBubbleColor,
            modifier = Modifier.widthIn(max = 290.dp)
        ) {
            Text(
                text = text,
                color = TextPrimary,
                fontSize = 14.sp,
                lineHeight = 20.sp,
                modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp)
            )
        }
    }
}

@Composable
private fun AssistantChatCard(
    message: ChatMessage,
    onCopy: () -> Unit
) {
    var copied by remember(message.id) { mutableStateOf(false) }
    LaunchedEffect(copied) {
        if (copied) {
            delay(1500)
            copied = false
        }
    }

    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.Start
    ) {
        Surface(
            shape = RoundedCornerShape(
                topStart = 20.dp,
                topEnd = 20.dp,
                bottomStart = 6.dp,
                bottomEnd = 20.dp
            ),
            color = CardBg,
            border = BorderStroke(
                1.dp,
                if (message.isError) Color(0x66EF4444) else CardBorder
            ),
            modifier = Modifier.widthIn(max = 320.dp)
        ) {
            Column(modifier = Modifier.padding(14.dp)) {
                Text(
                    text = message.text,
                    color = if (message.isError) Color(0xFFFCA5A5) else TextPrimary,
                    fontSize = 14.sp,
                    lineHeight = 21.sp
                )
                Spacer(modifier = Modifier.height(10.dp))
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween
                ) {
                    if (message.usageBadge.isNotBlank()) {
                        AppTokenBadge(
                            badge = message.usageBadge,
                            handledLocally = message.handledLocally
                        )
                    } else {
                        Spacer(modifier = Modifier.width(1.dp))
                    }
                    Surface(
                        onClick = {
                            onCopy()
                            copied = true
                        },
                        shape = CircleShape,
                        color = CardBgAlt,
                        modifier = Modifier.size(30.dp)
                    ) {
                        Box(contentAlignment = Alignment.Center) {
                            Icon(
                                imageVector = if (copied) Icons.Filled.Check else Icons.Filled.ContentCopy,
                                contentDescription = "Kopyala",
                                tint = if (copied) ReadyGreen else TextSecondary,
                                modifier = Modifier.size(15.dp)
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun LiveStatusBubble(activeRun: ActiveRunState) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.Start
    ) {
        Surface(
            shape = RoundedCornerShape(
                topStart = 20.dp,
                topEnd = 20.dp,
                bottomStart = 6.dp,
                bottomEnd = 20.dp
            ),
            color = CardBg,
            border = BorderStroke(1.dp, CardBorder),
            modifier = Modifier.widthIn(max = 310.dp)
        ) {
            Column(
                modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    Box(
                        modifier = Modifier
                            .size(8.dp)
                            .background(AccentOrange, CircleShape)
                    )
                    Text(
                        text = if (activeRun.step > 0) {
                            "Adım ${activeRun.step} · ${activeRun.statusText}"
                        } else {
                            activeRun.statusText.ifBlank { "Çalışıyor..." }
                        },
                        color = TextPrimary,
                        fontSize = 14.sp,
                        lineHeight = 20.sp
                    )
                }
                if (activeRun.usageBadge.isNotBlank()) {
                    AppTokenBadge(
                        badge = activeRun.usageBadge,
                        handledLocally = activeRun.handledLocally
                    )
                }
            }
        }
    }
}

@Composable
private fun InlineAskCard(
    question: String,
    askInput: String,
    onAskInputChange: (String) -> Unit,
    onReply: (String) -> Unit,
    onStop: () -> Unit
) {
    Surface(
        shape = RoundedCornerShape(20.dp),
        color = CardBg,
        border = BorderStroke(1.dp, Color(0x66F97316)),
        modifier = Modifier.fillMaxWidth()
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            Text(
                text = question,
                color = TextPrimary,
                fontSize = 14.sp,
                lineHeight = 20.sp,
                fontWeight = FontWeight.Medium
            )
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(
                    onClick = { onReply("Evet") },
                    colors = ButtonDefaults.buttonColors(containerColor = ReadyGreen),
                    modifier = Modifier.weight(1f)
                ) {
                    Text("Evet", fontSize = 12.sp, color = AppBg)
                }
                OutlinedButton(
                    onClick = { onReply("Hayır") },
                    modifier = Modifier.weight(1f)
                ) {
                    Text("Hayır", fontSize = 12.sp, color = Color(0xFFFCA5A5))
                }
                Button(
                    onClick = onStop,
                    colors = ButtonDefaults.buttonColors(containerColor = ErrorRed)
                ) {
                    Text("Durdur", fontSize = 12.sp)
                }
            }
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier
                    .fillMaxWidth()
                    .background(CardBgAlt, RoundedCornerShape(16.dp))
                    .padding(horizontal = 12.dp, vertical = 8.dp)
            ) {
                BasicTextField(
                    value = askInput,
                    onValueChange = onAskInputChange,
                    singleLine = true,
                    textStyle = TextStyle(color = TextPrimary, fontSize = 13.sp),
                    cursorBrush = SolidColor(AccentOrange),
                    modifier = Modifier.weight(1f),
                    decorationBox = { inner ->
                        if (askInput.isEmpty()) {
                            Text("Özel yanıt yazın...", color = Color(0xFF64748B), fontSize = 13.sp)
                        }
                        inner()
                    }
                )
                Surface(
                    onClick = { onReply(askInput.trim()) },
                    shape = CircleShape,
                    color = AccentOrange,
                    modifier = Modifier.size(30.dp)
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Filled.Send,
                            contentDescription = "Yanıtla",
                            tint = AppBg,
                            modifier = Modifier.size(15.dp)
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun AppTokenBadge(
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

@Composable
private fun SettingsScreen(
    config: AppConfig,
    onConfigChange: (AppConfig) -> Unit,
    onSaveConfig: (AppConfig) -> Unit,
    banner: String?,
    onBannerChange: (String?) -> Unit,
    coreVersion: String,
    shizukuState: ShizukuState,
    hasOverlay: Boolean,
    hasMic: Boolean,
    onRequestOverlay: () -> Unit,
    onRequestMic: () -> Unit,
    onBack: () -> Unit
) {
    var showGeminiKey by remember { mutableStateOf(false) }
    var showDeepSeekKey by remember { mutableStateOf(false) }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(AppBg)
            .statusBarsPadding()
            .navigationBarsPadding()
            .imePadding()
    ) {
        // Settings Top Bar
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 8.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = onBack) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Filled.ArrowBack,
                        contentDescription = "Geri",
                        tint = TextPrimary
                    )
                }
                Text(
                    text = "Ayarlar",
                    fontSize = 20.sp,
                    fontWeight = FontWeight.Bold,
                    color = TextPrimary
                )
            }
            Surface(
                shape = RoundedCornerShape(10.dp),
                color = CardBgAlt,
                modifier = Modifier.padding(end = 10.dp)
            ) {
                Text(
                    text = coreVersion,
                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 5.dp),
                    fontSize = 11.sp,
                    color = AccentBlue
                )
            }
        }

        HorizontalDivider(color = Color(0x12FFFFFF), thickness = 1.dp)

        Column(
            modifier = Modifier
                .weight(1f)
                .verticalScroll(rememberScrollState())
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp)
        ) {
            banner?.let { msg ->
                Surface(
                    shape = RoundedCornerShape(12.dp),
                    color = Color(0x1F22C55E),
                    border = BorderStroke(1.dp, Color(0x4422C55E)),
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Text(
                        text = msg,
                        color = Color(0xFF86EFAC),
                        fontSize = 12.sp,
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp)
                    )
                }
            }

            // Provider & BYOK Credentials
            SettingsSectionCard(title = "Sağlayıcı Seçimi (Manuel)") {
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    FilterChip(
                        selected = config.activeProvider == AppConfig.PROVIDER_GEMINI,
                        onClick = {
                            val updated = config.copy(activeProvider = AppConfig.PROVIDER_GEMINI)
                            onSaveConfig(updated)
                        },
                        label = { Text("Gemini") }
                    )
                    FilterChip(
                        selected = config.activeProvider == AppConfig.PROVIDER_DEEPSEEK,
                        onClick = {
                            val updated = config.copy(activeProvider = AppConfig.PROVIDER_DEEPSEEK)
                            onSaveConfig(updated)
                        },
                        label = { Text("DeepSeek") }
                    )
                }

                Spacer(modifier = Modifier.height(4.dp))

                Text(
                    text = "Gemini",
                    fontSize = 13.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = if (config.activeProvider == AppConfig.PROVIDER_GEMINI) AccentOrange else TextSecondary
                )
                OutlinedTextField(
                    value = config.geminiApiKey,
                    onValueChange = { onConfigChange(config.copy(geminiApiKey = it)) },
                    label = { Text("Gemini API Key") },
                    singleLine = true,
                    visualTransformation = if (showGeminiKey) VisualTransformation.None else PasswordVisualTransformation(),
                    trailingIcon = {
                        IconButton(onClick = { showGeminiKey = !showGeminiKey }) {
                            Icon(
                                imageVector = if (showGeminiKey) Icons.Filled.VisibilityOff else Icons.Filled.Visibility,
                                contentDescription = "Anahtarı göster/gizle"
                            )
                        }
                    },
                    modifier = Modifier.fillMaxWidth()
                )
                OutlinedTextField(
                    value = config.geminiModelId,
                    onValueChange = { onConfigChange(config.copy(geminiModelId = it)) },
                    label = { Text("Gemini Model ID (örn. gemini-2.5-flash-lite)") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth()
                )

                Spacer(modifier = Modifier.height(6.dp))

                Text(
                    text = "DeepSeek",
                    fontSize = 13.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = if (config.activeProvider == AppConfig.PROVIDER_DEEPSEEK) AccentOrange else TextSecondary
                )
                OutlinedTextField(
                    value = config.deepseekApiKey,
                    onValueChange = { onConfigChange(config.copy(deepseekApiKey = it)) },
                    label = { Text("DeepSeek API Key") },
                    singleLine = true,
                    visualTransformation = if (showDeepSeekKey) VisualTransformation.None else PasswordVisualTransformation(),
                    trailingIcon = {
                        IconButton(onClick = { showDeepSeekKey = !showDeepSeekKey }) {
                            Icon(
                                imageVector = if (showDeepSeekKey) Icons.Filled.VisibilityOff else Icons.Filled.Visibility,
                                contentDescription = "Anahtarı göster/gizle"
                            )
                        }
                    },
                    modifier = Modifier.fillMaxWidth()
                )
                OutlinedTextField(
                    value = config.deepseekModelId,
                    onValueChange = { onConfigChange(config.copy(deepseekModelId = it)) },
                    label = { Text("DeepSeek Model ID (örn. deepseek-chat)") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth()
                )
            }

            // Voice & Agent Step Limit
            SettingsSectionCard(title = "Asistan Ayarları") {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Text("STT Dili", fontSize = 13.sp, color = Color(0xFFCBD5E1))
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        FilterChip(
                            selected = config.sttLocale == AppConfig.DEFAULT_STT_LOCALE,
                            onClick = { onSaveConfig(config.copy(sttLocale = AppConfig.DEFAULT_STT_LOCALE)) },
                            label = { Text("TR") }
                        )
                        FilterChip(
                            selected = config.sttLocale == AppConfig.EN_STT_LOCALE,
                            onClick = { onSaveConfig(config.copy(sttLocale = AppConfig.EN_STT_LOCALE)) },
                            label = { Text("EN") }
                        )
                    }
                }

                Spacer(modifier = Modifier.height(4.dp))

                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Text("Maksimum Adım", fontSize = 13.sp, color = Color(0xFFCBD5E1))
                    Text(
                        text = "${config.maxSteps}",
                        fontSize = 14.sp,
                        fontWeight = FontWeight.Bold,
                        color = AccentOrange
                    )
                }
                Slider(
                    value = config.maxSteps.coerceIn(AppConfig.MIN_MAX_STEPS, AppConfig.MAX_MAX_STEPS).toFloat(),
                    onValueChange = { v ->
                        onConfigChange(
                            config.copy(
                                maxSteps = v.roundToInt().coerceIn(AppConfig.MIN_MAX_STEPS, AppConfig.MAX_MAX_STEPS)
                            )
                        )
                    },
                    valueRange = AppConfig.MIN_MAX_STEPS.toFloat()..AppConfig.MAX_MAX_STEPS.toFloat(),
                    steps = AppConfig.MAX_MAX_STEPS - AppConfig.MIN_MAX_STEPS - 1,
                    colors = SliderDefaults.colors(
                        thumbColor = AccentOrange,
                        activeTrackColor = AccentOrange
                    ),
                    modifier = Modifier.fillMaxWidth()
                )
            }

            // Permissions & Shizuku
            SettingsSectionCard(title = "İzinler ve Shizuku") {
                PermissionRow(
                    label = shizukuState.label(),
                    ok = shizukuState is ShizukuState.Ready,
                    actionLabel = when (shizukuState) {
                        is ShizukuState.Ready -> "Yenile"
                        ShizukuState.PermissionRequired -> "İzin Ver"
                        else -> "Bağlan"
                    },
                    onAction = {
                        when (shizukuState) {
                            ShizukuState.PermissionRequired -> ShizukuExecutor.requestPermission()
                            else -> ShizukuExecutor.refreshState()
                        }
                    }
                )
                PermissionRow(
                    label = if (hasOverlay) "Ekran üstü izni açık" else "Ekran üstü (Overlay) izni gerekli",
                    ok = hasOverlay,
                    actionLabel = "Ayar",
                    onAction = onRequestOverlay
                )
                PermissionRow(
                    label = if (hasMic) "Mikrofon (ücretsiz STT) açık" else "Mikrofon izni gerekli",
                    ok = hasMic,
                    actionLabel = "İzin",
                    onAction = onRequestMic
                )
            }

            Button(
                onClick = {
                    onSaveConfig(config)
                    onBannerChange("Ayarlar şifreli olarak kaydedildi.")
                },
                colors = ButtonDefaults.buttonColors(containerColor = AccentOrange, contentColor = AppBg),
                shape = RoundedCornerShape(14.dp),
                modifier = Modifier
                    .fillMaxWidth()
                    .height(48.dp)
            ) {
                Text("Ayarları Kaydet", fontWeight = FontWeight.SemiBold, fontSize = 15.sp)
            }

            OutlinedButton(
                onClick = {
                    ConversationStore.clear()
                    onBannerChange("Sohbet geçmişi temizlendi.")
                },
                border = BorderStroke(1.dp, CardBorder),
                shape = RoundedCornerShape(14.dp),
                modifier = Modifier
                    .fillMaxWidth()
                    .height(46.dp)
            ) {
                Icon(
                    imageVector = Icons.Filled.DeleteOutline,
                    contentDescription = null,
                    tint = TextSecondary,
                    modifier = Modifier.size(18.dp)
                )
                Spacer(modifier = Modifier.width(8.dp))
                Text("Sohbet Geçmişini Temizle", color = Color(0xFFCBD5E1), fontSize = 14.sp)
            }
        }
    }
}

@Composable
private fun SettingsSectionCard(
    title: String,
    content: @Composable () -> Unit
) {
    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(18.dp),
        color = CardBg,
        border = BorderStroke(1.dp, CardBorder)
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            Text(
                text = title,
                fontSize = 14.sp,
                fontWeight = FontWeight.SemiBold,
                color = TextPrimary
            )
            content()
        }
    }
}

@Composable
private fun PermissionRow(
    label: String,
    ok: Boolean,
    actionLabel: String,
    onAction: () -> Unit
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically
    ) {
        Text(
            text = (if (ok) "● " else "○ ") + label,
            fontSize = 13.sp,
            color = if (ok) Color(0xFF4ADE80) else Color(0xFFFBBF24),
            modifier = Modifier.weight(1f)
        )
        Spacer(modifier = Modifier.width(8.dp))
        TextButton(onClick = onAction) {
            Text(actionLabel, fontSize = 12.sp, color = AccentBlue)
        }
    }
}
