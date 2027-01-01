package com.pastepigeon.app.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Tab
import androidx.compose.material3.TabRow
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.pastepigeon.app.LocalClipEntry
import com.pastepigeon.app.LocalHistory
import com.pastepigeon.app.Sensitive
import com.pastepigeon.app.ui.theme.PastePigeonTheme
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

private val TAB_TITLES = listOf("History", "Capture", "Sync")

@Composable
fun PastePigeonApp(sharedText: String?, onSharedTextHandled: () -> Unit) {
    PastePigeonTheme {
        Surface(modifier = Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
            val context = LocalContext.current
            val history = remember { LocalHistory(context) }
            var entries by remember { mutableStateOf(history.load()) }
            var status by remember { mutableStateOf<String?>(null) }
            var tab by remember { mutableIntStateOf(0) }
            var query by remember { mutableStateOf("") }
            // Last text seen on the clipboard so repeated resumes don't re-save it.
            var lastObserved by remember { mutableStateOf<String?>(null) }

            fun handleIncoming(raw: String, origin: String) {
                val text = raw.trimEnd('\n', '\r')
                if (text.isEmpty()) {
                    status = "The clipboard is empty."
                    return
                }
                if (text.toByteArray(Charsets.UTF_8).size > LocalHistory.MAX_TEXT_BYTES) {
                    status = "That text is larger than 64 KiB, so it was not saved."
                    return
                }
                val reasons = Sensitive.reasons(text)
                if (reasons.isNotEmpty()) {
                    status = "Sensitive content wasn't saved (" + reasons.joinToString(", ") + ")."
                    return
                }
                entries = history.add(text, origin, System.currentTimeMillis())
                status = "Saved to local history (" + text.length + " characters)."
            }

            fun captureClipboard() {
                val manager = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
                val clip = manager?.primaryClip
                if (clip == null || clip.itemCount == 0) {
                    status = "There is no text on the clipboard."
                    return
                }
                val text = clip.getItemAt(0).coerceToText(context)?.toString()
                if (text.isNullOrEmpty()) {
                    status = "There is no text on the clipboard."
                    return
                }
                lastObserved = text
                handleIncoming(text, "Clipboard")
            }

            // Text shared into PastePigeon from another app's Share Sheet.
            LaunchedEffect(sharedText) {
                val incoming = sharedText
                if (incoming != null) {
                    handleIncoming(incoming, "Shared from another app")
                    tab = 0
                    onSharedTextHandled()
                }
            }

            // Android 10+ only allows clipboard reads while this activity is
            // resumed (visible). We capture non-sensitive text on resume.
            val lifecycleOwner = LocalLifecycleOwner.current
            DisposableEffect(lifecycleOwner) {
                val observer = LifecycleEventObserver { _, event ->
                    if (event == Lifecycle.Event.ON_RESUME) {
                        val manager = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
                        val clip = manager?.primaryClip
                        if (clip != null && clip.itemCount > 0) {
                            val text = clip.getItemAt(0).coerceToText(context)?.toString()
                            if (!text.isNullOrBlank() && text != lastObserved) {
                                lastObserved = text
                                handleIncoming(text, "Clipboard")
                            }
                        }
                    }
                }
                lifecycleOwner.lifecycle.addObserver(observer)
                onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
            }

            Column(modifier = Modifier.fillMaxSize()) {
                Column(
                    modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 18.dp, bottom = 10.dp),
                ) {
                    Text(
                        text = "PastePigeon",
                        style = MaterialTheme.typography.headlineSmall,
                        fontWeight = FontWeight.Bold,
                    )
                    Text(
                        text = "One clipboard. All your devices. · Android preview",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }

                TabRow(
                    selectedTabIndex = tab,
                    containerColor = MaterialTheme.colorScheme.background,
                ) {
                    TAB_TITLES.forEachIndexed { index, title ->
                        Tab(
                            selected = tab == index,
                            onClick = { tab = index },
                            text = {
                                Text(
                                    text = title,
                                    fontWeight = if (tab == index) FontWeight.SemiBold else FontWeight.Normal,
                                )
                            },
                        )
                    }
                }

                status?.let { message ->
                    Card(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 16.dp, vertical = 10.dp),
                        colors = CardDefaults.cardColors(
                            containerColor = MaterialTheme.colorScheme.surfaceVariant,
                        ),
                    ) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(start = 14.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                text = message,
                                modifier = Modifier.weight(1f),
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            TextButton(onClick = { status = null }) {
                                Text("Dismiss")
                            }
                        }
                    }
                }

                when (tab) {
                    0 -> HistoryTab(
                        entries = entries,
                        query = query,
                        onQueryChange = { query = it },
                        onCopy = { entry ->
                            val manager = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
                            manager?.setPrimaryClip(ClipData.newPlainText("PastePigeon", entry.text))
                            lastObserved = entry.text
                            status = "Copied to clipboard."
                        },
                        onDelete = { entry ->
                            entries = history.delete(entry.id)
                            status = "Deleted from local history."
                        },
                        onClear = {
                            entries = history.clear()
                            status = "Local history cleared."
                        },
                    )
                    1 -> CaptureTab(onCapture = { captureClipboard() })
                    else -> SyncTab()
                }
            }
        }
    }
}

