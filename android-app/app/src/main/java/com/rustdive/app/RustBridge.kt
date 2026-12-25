package com.rustdive.app

object RustBridge {
    init {
        System.loadLibrary("rustdive_core")
    }

    interface DeviceExecutorCallback {
        fun getForegroundApp(): String
        fun dumpUiXml(): String
        fun takeScreenshotPng(): ByteArray
        fun tap(x: Int, y: Int): String
        fun longPress(x: Int, y: Int, ms: Int): String
        fun swipe(x1: Int, y1: Int, x2: Int, y2: Int, ms: Int): String
        fun typeText(text: String): String
        fun pressKey(keycode: Int): String
        fun openApp(packageOrName: String): String
        fun runShell(command: String): String
        fun askUser(question: String): String
    }

    interface AgentStatusCallback {
        fun onStatus(step: Int, phase: String, message: String)
        fun onUsage(
            apiRequests: Int,
            inputTokens: Long,
            outputTokens: Long,
            handledLocally: Boolean,
            badge: String
        ) {}
        fun onFinished(summary: String)
        fun onError(error: String)
    }

    @JvmStatic
    external fun nativeVersion(): String

    @JvmStatic
    external fun nativePruneXml(rawXml: String): String

    @JvmStatic
    external fun nativeCancelAgent()

    @JvmStatic
    external fun nativeRunAgent(
        configJson: String,
        command: String,
        executor: DeviceExecutorCallback,
        callback: AgentStatusCallback
    ): String
}
