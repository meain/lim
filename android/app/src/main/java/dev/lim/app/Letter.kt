package dev.lim.app

// Text an agent has drafted to be sent elsewhere: a block fenced as `draft`.

import androidx.compose.foundation.layout.size
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import uniffi.lim_ffi.draftLink
import uniffi.lim_ffi.markdownHtml

/** Android 13 and later show themselves what was copied. */
fun copyFormatted(context: Context, markdown: String) =
    clipboard(context).setPrimaryClip(ClipData.newHtmlText("Lim", markdown, markdownHtml(markdown)))

fun copyMarkdown(context: Context, markdown: String) =
    clipboard(context).setPrimaryClip(ClipData.newPlainText("Lim", markdown))

private fun clipboard(context: Context) = context.getSystemService(ClipboardManager::class.java)

/** The two ways to copy something, behind a small button. */
@Composable
fun CopyMenu(markdown: String) {
    val context = LocalContext.current
    var open by remember { mutableStateOf(false) }
    Box {
        GlyphButton(R.drawable.ic_copy, "Copy", LocalPalette.current.ink3, Modifier.offset(x = (-9).dp).size(32.dp), size = 14.dp) { open = true }
        Menu(open, { open = false }) {
            DropdownMenuItem({ Text("Copy") }, { copyMarkdown(context, markdown); open = false })
            DropdownMenuItem({ Text("Copy formatted") }, { copyFormatted(context, markdown); open = false })
        }
    }
}

/** Changes made to drafts, by what the agent wrote. They stay on this phone. */
class Letters(context: Context) {
    private val prefs = context.getSharedPreferences("drafts", 0)

    fun edited(text: String): String? = prefs.getString(key(text), null)

    fun edit(text: String, to: String) =
        prefs.edit().apply { if (to == text) remove(key(text)) else putString(key(text), to) }.apply()

    private fun key(text: String) = java.security.MessageDigest.getInstance("SHA-256")
        .digest(text.toByteArray()).take(16).joinToString("") { "%02x".format(it) }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun LetterView(block: Block, modifier: Modifier = Modifier) {
    val p = LocalPalette.current
    val context = LocalContext.current
    val letters = remember { Letters(context) }
    var text by remember(block.text) { mutableStateOf(letters.edited(block.text) ?: block.text) }
    var editing by rememberSaveable(block.text) { mutableStateOf(false) }
    val link = remember(block.info) { draftLink(block.info) }
    Column(
        modifier.fillMaxWidth().padding(vertical = 4.dp).background(p.surface, RoundedCornerShape(8.dp))
            .border(1.dp, p.edge, RoundedCornerShape(8.dp)).padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Dim("Draft", Modifier.weight(1f))
            if (link != null) {
                LinkButton({
                    try {
                        context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(link)))
                    } catch (_: android.content.ActivityNotFoundException) {
                        android.widget.Toast.makeText(context, "No app opens this link", android.widget.Toast.LENGTH_SHORT).show()
                    }
                }) { Text("Open thread") }
            }
        }
        if (editing) {
            OutlinedTextField(text, { text = it; letters.edit(block.text, it) }, Modifier.fillMaxWidth(), minLines = 3)
        } else {
            remember(text) { blocks(text) }.forEach { BlockView(it) }
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            FlatButton({ copyFormatted(context, text) }) { Text("Copy") }
            SecondaryButton({ copyMarkdown(context, text) }) { Text("Copy markdown") }
            SecondaryButton({ editing = !editing }) { Text(if (editing) "Done" else "Edit") }
        }
        if (text != block.text) Dim("Edited by you. The agent has not seen it.")
    }
}
