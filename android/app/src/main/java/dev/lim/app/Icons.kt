package dev.lim.app

// The Lucide icons the desktop uses, as drawables.

import androidx.compose.foundation.layout.padding
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.Text
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

@Composable
fun Glyph(id: Int, tint: Color, size: Dp = 14.dp, modifier: Modifier = Modifier, label: String? = null) =
    Icon(painterResource(id), label, modifier.size(size), tint)

/** An icon to press, in a bar or at the end of a row. */
@Composable
fun GlyphButton(
    id: Int, label: String, tint: Color, modifier: Modifier = Modifier, enabled: Boolean = true,
    size: Dp = 18.dp, press: () -> Unit,
) = IconButton(press, modifier, enabled) {
    Box(contentAlignment = Alignment.Center) {
        Glyph(id, if (enabled) tint else tint.copy(alpha = 0.4f), size, label = label)
    }
}

/** An icon and a word, inside a button. */
@Composable
fun Labelled(id: Int, label: String) {
    Glyph(id, LocalContentColor.current, 14.dp)
    Text(label, Modifier.padding(start = 6.dp))
}

/** The folded or unfolded mark in front of a line. */
@Composable
fun Twisty(open: Boolean, tint: Color, size: Dp = 14.dp) =
    Glyph(if (open) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right, tint, size)

fun kindIcon(node: Node): Int = when {
    node.isPage -> R.drawable.ic_globe
    else -> when (node.type) {
        "note" -> R.drawable.ic_notebook_text
        "agent" -> R.drawable.ic_bot
        "widget" -> R.drawable.ic_layout_dashboard
        "terminal" -> R.drawable.ic_square_terminal
        else -> R.drawable.ic_file_code
    }
}
