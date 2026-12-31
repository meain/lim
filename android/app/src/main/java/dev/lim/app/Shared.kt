package dev.lim.app

// Pieces used by more than one screen.

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

val Code = TextStyle(fontFamily = FontFamily.Monospace, fontSize = 12.5.sp, lineHeight = 20.sp)

@Composable
fun Dim(text: String, modifier: Modifier = Modifier) =
    Text(text, modifier, color = LocalPalette.current.ink3, style = MaterialTheme.typography.bodySmall)

/** A line that folds something away. */
@Composable
fun Fold(title: String, start: Boolean = false, bad: String? = null, content: @Composable ColumnScope.() -> Unit) {
    var open by rememberSaveable(title) { mutableStateOf(start) }
    Column(Modifier.fillMaxWidth()) {
        Row(Modifier.fillMaxWidth().clickable { open = !open }.padding(vertical = 6.dp)) {
            Dim((if (open) "▾  " else "▸  ") + title, Modifier.weight(1f, fill = false))
            if (bad != null) Text("  " + bad, color = LocalPalette.current.bad, style = MaterialTheme.typography.bodySmall)
        }
        if (open) content()
    }
}

/** A field and a send button. The text is kept until it has been sent. */
@Composable
fun Composer(hint: String, label: String = "Send", modifier: Modifier = Modifier, send: (String) -> Unit) {
    var text by rememberSaveable { mutableStateOf("") }
    Row(modifier.fillMaxWidth(), verticalAlignment = Alignment.Bottom) {
        OutlinedTextField(
            text, { text = it }, Modifier.weight(1f),
            placeholder = { Text(hint) }, maxLines = 6,
            textStyle = MaterialTheme.typography.bodyLarge,
        )
        TextButton(
            onClick = { send(text.trim()); text = "" },
            enabled = text.isNotBlank(),
        ) { Text(label) }
    }
}

@Composable
fun TopBar(title: String, back: (() -> Unit)?, trailing: @Composable () -> Unit = {}) {
    val p = LocalPalette.current
    Row(
        Modifier.fillMaxWidth().background(p.chrome).padding(start = 4.dp, end = 4.dp).height(48.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (back != null) TextButton(back) { Text("‹", fontSize = 20.sp) } else Spacer(Modifier.width(12.dp))
        Text(title, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
        trailing()
    }
    HorizontalDivider(color = p.edge)
}

/** Monochrome, one per node type. */
fun icon(type: String) = when (type) {
    "note" -> "≡"
    "agent" -> "◆"
    "file" -> "▤"
    "artifact" -> "◫"
    "widget" -> "▦"
    "terminal" -> ">_"
    else -> "·"
}

/** State by shape: filled needs you or, in the other colour, is done and unread, ring running, cross failed, dash interrupted. */
@Composable
fun StatusDot(status: String?, needed: Boolean, unread: Boolean = false) {
    val p = LocalPalette.current
    Box(Modifier.size(14.dp), contentAlignment = Alignment.Center) {
        when {
            needed || status == "waiting" -> Box(Modifier.size(8.dp).clip(CircleShape).background(p.need))
            status == "running" || status == "starting" -> Box(Modifier.size(8.dp).border(1.5.dp, p.ink2, CircleShape))
            status == "failed" -> Text("×", color = p.bad)
            unread -> Box(Modifier.size(8.dp).clip(CircleShape).background(p.here))
            status == "interrupted" -> Box(Modifier.width(8.dp).height(2.dp).background(p.ink3))
        }
    }
}
