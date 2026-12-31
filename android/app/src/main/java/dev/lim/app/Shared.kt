package dev.lim.app

// Pieces used by more than one screen.

import androidx.compose.foundation.background
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.graphics.Color
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.Arrangement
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
fun Fold(
    title: String, start: Boolean = false, bad: String? = null, lines: Int = Int.MAX_VALUE,
    content: @Composable ColumnScope.() -> Unit,
) {
    var open by rememberSaveable(title) { mutableStateOf(start) }
    Column(Modifier.fillMaxWidth()) {
        Row(
            Modifier.fillMaxWidth().clickable { open = !open }.padding(vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Twisty(open, LocalPalette.current.ink3)
            Text(
                title, Modifier.weight(1f, fill = false), maxLines = lines, overflow = TextOverflow.Ellipsis,
                color = LocalPalette.current.ink3, style = MaterialTheme.typography.bodySmall,
            )
            if (bad != null) Text(bad, color = LocalPalette.current.bad, style = MaterialTheme.typography.bodySmall)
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
        LinkButton(
            onClick = { send(text.trim()); text = "" },
            enabled = text.isNotBlank(),
        ) { Text(label) }
    }
}

/**
 * The bar over a screen. [filled] is the bar of an open node, in its project's
 * colour; [lead] and [trailing] are given what to draw with on it.
 */
@Composable
fun TopBar(
    title: String, back: (() -> Unit)?, filled: Boolean = false, sub: String? = null,
    lead: @Composable (Color) -> Unit = {}, trailing: @Composable (Color) -> Unit = {},
) {
    val p = LocalPalette.current
    val fg = if (filled) p.on else p.ink
    Row(
        Modifier.fillMaxWidth().background(if (filled) p.accent else p.chrome).padding(horizontal = 4.dp).height(48.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (back != null) GlyphButton(R.drawable.ic_chevron_left, "Back", fg, size = 22.dp, press = back)
        else Spacer(Modifier.width(12.dp))
        lead(fg)
        Row(Modifier.weight(1f).padding(start = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(
                title, Modifier.weight(1f, fill = false), color = fg,
                style = MaterialTheme.typography.titleSmall, maxLines = 1, overflow = TextOverflow.Ellipsis,
            )
            if (sub != null) Text(sub, Modifier.padding(start = 8.dp), color = fg.copy(alpha = 0.85f), fontSize = 12.sp, maxLines = 1)
        }
        trailing(fg)
    }
    if (!filled) HorizontalDivider(color = p.line)
}

/** How many agents wait for an answer. */
@Composable
fun NeedsPill(store: Store, press: () -> Unit) {
    val p = LocalPalette.current
    val count = store.asks.distinctBy { it.agent }.size
    if (count == 0) return
    Row(
        Modifier.padding(horizontal = 4.dp).clip(Flat).background(p.needBg).clickable(onClick = press)
            .heightIn(min = 32.dp).padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        StatusDot("waiting", needed = true)
        Text(if (count == 1) "1 needs you" else "$count need you", color = p.need, style = MaterialTheme.typography.labelMedium)
    }
}

/**
 * State by the shape of a dot: filled needs you, ring is busy, cross failed,
 * small is idle, and filled blue is done and unread. [fg] draws what is neither
 * amber nor blue, over a project's colour.
 */
@Composable
fun StatusDot(status: String?, needed: Boolean, unread: Boolean = false, fg: Color? = null) {
    val p = LocalPalette.current
    fun dot(size: Int, color: Color) = Modifier.size(size.dp).background(color, CircleShape)
    Box(Modifier.size(14.dp), contentAlignment = Alignment.Center) {
        when {
            needed || status == "waiting" ->
                // The rim keeps amber apart from a project's colour.
                if (fg == null) Box(dot(9, p.needDot))
                else Box(dot(12, p.needDot).border(2.dp, p.surface, CircleShape))
            status == "running" || status == "starting" ->
                Box(Modifier.size(9.dp).border(2.dp, fg ?: p.accent, CircleShape))
            status == "failed" || status == "interrupted" ->
                Text("×", color = fg ?: p.bad, fontSize = 15.sp, lineHeight = 15.sp, fontWeight = FontWeight.Bold)
            status == null -> {}
            unread -> Box(dot(8, fg ?: p.here))
            else -> Box(dot(5, (fg ?: p.ink3).copy(alpha = 0.5f)))
        }
    }
}
