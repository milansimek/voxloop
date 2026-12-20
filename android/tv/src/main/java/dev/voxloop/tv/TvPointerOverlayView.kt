package dev.voxloop.tv

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.AttributeSet
import android.view.View

class TvPointerOverlayView @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
) : View(context, attrs) {

    var cursorX: Float = 0.5f
        private set
    var cursorY: Float = 0.5f
        private set

    private val density = resources.displayMetrics.density
    private val dotRadius = 9f * density
    private val ringStroke = 2.5f * density
    private val rippleMaxRadius = 28f * density

    private val shadowPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = 0x66000000
        style = Paint.Style.FILL
    }
    private val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = 0xFFFF5A1F.toInt()
        style = Paint.Style.FILL
    }
    private val outlinePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = 0xFFFFFFFF.toInt()
        style = Paint.Style.STROKE
        strokeWidth = ringStroke
    }
    private val ripplePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = 0xFFFF5A1F.toInt()
        style = Paint.Style.STROKE
        strokeWidth = 3f * density
    }

    private val mainHandler = Handler(Looper.getMainLooper())
    private var rippleStartMs: Long = 0L

    private val fadeRunnable = Runnable {
        animate().alpha(0f).setDuration(FADE_OUT_MS).start()
    }

    init {
        isClickable = false
        isFocusable = false
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
        alpha = 0f
    }

    fun moveBy(dx: Double?, dy: Double?) {
        val next = TvWebActions.movePointer(cursorX, cursorY, dx, dy)
        cursorX = next.x
        cursorY = next.y
        revealAndScheduleFade()
        invalidate()
    }

    fun triggerClickPulse() {
        rippleStartMs = SystemClock.uptimeMillis()
        revealAndScheduleFade()
        invalidate()
    }

    fun pixelPosition(): Pair<Float, Float> {
        val px = (cursorX * width.coerceAtLeast(1)).coerceIn(0f, (width - 1).coerceAtLeast(0).toFloat())
        val py = (cursorY * height.coerceAtLeast(1)).coerceIn(0f, (height - 1).coerceAtLeast(0).toFloat())
        return px to py
    }

    private fun revealAndScheduleFade() {
        animate().cancel()
        alpha = 1f
        mainHandler.removeCallbacks(fadeRunnable)
        mainHandler.postDelayed(fadeRunnable, AUTO_FADE_DELAY_MS)
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        if (width <= 0 || height <= 0) return

        val (cx, cy) = pixelPosition()

        val elapsed = SystemClock.uptimeMillis() - rippleStartMs
        if (rippleStartMs > 0L && elapsed in 0..RIPPLE_DURATION_MS) {
            val fraction = elapsed.toFloat() / RIPPLE_DURATION_MS.toFloat()
            val radius = dotRadius + (rippleMaxRadius - dotRadius) * fraction
            ripplePaint.alpha = ((1f - fraction) * 220f).toInt().coerceIn(0, 255)
            canvas.drawCircle(cx, cy, radius, ripplePaint)
            postInvalidateOnAnimation()
        }

        // Subtle dark drop shadow + crisp signal-orange dot with white outline
        canvas.drawCircle(cx, cy + 2f * density, dotRadius + ringStroke * 0.5f, shadowPaint)
        canvas.drawCircle(cx, cy, dotRadius, fillPaint)
        canvas.drawCircle(cx, cy, dotRadius, outlinePaint)
    }

    override fun onDetachedFromWindow() {
        super.onDetachedFromWindow()
        mainHandler.removeCallbacks(fadeRunnable)
    }

    companion object {
        private const val AUTO_FADE_DELAY_MS = 5_000L
        private const val FADE_OUT_MS = 300L
        private const val RIPPLE_DURATION_MS = 250L
    }
}