@Composable
private fun HistoryTab(
    entries: List<LocalClipEntry>,
    query: String,
    onQueryChange: (String) -> Unit,
    onCopy: (LocalClipEntry) -> Unit,
    onDelete: (LocalClipEntry) -> Unit,
    onClear: () -> Unit,
) {
    val filtered = remember(entries, query) {
        val needle = query.trim().lowercase()
        if (needle.isEmpty()) {
            entries
        } else {
            entries.filter {
                it.text.lowercase().contains(needle) || it.origin.lowercase().contains(needle)
            }
        }
    }
    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(horizontal = 16.dp),
    ) {
        Spacer(Modifier.height(12.dp))
        OutlinedTextField(
            value = query,
            onValueChange = onQueryChange,
            modifier = Modifier.fillMaxWidth(),
            singleLine = true,
            label = { Text("Search local history") },
        )
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(top = 8.dp, bottom = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = if (entries.isEmpty()) {
                    "No saved items"
                } else {
                    filtered.size.toString() + " of " + entries.size + " items"
                },
                modifier = Modifier.weight(1f),
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (entries.isNotEmpty()) {
                TextButton(onClick = onClear) {
                    Text("Clear all")
                }
            }
        }

        if (filtered.isEmpty()) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .weight(1f)
                    .verticalScroll(rememberScrollState())
                    .padding(vertical = 28.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Text(
                    text = if (entries.isEmpty()) "Nothing saved yet" else "No matches",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                Spacer(Modifier.height(6.dp))
                Text(
                    text = if (entries.isEmpty()) {
                        "Copy text on this phone and open PastePigeon, share text to it from the Share Sheet, or use the Capture tab. Android 10+ only lets apps read the clipboard while they are on screen."
                    } else {
                        "Try a different search."
                    },
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.padding(horizontal = 18.dp),
                )
            }
        } else {
            LazyColumn(
                modifier = Modifier.fillMaxSize(),
                contentPadding = PaddingValues(top = 4.dp, bottom = 20.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                items(filtered, key = { it.id }) { entry ->
                    HistoryCard(
                        entry = entry,
                        onCopy = { onCopy(entry) },
                        onDelete = { onDelete(entry) },
                    )
                }
            }
        }
    }
}

@Composable
private fun HistoryCard(
    entry: LocalClipEntry,
    onCopy: () -> Unit,
    onDelete: () -> Unit,
) {
    Card(
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
        elevation = CardDefaults.cardElevation(defaultElevation = 1.dp),
    ) {
        Column(
            modifier = Modifier.padding(start = 14.dp, end = 8.dp, top = 10.dp, bottom = 12.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Surface(
                    shape = RoundedCornerShape(50),
                    color = MaterialTheme.colorScheme.primaryContainer,
                ) {
                    Text(
                        text = entry.kind,
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onPrimaryContainer,
                        fontWeight = FontWeight.SemiBold,
                    )
                }
                Spacer(Modifier.width(8.dp))
                Text(
                    text = relativeTime(entry.capturedAtMs),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.weight(1f),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                TextButton(onClick = onCopy) {
                    Text("Copy")
                }
                TextButton(onClick = onDelete) {
                    Text("Delete")
                }
            }
            Text(
                text = entry.origin,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Spacer(Modifier.height(6.dp))
            SelectionContainer {
                Text(
                    text = entry.text,
                    style = MaterialTheme.typography.bodyMedium,
                    fontFamily = FontFamily.Monospace,
                    maxLines = 4,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

@Composable
private fun CaptureTab(onCapture: () -> Unit) {
    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Card(colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface)) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = "How capture works on Android",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                Text(
                    text = "Android 10 and newer only let ordinary apps read the clipboard while they are visible on screen. PastePigeon never pretends to monitor the clipboard in the background.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Text(
                    text = "When you open PastePigeon, non-sensitive text on the clipboard is saved to local history. You can also share text to PastePigeon from any app's Share menu, or save the clipboard on demand with the button below.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        Card(colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface)) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = "Blocked by default",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                Text(
                    text = "Passwords, private keys, API tokens, one-time codes and payment card numbers are detected on-device and are not saved automatically. Detection is a best-effort heuristic, not a guarantee.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        Button(
            onClick = onCapture,
            modifier = Modifier
                .fillMaxWidth()
                .height(48.dp),
        ) {
            Text("Save clipboard to local history")
        }
    }
}

@Composable
private fun SyncTab() {
    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Card(
            colors = CardDefaults.cardColors(
                containerColor = MaterialTheme.colorScheme.surfaceVariant,
            ),
        ) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = "Device sync is not available in this Android build yet",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                Text(
                    text = "Pairing, encrypted sessions and clipboard sync are implemented in the Rust core and the Windows and CLI clients. This Android app is currently a local-history scaffold: nothing on this screen connects to another device, and there are no fake device lists.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        Card(colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface)) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    text = "What is next for Android",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                Text(
                    text = "1. Bind the shared Rust core (pigeon-core) to Android.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Text(
                    text = "2. Scan the desktop pairing QR code and compare the 6-digit code on both screens.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Text(
                    text = "3. Text sync over the local network with Noise XX encryption (protocol pastepigeon/1), foreground-only capture, and the local history above.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Spacer(Modifier.height(4.dp))
                Text(
                    text = "Protocol pastepigeon/1 · state: scaffold only",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

private fun relativeTime(ts: Long): String {
    val diff = System.currentTimeMillis() - ts
    if (diff < 45_000) return "just now"
    val minutes = diff / 60_000
    if (minutes < 60) return "$minutes min ago"
    val hours = minutes / 60
    if (hours < 24) return "$hours h ago"
    val days = hours / 24
    if (days < 7) return "$days d ago"
    return SimpleDateFormat("MMM d", Locale.getDefault()).format(Date(ts))
}
