package com.rustdive.app

import android.content.ClipData
import android.content.ClipboardManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.content.pm.PackageManager
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.ParcelFileDescriptor
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import rikka.shizuku.Shizuku
import java.io.ByteArrayOutputStream
import java.util.Locale
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

sealed class ShizukuState {
    data object NotInstalled : ShizukuState()
    data object NotRunning : ShizukuState()
    data object PermissionRequired : ShizukuState()
    data object Connecting : ShizukuState()
    data class Ready(val uid: Int) : ShizukuState()
    data class Error(val message: String) : ShizukuState()

    fun label(): String = when (this) {
        NotInstalled -> "Shizuku kurulu değil"
        NotRunning -> "Shizuku çalışmıyor"
        PermissionRequired -> "Shizuku izni gerekli"
        Connecting -> "Shizuku bağlanıyor..."
        is Ready -> "Shizuku hazır (UID $uid)"
        is Error -> "Hata: $message"
    }
}

object ShizukuExecutor : RustBridge.DeviceExecutorCallback {
    private const val SHIZUKU_PACKAGE = "moe.shizuku.privileged.api"
    private const val PERMISSION_REQUEST_CODE = 4201
    private const val KEYCODE_PASTE = 279

    private val _state = MutableStateFlow<ShizukuState>(ShizukuState.NotRunning)
    val state: StateFlow<ShizukuState> = _state.asStateFlow()

    @Volatile
    private var appContext: Context? = null

    @Volatile
    private var shellService: IShizukuShellService? = null

    @Volatile
    private var listenersRegistered = false

    @Volatile
    private var askUserHandler: ((String) -> String)? = null

    @Volatile
    private var cachedInstalledApps: List<Pair<String, String>>? = null

    private val mainHandler = Handler(Looper.getMainLooper())

