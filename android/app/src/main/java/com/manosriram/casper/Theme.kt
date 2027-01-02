package com.manosriram.casper

import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.text.selection.LocalTextSelectionColors
import androidx.compose.foundation.text.selection.TextSelectionColors
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.addPathNodes
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

// Tokens from designs/screens.html, which the desktop app uses too.
data class Palette(
    val bg: Color, val side: Color, val raise: Color, val hover: Color, val active: Color, val line: Color,
    val ctl: Color, val thumb: Color, val fg: Color, val fg2: Color, val fg3: Color, val pri: Color, val priFg: Color,
    val live: Color, val wait: Color, val waitBg: Color, val waitLine: Color, val ok: Color, val switchOn: Color,
    val bad: Color, val add: Color, val del: Color, val claude: Color,
)

/** `#rrggbb` or `#rrggbbaa`, as the mockup writes them. */
private fun hex(s: String): Color {
    val v = s.removePrefix("#").toLong(16)
    return Color(if (s.length == 7) 0xFF000000 or v else ((v and 0xFF) shl 24) or (v shr 8))
}

private val Dark = Palette(
    hex("#181817"), hex("#1e1e1d"), hex("#242423"), hex("#ffffff0d"), hex("#ffffff17"), hex("#ffffff17"),
    hex("#ffffff2b"), hex("#42413f"), hex("#ecebe8"), hex("#adaca6"), hex("#93928c"), hex("#ecebe8"), hex("#181817"),
    hex("#7cb0ff"), hex("#f0b23e"), hex("#f0b23e12"), hex("#f0b23e47"), hex("#6cc58a"), hex("#3f9a5f"),
    hex("#f08a80"), hex("#6cc58a1c"), hex("#f08a801c"), hex("#e08a6b"),
)
private val Light = Palette(
    hex("#fdfdfc"), hex("#f5f5f3"), hex("#ffffff"), hex("#0000000a"), hex("#00000012"), hex("#00000017"),
    hex("#00000030"), hex("#ffffff"), hex("#21211f"), hex("#5c5b56"), hex("#6d6c66"), hex("#21211f"), hex("#fdfdfc"),
    hex("#1f66d1"), hex("#a86400"), hex("#f0b23e1a"), hex("#c98a1a66"), hex("#23793f"), hex("#23793f"),
    hex("#bb3a2e"), hex("#23793f17"), hex("#bb3a2e14"), hex("#c15f3c"),
)

private val LocalPalette = staticCompositionLocalOf { Dark }
val Tok: Palette @Composable @ReadOnlyComposable get() = LocalPalette.current

val Medium = FontWeight(550)

@Composable
fun CasperTheme(content: @Composable () -> Unit) {
    val p = if (isSystemInDarkTheme()) Dark else Light
    val base = if (p === Dark) darkColorScheme() else lightColorScheme()
    val scheme = base.copy(
        primary = p.pri, onPrimary = p.priFg, background = p.bg, onBackground = p.fg,
        surface = p.raise, onSurface = p.fg, onSurfaceVariant = p.fg2, surfaceContainer = p.raise,
        outline = p.ctl, outlineVariant = p.line, scrim = Color(0x77000000),
    )
    MaterialTheme(colorScheme = scheme) {
        CompositionLocalProvider(
            LocalPalette provides p,
            LocalContentColor provides p.fg,
            LocalTextSelectionColors provides TextSelectionColors(p.live, p.live.copy(alpha = .3f)),
            content = content,
        )
    }
}

/** Text with the mockup's defaults: 14sp, foreground, one of two weights. */
@Composable
fun T(
    text: String, modifier: Modifier = Modifier, size: TextUnit = 14.sp, color: Color = Tok.fg,
    weight: FontWeight = FontWeight.Normal, mono: Boolean = false, lines: Int = Int.MAX_VALUE,
) = Text(
    text, modifier, color = color, fontSize = size, fontWeight = weight, maxLines = lines,
    fontFamily = if (mono) FontFamily.Monospace else null, overflow = TextOverflow.Ellipsis,
    lineHeight = size * 1.5f,
)

/** 7dp status dot: needs permission, working, online or offline. */
enum class Dot { Wait, Live, On, Off }

@Composable
fun StatusDot(kind: Dot, modifier: Modifier = Modifier) {
    val p = Tok
    val alpha by rememberInfiniteTransition("pulse").animateFloat(
        1f, if (kind == Dot.Live) .3f else 1f, infiniteRepeatable(tween(1000), RepeatMode.Reverse), "alpha",
    )
    androidx.compose.foundation.layout.Box(modifier.size(7.dp).drawBehind {
        val r = size.minDimension / 2
        when (kind) {
            Dot.Wait -> { drawCircle(p.waitLine, r + 3.dp.toPx()); drawCircle(p.wait, r) }
            Dot.Live -> drawCircle(p.live, r, alpha = alpha)
            Dot.On -> drawCircle(p.ok, r)
            Dot.Off -> drawCircle(p.fg3, r - .75.dp.toPx(), style = Stroke(1.5.dp.toPx()))
        }
    })
}

