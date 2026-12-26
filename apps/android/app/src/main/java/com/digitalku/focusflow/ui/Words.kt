package com.digitalku.focusflow.ui

import androidx.compose.ui.graphics.Color
import com.digitalku.focusflow.core.Repeat
import java.time.LocalDate
import java.time.format.DateTimeFormatter
import java.time.temporal.ChronoUnit
import java.util.Locale

private val Day = DateTimeFormatter.ofPattern("d MMM", Locale.ENGLISH)
private val DayYear = DateTimeFormatter.ofPattern("d MMM yyyy", Locale.ENGLISH)
private val LongDay = DateTimeFormatter.ofPattern("EEE, d MMM yyyy", Locale.ENGLISH)

/** "Today", "Tomorrow", "Yesterday", "20 Dec", or "20 Dec 2027". */
fun shortDate(iso: String, today: LocalDate = LocalDate.now()): String {
    val d = LocalDate.parse(iso)
    return when (ChronoUnit.DAYS.between(today, d)) {
        0L -> "Today"
        1L -> "Tomorrow"
        -1L -> "Yesterday"
        else -> d.format(if (d.year == today.year) Day else DayYear)
    }
}

/** As [shortDate], but with the weekday and year where there is room. */
fun longDate(iso: String): String {
    val short = shortDate(iso)
    val long = LocalDate.parse(iso).format(LongDay)
    return if (short[0].isDigit()) long else "$short · $long"
}

fun groupTitle(group: String) = when (group) {
    "overdue" -> "Overdue"
    "today" -> "Today"
    "already_started" -> "Already started"
    else -> "Upcoming"
}

fun repeatText(r: Repeat): String {
    val every = if (r.interval == 1) "Every ${r.unit}" else "Every ${r.interval} ${r.unit}s"
    return if (r.from == "completion") "$every after completion" else every
}

fun count(n: Int, one: String) = if (n == 1) "1 $one" else "$n ${one}s"

fun tagColor(hex: String?): Color? = hex?.takeIf { it.matches(Regex("#[0-9a-fA-F]{6}")) }
    ?.let { Color(0xFF000000 or it.drop(1).toLong(16)) }