    private val userServiceConnection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName?, service: IBinder?) {
            if (service != null && service.pingBinder()) {
                shellService = IShizukuShellService.Stub.asInterface(service)
                val uid = try {
                    Shizuku.getUid()
                } catch (_: Throwable) {
                    -1
                }
                _state.value = ShizukuState.Ready(uid)
            } else {
                _state.value = ShizukuState.Error("UserService binder geçersiz")
            }
        }

        override fun onServiceDisconnected(name: ComponentName?) {
            shellService = null
            refreshState()
        }
    }

    private val binderReceivedListener = Shizuku.OnBinderReceivedListener {
        refreshState()
    }

    private val binderDeadListener = Shizuku.OnBinderDeadListener {
        shellService = null
        refreshState()
    }

    private val permissionResultListener = Shizuku.OnRequestPermissionResultListener { requestCode, grantResult ->
        if (requestCode == PERMISSION_REQUEST_CODE) {
            if (grantResult == PackageManager.PERMISSION_GRANTED) {
                bindUserService()
            } else {
                _state.value = ShizukuState.PermissionRequired
            }
        }
    }

    fun init(context: Context) {
        appContext = context.applicationContext
        if (!listenersRegistered) {
            Shizuku.addBinderReceivedListenerSticky(binderReceivedListener)
            Shizuku.addBinderDeadListener(binderDeadListener)
            Shizuku.addRequestPermissionResultListener(permissionResultListener)
            listenersRegistered = true
        }
        refreshState()
    }

    fun setAskUserHandler(handler: ((String) -> String)?) {
        askUserHandler = handler
    }

    fun refreshState() {
        val ctx = appContext ?: return
        if (!isShizukuInstalled(ctx)) {
            _state.value = ShizukuState.NotInstalled
            return
        }
        val alive = try {
            Shizuku.pingBinder()
        } catch (_: Throwable) {
            false
        }
        if (!alive) {
            shellService = null
            _state.value = ShizukuState.NotRunning
            return
        }
        val granted = try {
            Shizuku.checkSelfPermission() == PackageManager.PERMISSION_GRANTED
        } catch (_: Throwable) {
            false
        }
        if (!granted) {
            _state.value = ShizukuState.PermissionRequired
            return
        }
        val current = shellService
        if (current != null && current.asBinder().pingBinder()) {
            val uid = try {
                Shizuku.getUid()
            } catch (_: Throwable) {
                -1
            }
            _state.value = ShizukuState.Ready(uid)
        } else {
            bindUserService()
        }
    }

    fun requestPermission() {
        val ctx = appContext ?: return
        if (!isShizukuInstalled(ctx)) {
            _state.value = ShizukuState.NotInstalled
            return
        }
        try {
            if (!Shizuku.pingBinder()) {
                _state.value = ShizukuState.NotRunning
                return
            }
            if (Shizuku.checkSelfPermission() == PackageManager.PERMISSION_GRANTED) {
                bindUserService()
            } else {
                Shizuku.requestPermission(PERMISSION_REQUEST_CODE)
            }
        } catch (e: Throwable) {
            _state.value = ShizukuState.Error(e.message ?: "Shizuku izin isteği başarısız")
        }
    }

    private fun buildServiceArgs(ctx: Context): Shizuku.UserServiceArgs {
        return Shizuku.UserServiceArgs(
            ComponentName(ctx.packageName, ShizukuShellService::class.java.name)
        )
            .daemon(false)
            .processNameSuffix("shizuku_shell")
            .debuggable(BuildConfig.DEBUG)
            .version(BuildConfig.VERSION_CODE)
            .tag("rustdive_shell")
    }

    fun bindUserService() {
        val ctx = appContext ?: return
        try {
            if (!Shizuku.pingBinder()) {
                _state.value = ShizukuState.NotRunning
                return
            }
            if (Shizuku.checkSelfPermission() != PackageManager.PERMISSION_GRANTED) {
                _state.value = ShizukuState.PermissionRequired
                return
            }
            _state.value = ShizukuState.Connecting
            Shizuku.bindUserService(buildServiceArgs(ctx), userServiceConnection)
        } catch (e: Throwable) {
            _state.value = ShizukuState.Error(e.message ?: "UserService bağlantısı başarısız")
        }
    }

    fun isReady(): Boolean {
        val svc = shellService
        return svc != null && svc.asBinder().pingBinder()
    }

    private fun requireService(): IShizukuShellService {
        val svc = shellService
        if (svc != null && svc.asBinder().pingBinder()) {
            return svc
        }
        bindUserService()
        val deadline = System.currentTimeMillis() + 3000L
        while (System.currentTimeMillis() < deadline) {
            val s = shellService
            if (s != null && s.asBinder().pingBinder()) {
                return s
            }
            Thread.sleep(100)
        }
        throw IllegalStateException("Shizuku UserService bağlı değil. Lütfen Shizuku uygulamasını başlatıp izin verin.")
    }

    private fun execStreamBytes(command: String, maxBytes: Int = 16 * 1024 * 1024): ByteArray {
        val svc = requireService()
        val pfd = svc.execStream(command)
        return ParcelFileDescriptor.AutoCloseInputStream(pfd).use { input ->
            val out = ByteArrayOutputStream()
            val buf = ByteArray(8192)
            var total = 0
            while (total < maxBytes) {
                val n = input.read(buf, 0, minOf(buf.size, maxBytes - total))
                if (n == -1) break
                out.write(buf, 0, n)
                total += n
            }
            out.toByteArray()
        }
    }

    private fun isShizukuInstalled(ctx: Context): Boolean {
        return try {
            ctx.packageManager.getPackageInfo(SHIZUKU_PACKAGE, 0)
            true
        } catch (_: Throwable) {
            false
        }
    }

    override fun getForegroundApp(): String {
        val out = runShell(
            "dumpsys activity activities | grep -E 'mResumedActivity|topResumedActivity' | head -n 2"
        )
        val parsed = extractComponentName(out)
        if (parsed.isNotEmpty()) return parsed
        val fallback = runShell(
            "dumpsys window | grep -E 'mCurrentFocus|mFocusedApp' | head -n 2"
        )
        val parsedFallback = extractComponentName(fallback)
        return if (parsedFallback.isNotEmpty()) parsedFallback else "bilinmiyor"
    }

    private fun extractComponentName(raw: String): String {
        val regex = Regex("""([a-zA-Z0-9_]+(?:\.[a-zA-Z0-9_]+)+/\.?[a-zA-Z0-9_.$]+)""")
        return regex.find(raw)?.groupValues?.get(1) ?: ""
    }

    override fun dumpUiXml(): String {
        val streamed = execStreamBytes("uiautomator dump /dev/tty 2>/dev/null")
            .toString(Charsets.UTF_8)
        if (streamed.contains("<hierarchy")) {
            return streamed
        }
        val tmpPath = "/data/local/tmp/rustdive_ui.xml"
        val fallback = execStreamBytes("uiautomator dump $tmpPath >/dev/null 2>&1 && cat $tmpPath")
            .toString(Charsets.UTF_8)
        if (!fallback.contains("<hierarchy")) {
            throw IllegalStateException("UI ağacı okunamadı (uiautomator boş döndü).")
        }
        return fallback
    }

    override fun takeScreenshotPng(): ByteArray {
        val bytes = execStreamBytes("screencap -p")
        if (bytes.size < 8) {
            throw IllegalStateException("Ekran görüntüsü alınamadı (çıktı çok kısa).")
        }
        return bytes
    }

    override fun tap(x: Int, y: Int): String {
        runShell("input tap $x $y")
        return "Tıklandı ($x,$y)"
    }

    override fun longPress(x: Int, y: Int, ms: Int): String {
        val dur = ms.coerceIn(200, 5000)
        runShell("input swipe $x $y $x $y $dur")
        return "Uzun basıldı ($x,$y, ${dur}ms)"
    }

    override fun swipe(x1: Int, y1: Int, x2: Int, y2: Int, ms: Int): String {
        val dur = ms.coerceIn(50, 5000)
        runShell("input swipe $x1 $y1 $x2 $y2 $dur")
        return "Kaydırıldı ($x1,$y1 -> $x2,$y2)"
    }

    override fun typeText(text: String): String {
        if (!TextInputHelper.requiresClipboardPaste(text)) {
            runShell("input text $text")
            return "Yazıldı"
        }
        val ctx = appContext ?: throw IllegalStateException("Context yok")
        val latch = CountDownLatch(1)
        var clipError: String? = null
        mainHandler.post {
            try {
                val cm = ctx.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                cm.setPrimaryClip(ClipData.newPlainText("rustdive", text))
            } catch (e: Exception) {
                clipError = e.message ?: "Pano erişim hatası"
            } finally {
                latch.countDown()
            }
        }
        latch.await(2, TimeUnit.SECONDS)
        if (clipError != null) {
            throw IllegalStateException("Pano hatası: $clipError")
        }
        Thread.sleep(80)
        runShell("input keyevent $KEYCODE_PASTE")
        return "Yapıştırıldı (UTF-8 güvenli)"
    }

    override fun pressKey(keycode: Int): String {
        runShell("input keyevent $keycode")
        return "Tuş basıldı ($keycode)"
    }

    override fun openApp(packageOrName: String): String {
        val target = packageOrName.trim()
        if (target.isEmpty()) throw IllegalArgumentException("Uygulama adı boş.")

        val pkg = if (target.contains('.') && !target.contains(' ')) {
            target
        } else {
            resolvePackageByLabel(target) ?: target
        }

        val escapedPkg = TextInputHelper.shellEscapeSingleQuoted(pkg)
        val monkeyOut = runShell("monkey -p $escapedPkg -c android.intent.category.LAUNCHER 1 2>&1")
        if (monkeyOut.contains("Events injected: 1")) {
            return "Açıldı: $pkg"
        }
        val resolveOut = runShell("cmd package resolve-activity --brief -c android.intent.category.LAUNCHER $escapedPkg | tail -n 1").trim()
        if (resolveOut.contains('/')) {
            val escapedComp = TextInputHelper.shellEscapeSingleQuoted(resolveOut)
            val amOut = runShell("am start -n $escapedComp 2>&1")
            if (!amOut.contains("Error")) {
                return "Açıldı: $pkg"
            }
        }
        throw IllegalStateException("Uygulama açılamadı: $target ($monkeyOut)")
    }

    fun getInstalledLauncherApps(forceRefresh: Boolean = false): List<Pair<String, String>> {
        if (!forceRefresh) {
            cachedInstalledApps?.let { return it }
        }
        val ctx = appContext ?: return emptyList()
        val pm = ctx.packageManager
        val tr = Locale("tr", "TR")
        val intent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
        val seen = LinkedHashSet<String>()
        val result = ArrayList<Pair<String, String>>()

        val resolved = try {
            pm.queryIntentActivities(intent, 0)
        } catch (_: Throwable) {
            emptyList()
        }

        for (info in resolved) {
            val pkg = info.activityInfo?.packageName?.trim().orEmpty()
            if (pkg.isEmpty() || pkg == ctx.packageName) continue
            val label = try {
                info.loadLabel(pm).toString().trim()
            } catch (_: Throwable) {
                pkg
            }.ifBlank { pkg }
            val key = "${label.lowercase(tr)}|$pkg"
            if (seen.add(key)) {
                result.add(label to pkg)
            }
        }

        val collator = java.text.Collator.getInstance(tr)
        val sorted = result.sortedWith { a, b -> collator.compare(a.first, b.first) }
        cachedInstalledApps = sorted
        return sorted
    }

    private fun resolvePackageByLabel(query: String): String? {
        val tr = Locale("tr", "TR")
        val qLower = query.lowercase(tr)
        val apps = getInstalledLauncherApps()
        val exact = apps.firstOrNull { (label, _) ->
            label.lowercase(tr) == qLower
        }
        if (exact != null) return exact.second
        val partial = apps.firstOrNull { (label, _) ->
            label.lowercase(tr).contains(qLower)
        }
        return partial?.second
    }

    override fun runShell(command: String): String {
        return requireService().exec(command)
    }

    override fun askUser(question: String): String {
        val handler = askUserHandler
            ?: throw IllegalStateException("Yüzen çubuk aktif değil; kullanıcıya soru sorulamadı.")
        return handler(question)
    }
}