@Composable
fun Ico(icon: ImageVector, tint: Color = LocalContentColor.current, size: Dp = 16.dp, modifier: Modifier = Modifier) =
    Icon(icon, null, modifier.size(size), tint)

/** A 16×16 stroked icon, drawn from the same SVG paths as the mockup. */
private fun icon(d: String, width: Float = 1.5f, filled: String? = null) =
    ImageVector.Builder(defaultWidth = 16.dp, defaultHeight = 16.dp, viewportWidth = 16f, viewportHeight = 16f).apply {
        addPath(
            addPathNodes(d), stroke = SolidColor(Color.Black), strokeLineWidth = width,
            strokeLineCap = StrokeCap.Round, strokeLineJoin = StrokeJoin.Round,
        )
        if (filled != null) addPath(addPathNodes(filled), fill = SolidColor(Color.Black))
    }.build()

// A circle of radius r at (x, y), as a path.
private fun circle(x: Float, y: Float, r: Float) = "M${x - r} ${y}a$r $r 0 1 0 ${2 * r} 0a$r $r 0 1 0 ${-2 * r} 0"

object I {
    val claude = icon("M8 1.5v13M1.5 8h13M3.4 3.4l9.2 9.2M12.6 3.4l-9.2 9.2", 1.7f)
    val opencode = icon("M3.5 2h9v12h-9z", 2f, filled = "M6.5 8h3v3h-3z")
    val antigravity = icon("M2 13.5C4.6 13.5 5.6 3 8 3s3.4 10.5 6 10.5", 2.2f)
    val plus = icon("M8 3v10M3 8h10")
    val gear = icon("M2 5h7M13 5h1M2 11h1M7 11h7" + circle(11f, 5f, 2f) + circle(5f, 11f, 2f))
    val chev = icon("m4 6 4 4 4-4")
    val back = icon("M13 8H3m4-4L3 8l4 4")
    val up = icon("M8 13V3M4 7l4-4 4 4")
    val x = icon("m4 4 8 8M12 4l-8 8")
    val check = icon("m3.5 8.5 3 3 6-7")
    val hand = icon("M8 2 13 4v4c0 3-2 5-5 6-3-1-5-3-5-6V4zM8 5.5v3M8 10.7v.1")
    val edit = icon("m3 13 .6-2.7L11 3l2 2-7.3 7.4z")
    val file = icon("M4 2h5l3 3v9H4zM9 2v3h3")
    val spin = icon("M8 2.5A5.5 5.5 0 1 1 2.5 8")
    val menu = icon("M2.5 5h11M2.5 11h7")
    val node = icon("M3.5 3h9a1.5 1.5 0 0 1 1.5 1.5v5a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 2 9.5v-5A1.5 1.5 0 0 1 3.5 3zM6 13.5h4")
    val sms = icon("M2.5 3.5h11v7.5H7l-3 2.5V11H2.5z")
    val call = icon("M5.5 2.5 6.7 5.5 5.2 6.8a8 8 0 0 0 4 4l1.3-1.5 3 1.2v2.2c0 .6-.5 1-1 1C7 13.5 2.5 9 2.5 3.5c0-.5.4-1 1-1z")
    val bell = icon("M4 11V7a4 4 0 0 1 8 0v4l1 1H3zM7 14h2")
    val run = icon("M8 2v5M4.5 4a5.5 5.5 0 1 0 7 0")
    val folder = icon("M2 4.5V12a1 1 0 0 0 1 1h10a1 1 0 0 0 1-1V6a1 1 0 0 0-1-1H8L6.5 3.5H3a1 1 0 0 0-1 1z")
    val terminal = icon("M2.5 3.5h11v9h-11zM5 6.5l2 1.5-2 1.5M8.5 10H11")
    val search = icon(circle(7f, 7f, 4f) + "M10 10l3.5 3.5")
    val globe = icon(circle(8f, 8f, 5.5f) + "M2.5 8h11M8 2.5c-2 2-2 9 0 11M8 2.5c2 2 2 9 0 11")
    val wrench = icon("M10.5 2.5a3 3 0 0 0-2.8 4L3 11.2 4.8 13l4.7-4.7a3 3 0 0 0 4-2.8l-1.8 1.8-1.7-.5-.5-1.7z")
    val stop = icon("M5 5h6v6H5z", filled = "M5 5h6v6H5z")
    val reload = icon("M13 8a5 5 0 1 1-1.5-3.5L13 6M13 3v3h-3")
    val link = icon("M6.5 9.5l3-3M7 4.5l1-1a2.5 2.5 0 0 1 3.5 3.5l-1 1M9 11.5l-1 1A2.5 2.5 0 0 1 4.5 9l1-1")
}

/** The CLI's logo in its own colour. `cli` is casper's id for it, such as `claude`. */
@Composable
fun CliIcon(cli: String, size: Dp = 14.dp) = when (cli) {
    "claude" -> Ico(I.claude, Tok.claude, size)
    "antigravity" -> Ico(I.antigravity, Tok.live, size)
    else -> Ico(I.opencode, size = size)
}
