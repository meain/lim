package dev.lim.app

// One row of the tree, as the desktop draws it.

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row as Line
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private const val INDENT = 14
private const val TWISTY = 24

/** What a row shows besides its node, worked out over the whole tree. */
data class Shown(
    val row: Row,
    /** Null when nothing is under it. */
    val folded: Boolean?,
    val state: State?,
    /** How many rows are folded away. */
    val hidden: Int,
    /** Greyed: done or archived, or only there to say where a match is. */
    val done: Boolean,
    /** The last row of its project. */
    val last: Boolean,
)

@Composable
fun TreeRow(store: Store, shown: Shown, now: Long) {
    val p = LocalPalette.current
    val (row, folded, state, hidden, done, last) = shown
    val node = row.node
    val depth = row.depth
    val top = depth == 0
    val accent = Palette(p.dark, row.tint).accent
    // The colour of a top-level row is that of all under it.
    val color = if (top) accent else p.mark(node.markColor)
    Box(
        Modifier.fillMaxWidth().drawBehind {
            // It runs down the edge of everything in the project.
            drawRect(accent, size = Size(5.dp.toPx(), size.height))
            if (last) drawRect(p.line, Offset(0f, size.height - 1.dp.toPx()), Size(size.width, 1.dp.toPx()))
        }.padding(start = 9.dp, end = 2.dp, top = if (top) 5.dp else 0.dp, bottom = if (last) 6.dp else 0.dp),
    ) {
        Line(
            Modifier.fillMaxWidth().clickable { store.open(node.id) }.heightIn(min = 40.dp).drawBehind {
                // One under each row this one is inside of.
                for (level in 0 until depth) {
                    drawRect(p.line, Offset((TWISTY / 2 + INDENT * level).dp.toPx(), 0f), Size(1.dp.toPx(), size.height))
                }
            }.padding(start = (INDENT * depth).dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Box(
                Modifier.size(TWISTY.dp, 40.dp).clickable(
                    enabled = folded != null, onClickLabel = if (folded == true) "Unfold" else "Fold",
                ) { store.toggle(node.id) },
                contentAlignment = Alignment.Center,
            ) {
                if (folded != null) Twisty(!folded, p.ink3)
            }
            // An emoji takes the icon's place, so the state goes to the end.
            val emoji = node.markEmoji
            Box(Modifier.size(18.dp), contentAlignment = Alignment.Center) {
                if (emoji != null) {
                    Text(emoji, Modifier.alpha(if (done) 0.4f else 1f), fontSize = 13.sp)
                } else {
                    // A top-level row's colour is in its title and edge.
                    Glyph(kindIcon(node), color?.takeIf { !top } ?: p.ink3, 16.dp, Modifier.alpha(if (done) 0.5f else 1f))
                    // What is only new has nothing to say but that.
                    if (state == State.Unread && node.type != "agent") NewDot()
                    else if (state != null) Badge(state)
                }
            }
            Column(Modifier.weight(1f).padding(vertical = 4.dp)) {
                val bold = top || state == State.Unread || state == State.NeedsYou
                Text(
                    node.title, maxLines = 1, overflow = TextOverflow.Ellipsis,
                    fontSize = if (top) 15.sp else 14.sp, lineHeight = 18.sp,
                    fontWeight = if (bold) FontWeight.SemiBold else null,
                    color = if (done) p.ink3.copy(alpha = 0.6f) else color ?: p.ink,
                )
                if (node.type == "agent" && node.status == "running") {
                    Text(
                        node.step ?: "Working", maxLines = 1, overflow = TextOverflow.Ellipsis,
                        fontSize = 12.sp, lineHeight = 15.sp, color = p.ink2,
                    )
                }
            }
            if (node.type == "terminal") endedTag(node)?.let { Small(it, p.ink3) }
            if (hidden > 0) Small(hidden.toString(), p.ink3)
            // Tells a fresh result from an old one.
            if (node.isPage) Small(age(node.createdAt, now), p.ink2)
            else if (node.type == "agent" && state == null) Small(age(node.restedAt, now), p.ink2)
            if (node.type == "agent") {
                val running = jobs(node.kind).count { it.running }
                if (running > 0) {
                    Line(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(2.dp)) {
                        Small(running.toString(), p.ink3)
                        Glyph(R.drawable.ic_refresh_cw, p.ink3, 10.dp, label = "running")
                    }
                }
                if (node.status == "running") lastHour(node.history, now)?.let { Track(it, accent) }
            }
            if (emoji != null && state != null) StateDot(state)
            val says = "Menu for ${node.title}"
            Box(
                Modifier.size(34.dp, 40.dp).clickable(onClickLabel = says) { store.over = Over.Menu(node.id) },
                contentAlignment = Alignment.Center,
            ) { Glyph(R.drawable.ic_ellipsis_vertical, p.ink3, 16.dp, label = says) }
        }
    }
}

@Composable
private fun Small(text: String, color: androidx.compose.ui.graphics.Color) = Text(text, color = color, fontSize = 12.sp, maxLines = 1)

/** A state as a small icon on the corner of a row's own. */
@Composable
private fun Badge(state: State) {
    val p = LocalPalette.current
    val (glyph, color, says) = when (state) {
        State.NeedsYou -> Triple(R.drawable.ic_message_circle_question_mark, p.needDot, "needs you")
        State.Failed -> Triple(R.drawable.ic_circle_x, p.bad, "failed")
        State.Working -> Triple(R.drawable.ic_loader_circle, p.here, "working")
        State.Unread -> Triple(R.drawable.ic_circle_check, p.here, "unread")
    }
    Box(Modifier.size(18.dp)) {
        Box(
            Modifier.align(Alignment.BottomEnd).offset(5.dp, 4.dp).size(13.dp).background(p.surface, CircleShape),
            contentAlignment = Alignment.Center,
        ) { Glyph(glyph, color, 11.dp, label = says) }
    }
}

/** On the other corner from a badge. */
@Composable
private fun NewDot() {
    Box(Modifier.size(18.dp)) {
        Box(Modifier.offset((-1).dp, (-1).dp).size(7.dp).background(LocalPalette.current.here, CircleShape))
    }
}

/** The dot of a row whose emoji leaves no icon to put a glyph on. */
@Composable
private fun StateDot(state: State) = when (state) {
    State.NeedsYou -> StatusDot("waiting", needed = true)
    State.Failed -> StatusDot("interrupted", needed = false)
    State.Working -> StatusDot("running", needed = false)
    State.Unread -> StatusDot("idle", needed = false, unread = true)
}

/** The last hour of an agent. */
@Composable
private fun Track(slots: List<Phase>, accent: androidx.compose.ui.graphics.Color) {
    val p = LocalPalette.current
    Line(Modifier.width(47.dp).height(9.dp), horizontalArrangement = Arrangement.spacedBy(1.dp)) {
        for (phase in slots) {
            val color = when (phase) {
                Phase.Idle -> p.line
                Phase.Working -> accent.copy(alpha = 0.6f)
                Phase.Failed -> p.bad
                Phase.Waiting -> p.needDot
            }
            Box(Modifier.weight(1f).height(9.dp).background(color, RoundedCornerShape(1.dp)))
        }
    }
}
