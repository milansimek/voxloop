package dev.voxloop.android

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.util.AttributeSet
import android.view.View
import androidx.core.content.ContextCompat
import kotlin.math.max
import kotlin.math.min

/**
 * Lightweight 5-bar live microphone level meter for the top hands-free pill.
 */
class MicLevelBarView @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
    defStyleAttr: Int = 0,
) : View(context, attrs, defStyleAttr) {

    private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
    }

    private val weights = floatArrayOf(0.55f, 0.85f, 1.0f, 0.80f, 0.50f)
    private var smoothedLevel = 0f
    private var barColor: Int = ContextCompat.getColor(context, R.color.vi_faint)

    fun update(level: Float, colorRes: Int) {
        val safeLevel = if (level.isFinite()) level else 0f
        val clamped = min(1f, max(0f, safeLevel))
        smoothedLevel = if (clamped > smoothedLevel) {
            smoothedLevel * 0.35f + clamped * 0.65f
        } else {
            smoothedLevel * 0.65f + clamped * 0.35f
        }
        barColor = ContextCompat.getColor(context, colorRes)
        invalidate()
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val w = width.toFloat()
        val h = height.toFloat()
        if (w <= 0f || h <= 0f) return

        paint.color = barColor
        val count = weights.size
        val gap = w * 0.08f
        val barWidth = (w - gap * (count - 1)) / count
        val radius = barWidth / 2f
        val minBarH = h * 0.22f

        for (i in 0 until count) {
            val target = minBarH + (h - minBarH) * min(1f, smoothedLevel * weights[i] * 1.15f)
            val left = i * (barWidth + gap)
            val top = (h - target) / 2f
            canvas.drawRoundRect(left, top, left + barWidth, top + target, radius, radius, paint)
        }
    }
}
