package com.pastepigeon.app

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject
import java.util.UUID

/** One locally captured clipboard entry on Android. */
data class LocalClipEntry(
    val id: String,
    val text: String,
    val kind: String,
    val capturedAtMs: Long,
    val origin: String,
)

/**
 * Local-only clipboard history for the Android scaffold.
 *
 * Persisted as JSON in app-private SharedPreferences. Nothing here is synced
 * or encrypted beyond Android's app sandbox; the shared Rust sync engine will
 * replace this store when the Android transport lands.
 */
class LocalHistory(context: Context) {
    private val prefs = context.applicationContext
        .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    fun load(): List<LocalClipEntry> {
        val raw = prefs.getString(KEY_ENTRIES, null) ?: return emptyList()
        return try {
            val array = JSONArray(raw)
            val result = mutableListOf<LocalClipEntry>()
            for (i in 0 until array.length()) {
                val obj = array.optJSONObject(i) ?: continue
                val text = obj.optString("text")
                if (text.isEmpty()) continue
                result.add(
                    LocalClipEntry(
                        id = obj.optString("id"),
                        text = text,
                        kind = obj.optString("kind", "text"),
                        capturedAtMs = obj.optLong("capturedAtMs"),
                        origin = obj.optString("origin", "This phone"),
                    )
                )
            }
            result
        } catch (_: Exception) {
            emptyList()
        }
    }

    /**
     * Add [text] as the newest entry, removing older entries with identical
     * text so history stays free of duplicates.
     */
    fun add(
        text: String,
        origin: String,
        nowMs: Long,
        limit: Int = MAX_ENTRIES,
    ): List<LocalClipEntry> {
        val current = load().filter { it.text != text }.toMutableList()
        val entry = LocalClipEntry(
            id = UUID.randomUUID().toString().replace("-", ""),
            text = text,
            kind = classify(text),
            capturedAtMs = nowMs,
            origin = origin,
        )
        current.add(0, entry)
        val trimmed = current.take(limit)
        save(trimmed)
        return trimmed
    }

    fun delete(id: String): List<LocalClipEntry> {
        val remaining = load().filter { it.id != id }
        save(remaining)
        return remaining
    }

    fun clear(): List<LocalClipEntry> {
        save(emptyList())
        return emptyList()
    }

    private fun save(entries: List<LocalClipEntry>) {
        val array = JSONArray()
        for (entry in entries) {
            array.put(
                JSONObject()
                    .put("id", entry.id)
                    .put("text", entry.text)
                    .put("kind", entry.kind)
                    .put("capturedAtMs", entry.capturedAtMs)
                    .put("origin", entry.origin)
            )
        }
        prefs.edit().putString(KEY_ENTRIES, array.toString()).apply()
    }

    companion object {
        const val MAX_TEXT_BYTES = 64 * 1024
        const val MAX_ENTRIES = 200
        private const val PREFS_NAME = "pastepigeon_local_history"
        private const val KEY_ENTRIES = "entries_v1"

        /** Same labels as pigeon-core's classifier: text, link, or code. */
        fun classify(text: String): String {
            val trimmed = text.trim()
            if (isSingleUrl(trimmed)) return "link"
            if (looksLikeCode(text)) return "code"
            return "text"
        }

        private fun isSingleUrl(trimmed: String): Boolean {
            if (trimmed.isEmpty() || trimmed.length > 2048) return false
            if (trimmed.any { it.isWhitespace() }) return false
            val lower = trimmed.lowercase()
            if (!lower.startsWith("http://") && !lower.startsWith("https://")) return false
            val rest = trimmed.substringAfter("://", "")
            val host = rest.substringBefore('/').substringBefore('?').substringBefore('#')
            return host.isNotEmpty()
        }

        private fun looksLikeCode(text: String): Boolean {
            if (!text.contains('\n')) return false
            val trimmed = text.trim()
            if (trimmed.startsWith("http://") || trimmed.startsWith("https://")) return false
            val markers = listOf(
                "fn ", "def ", "function ", "class ", "import ", "#include",
                "public ", "private ", "const ", "let ", "var ", "return ",
                "=>", "{\n", "{\r\n", ";\n", ";\r\n", "</",
            )
            if (markers.any { text.contains(it) }) return true
            val lines = text.lines()
            val indented = lines.count { it.startsWith("  ") || it.startsWith("\t") }
            return indented >= 2 && lines.size >= 3 && (text.contains('{') || text.contains('='))
        }
    }
}
