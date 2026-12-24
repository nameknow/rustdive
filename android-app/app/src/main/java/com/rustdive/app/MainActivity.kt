package com.rustdive.app

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Visibility
import androidx.compose.material.icons.filled.VisibilityOff
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner

private val RustDiveColors = darkColorScheme(
    primary = Color(0xFFF97316),
    onPrimary = Color(0xFF0B0F14),
    secondary = Color(0xFF38BDF8),
    background = Color(0xFF0B0F14),
    surface = Color(0xFF141B23),
    surfaceVariant = Color(0xFF1C2530),
    onBackground = Color(0xFFF1F5F9),
    onSurface = Color(0xFFF1F5F9),
    error = Color(0xFFEF4444)
)

class MainActivity : ComponentActivity() {
    private lateinit var configStore: ConfigStore

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        configStore = ConfigStore(this)
        ShizukuExecutor.init(this)

        setContent {
            MaterialTheme(colorScheme = RustDiveColors) {
                Surface(
                    modifier = Modifier.fillMaxSize(),
                    color = MaterialTheme.colorScheme.background
                ) {
                    RustDiveSettingsScreen(configStore = configStore)
                }
            }
        }
    }

    override fun onResume() {
        super.onResume()
        ShizukuExecutor.refreshState()
    }
}

