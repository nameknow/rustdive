package com.rustdive.app.data

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.UUID

class LocalStoreRepository(private val dataDir: File) {

    private val routinesFile = File(dataDir, "routines.json")
    private val workflowCacheFile = File(dataDir, "workflow_cache.json")

    suspend fun loadRoutines(): List<UserRoutine> = withContext(Dispatchers.IO) {
        if (!routinesFile.exists()) return@withContext emptyList()
        runCatching {
            val raw = routinesFile.readText(Charsets.UTF_8).trim()
            if (raw.isEmpty()) return@withContext emptyList()
            val arr = if (raw.startsWith("[")) JSONArray(raw)
                      else JSONObject(raw).optJSONArray("routines") ?: JSONArray()
            buildList {
                for (i in 0 until arr.length()) {
                    val o = arr.optJSONObject(i) ?: continue
                    val triggers = o.optJSONArray("triggers")
                    val firstTrigger = if (triggers != null && triggers.length() > 0) triggers.optString(0) else ""
                    val cmd = o.optString("command").ifBlank { firstTrigger }
                    if (cmd.isBlank()) continue
                    add(
                        UserRoutine(
                            id = o.optString("id").ifBlank { UUID.randomUUID().toString() },
                            label = o.optString("label").ifBlank { o.optString("description").ifBlank { cmd.take(22) } },
                            command = cmd,
                            enabled = o.optBoolean("enabled", true),
                            hitCount = o.optInt("hit_count", 0)
                        )
                    )
                }
            }
        }.getOrDefault(emptyList())
    }

    suspend fun loadLearnedWorkflows(limit: Int = 20): List<LearnedWorkflow> = withContext(Dispatchers.IO) {
        if (!workflowCacheFile.exists()) return@withContext emptyList()
        runCatching {
            val raw = workflowCacheFile.readText(Charsets.UTF_8).trim()
            if (raw.isEmpty()) return@withContext emptyList()
            val root = JSONObject(raw)
            val arr = root.optJSONArray("workflows") ?: JSONArray()
            buildList {
                for (i in 0 until arr.length()) {
                    val o = arr.optJSONObject(i) ?: continue
                    val pattern = o.optString("intent_pattern")
                    if (pattern.isBlank() || pattern.contains("{")) continue
                    add(
                        LearnedWorkflow(
                            key = o.optString("id", i.toString()),
                            label = pattern.take(22),
                            command = pattern,
                            hitCount = o.optInt("hit_count", 0),
                            lastUsedEpochMs = o.optLong("last_used_epoch_s", 0L) * 1000L
                        )
                    )
                }
            }.sortedWith(compareByDescending<LearnedWorkflow> { it.hitCount }.thenByDescending { it.lastUsedEpochMs })
                .take(limit)
        }.getOrDefault(emptyList())
    }

    suspend fun deleteLearnedWorkflow(key: String) = withContext(Dispatchers.IO) {
        if (!workflowCacheFile.exists()) return@withContext
        runCatching {
            val root = JSONObject(workflowCacheFile.readText(Charsets.UTF_8))
            val src = root.optJSONArray("workflows") ?: return@runCatching
            val dst = JSONArray()
            for (i in 0 until src.length()) {
                val o = src.optJSONObject(i) ?: continue
                if (o.optString("id") != key) dst.put(o)
            }
            root.put("workflows", dst)
            atomicWrite(workflowCacheFile, root.toString(2))
        }
    }

    private fun atomicWrite(target: File, content: String) {
        target.parentFile?.mkdirs()
        val tmp = File(target.parentFile, "${target.name}.tmp")
        tmp.writeText(content, Charsets.UTF_8)
        if (!tmp.renameTo(target)) {
            target.writeText(content, Charsets.UTF_8)
            tmp.delete()
        }
    }
}
