package com.rustdive.app

import android.content.Context
import android.os.ParcelFileDescriptor
import androidx.annotation.Keep
import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.util.concurrent.TimeUnit
import kotlin.system.exitProcess

@Keep
class ShizukuShellService : IShizukuShellService.Stub {

    @Keep
    constructor() : super()

    @Keep
    constructor(@Suppress("UNUSED_PARAMETER") context: Context) : super()

    override fun destroy() {
        exitProcess(0)
    }

    override fun exec(command: String): String {
        val process = try {
            ProcessBuilder("sh", "-c", command)
                .redirectErrorStream(true)
                .start()
        } catch (e: Exception) {
            return "ERR: ${e.message ?: "komut başlatılamadı"}"
        }

        val buffer = ByteArrayOutputStream()
        val readerThread = Thread {
            try {
                process.inputStream.use { input ->
                    copyLimited(input, buffer, MAX_EXEC_OUTPUT_BYTES)
                }
            } catch (_: Exception) {
            }
        }
        readerThread.isDaemon = true
        readerThread.start()

        val finished = try {
            process.waitFor(EXEC_TIMEOUT_SECONDS, TimeUnit.SECONDS)
        } catch (_: InterruptedException) {
            process.destroyForcibly()
            return "ERR: komut kesildi"
        }

        if (!finished) {
            process.destroyForcibly()
            readerThread.join(500)
            return "ERR: komut zaman aşımına uğradı (${EXEC_TIMEOUT_SECONDS}s)"
        }

        readerThread.join(1000)
        return buffer.toString(Charsets.UTF_8.name())
    }

    override fun execStream(command: String): ParcelFileDescriptor {
        val pipe = ParcelFileDescriptor.createPipe()
        val readFd = pipe[0]
        val writeFd = pipe[1]

        val worker = Thread {
            var process: Process? = null
            try {
                process = ProcessBuilder("sh", "-c", command).start()
                // Drain stderr in background so child process never blocks on stderr pipe buffer.
                val stderrDrainer = Thread {
                    try {
                        process.errorStream.use { err ->
                            val sink = ByteArray(1024)
                            while (err.read(sink) != -1) {
                                // discard
                            }
                        }
                    } catch (_: Exception) {
                    }
                }
                stderrDrainer.isDaemon = true
                stderrDrainer.start()

                ParcelFileDescriptor.AutoCloseOutputStream(writeFd).use { out ->
                    process.inputStream.use { input ->
                        val chunk = ByteArray(8192)
                        while (true) {
                            val n = input.read(chunk)
                            if (n == -1) break
                            out.write(chunk, 0, n)
                        }
                        out.flush()
                    }
                }
                process.waitFor(STREAM_TIMEOUT_SECONDS, TimeUnit.SECONDS)
            } catch (_: Exception) {
                try {
                    writeFd.close()
                } catch (_: Exception) {
                }
            } finally {
                process?.destroy()
            }
        }
        worker.isDaemon = true
        worker.start()

        return readFd
    }

    private fun copyLimited(input: InputStream, out: ByteArrayOutputStream, maxBytes: Int) {
        val chunk = ByteArray(4096)
        var total = 0
        while (total < maxBytes) {
            val toRead = minOf(chunk.size, maxBytes - total)
            val n = input.read(chunk, 0, toRead)
            if (n == -1) break
            out.write(chunk, 0, n)
            total += n
        }
    }

    companion object {
        private const val MAX_EXEC_OUTPUT_BYTES = 256 * 1024
        private const val EXEC_TIMEOUT_SECONDS = 15L
        private const val STREAM_TIMEOUT_SECONDS = 25L
    }
}