@Composable
private fun RustDiveSettingsScreen(configStore: ConfigStore) {
    val context = LocalContext.current
    val shizukuState by ShizukuExecutor.state.collectAsState()
    val overlayRunning by OverlayService.isRunning.collectAsState()

    var config by remember { mutableStateOf(configStore.load()) }
    var showGeminiKey by remember { mutableStateOf(false) }
    var showDeepSeekKey by remember { mutableStateOf(false) }
    var savedBanner by remember { mutableStateOf<String?>(null) }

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

    LaunchedEffect(overlayRunning) {
        hasOverlay = Settings.canDrawOverlays(context)
        hasMic = ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO) ==
            PackageManager.PERMISSION_GRANTED
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(20.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp)
    ) {
        // Header
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically
        ) {
            Column {
                Text(
                    text = "RustDive",
                    fontSize = 28.sp,
                    fontWeight = FontWeight.Bold,
                    color = MaterialTheme.colorScheme.onBackground
                )
                Text(
                    text = "BYOK • Shizuku • Arka plan otomasyonu yok",
                    fontSize = 12.sp,
                    color = Color(0xFF94A3B8)
                )
            }
            Surface(
                shape = RoundedCornerShape(10.dp),
                color = MaterialTheme.colorScheme.surfaceVariant
            ) {
                Text(
                    text = coreVersion,
                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                    fontSize = 11.sp,
                    color = MaterialTheme.colorScheme.secondary
                )
            }
        }

        // Permissions & Shizuku Status Card
        SectionCard(title = "İzinler ve Shizuku") {
            StatusRow(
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
            StatusRow(
                label = if (hasOverlay) "Ekran üstü izni açık" else "Ekran üstü (Overlay) izni gerekli",
                ok = hasOverlay,
                actionLabel = "Ayar",
                onAction = {
                    val intent = Intent(
                        Settings.ACTION_MANAGE_OVERLAY_PERMISSION,
                        Uri.parse("package:${context.packageName}")
                    )
                    context.startActivity(intent)
                }
            )
            StatusRow(
                label = if (hasMic) "Mikrofon (ücretsiz STT) açık" else "Mikrofon izni gerekli",
                ok = hasMic,
                actionLabel = "İzin",
                onAction = {
                    val perms = buildList {
                        add(Manifest.permission.RECORD_AUDIO)
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                            add(Manifest.permission.POST_NOTIFICATIONS)
                        }
                    }
                    micLauncher.launch(perms.toTypedArray())
                }
            )
        }

        // Provider Selector & Independent Credentials Card
        SectionCard(title = "Aktif Sağlayıcı (Manuel Seçim)") {
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                FilterChip(
                    selected = config.activeProvider == AppConfig.PROVIDER_GEMINI,
                    onClick = {
                        config = config.copy(activeProvider = AppConfig.PROVIDER_GEMINI)
                        configStore.save(config)
                    },
                    label = { Text("Gemini") }
                )
                FilterChip(
                    selected = config.activeProvider == AppConfig.PROVIDER_DEEPSEEK,
                    onClick = {
                        config = config.copy(activeProvider = AppConfig.PROVIDER_DEEPSEEK)
                        configStore.save(config)
                    },
                    label = { Text("DeepSeek") }
                )
            }

            Spacer(modifier = Modifier.height(6.dp))

            Text(
                text = "Gemini",
                fontSize = 13.sp,
                fontWeight = FontWeight.SemiBold,
                color = if (config.activeProvider == AppConfig.PROVIDER_GEMINI)
                    MaterialTheme.colorScheme.primary else Color(0xFF94A3B8)
            )
            OutlinedTextField(
                value = config.geminiApiKey,
                onValueChange = { config = config.copy(geminiApiKey = it) },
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
                onValueChange = { config = config.copy(geminiModelId = it) },
                label = { Text("Gemini Model ID (örn. gemini-2.5-flash-lite)") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth()
            )

            Spacer(modifier = Modifier.height(8.dp))

            Text(
                text = "DeepSeek",
                fontSize = 13.sp,
                fontWeight = FontWeight.SemiBold,
                color = if (config.activeProvider == AppConfig.PROVIDER_DEEPSEEK)
                    MaterialTheme.colorScheme.primary else Color(0xFF94A3B8)
            )
            OutlinedTextField(
                value = config.deepseekApiKey,
                onValueChange = { config = config.copy(deepseekApiKey = it) },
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
                onValueChange = { config = config.copy(deepseekModelId = it) },
                label = { Text("DeepSeek Model ID (örn. deepseek-chat)") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth()
            )

            Spacer(modifier = Modifier.height(6.dp))

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically
            ) {
                Text("STT Dili", fontSize = 13.sp, color = Color(0xFFCBD5E1))
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    FilterChip(
                        selected = config.sttLocale == AppConfig.DEFAULT_STT_LOCALE,
                        onClick = {
                            config = config.copy(sttLocale = AppConfig.DEFAULT_STT_LOCALE)
                            configStore.save(config)
                        },
                        label = { Text("TR") }
                    )
                    FilterChip(
                        selected = config.sttLocale == AppConfig.EN_STT_LOCALE,
                        onClick = {
                            config = config.copy(sttLocale = AppConfig.EN_STT_LOCALE)
                            configStore.save(config)
                        },
                        label = { Text("EN") }
                    )
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically
            ) {
                Text("Max Adım: ${config.maxSteps}", fontSize = 13.sp, color = Color(0xFFCBD5E1))
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedButton(onClick = {
                        config = config.copy(maxSteps = (config.maxSteps - 5).coerceAtLeast(AppConfig.MIN_MAX_STEPS))
                    }) { Text("-5") }
                    OutlinedButton(onClick = {
                        config = config.copy(maxSteps = (config.maxSteps + 5).coerceAtMost(AppConfig.MAX_MAX_STEPS))
                    }) { Text("+5") }
                }
            }

            Button(
                onClick = {
                    configStore.save(config)
                    savedBanner = "Ayarlar şifreli olarak kaydedildi."
                },
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(12.dp)
            ) {
                Text("Ayarları Kaydet")
            }

            savedBanner?.let { msg ->
                Text(msg, fontSize = 12.sp, color = Color(0xFF4ADE80))
            }
        }

        // Start / Stop Overlay Bar
        val canStart = hasOverlay &&
            config.activeApiKey().isNotBlank() &&
            config.activeModelId().isNotBlank()

        Button(
            onClick = {
                configStore.save(config)
                val svcIntent = Intent(context, OverlayService::class.java)
                if (overlayRunning) {
                    context.stopService(svcIntent)
                } else {
                    if (!Settings.canDrawOverlays(context)) {
                        savedBanner = "Önce ekran üstü (Overlay) iznini açın."
                        return@Button
                    }
                    ContextCompat.startForegroundService(context, svcIntent)
                }
            },
            enabled = overlayRunning || canStart,
            colors = ButtonDefaults.buttonColors(
                containerColor = if (overlayRunning) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary
            ),
            modifier = Modifier
                .fillMaxWidth()
                .height(52.dp),
            shape = RoundedCornerShape(14.dp)
        ) {
            Text(
                text = if (overlayRunning) "Yüzen Çubuğu Kapat" else "Yüzen Çubuğu Başlat",
                fontWeight = FontWeight.SemiBold,
                fontSize = 15.sp
            )
        }
    }
}

@Composable
private fun SectionCard(
    title: String,
    content: @Composable () -> Unit
) {
    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(16.dp),
        color = MaterialTheme.colorScheme.surface,
        border = BorderStroke(1.dp, Color(0xFF243040))
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            Text(
                text = title,
                fontSize = 14.sp,
                fontWeight = FontWeight.SemiBold,
                color = MaterialTheme.colorScheme.onSurface
            )
            content()
        }
    }
}

@Composable
private fun StatusRow(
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
            Text(actionLabel, fontSize = 12.sp)
        }
    }
}
