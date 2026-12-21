package dev.voxloop.tv

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.AttributeSet
import android.view.View
import kotlin.math.hypot

data class PointerInterpolationStep(
    val x: Float,
    val y: Float,
    val arrived: Boolean,
)

class TvPointerOverlayView @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
) : View(context, attrs) {

    var targetX: Float = 0.5f
        private set
    var targetY: Float = 0.5f
        private set

    private var displayX: Float = 0.5f
    private var displayY: Float = 0.5f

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
        val next = TvWebActions.movePointer(targetX, targetY, dx, dy)
        targetX = next.x
        targetY = next.y
        revealAndScheduleFade()
        postInvalidateOnAnimation()
    }

    fun snapToTarget(): Pair<Float, Float> {
        displayX = targetX
        displayY = targetY
        postInvalidateOnAnimation()
        return pixelPosition()
    }

    fun triggerClickPulse() {
        displayX = targetX
        displayY = targetY
        rippleStartMs = SystemClock.uptimeMillis()
        revealAndScheduleFade()
        postInvalidateOnAnimation()
    }

    fun pixelPosition(): Pair<Float, Float> = toPixels(targetX, targetY)

    private fun toPixels(normX: Float, normY: Float): Pair<Float, Float> {
        val px = (normX * width.coerceAtLeast(1)).coerceIn(0f, (width - 1).coerceAtLeast(0).toFloat())
        val py = (normY * height.coerceAtLeast(1)).coerceIn(0f, (height - 1).coerceAtLeast(0).toFloat())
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

        val step = interpolateStep(displayX, displayY, targetX, targetY)
        displayX = step.x
        displayY = step.y

        val (cx, cy) = toPixels(displayX, displayY)

        val elapsed = SystemClock.uptimeMillis() - rippleStartMs
        val rippleActive = rippleStartMs > 0L && elapsed in 0..RIPPLE_DURATION_MS
        if (rippleActive) {
            val fraction = elapsed.toFloat() / RIPPLE_DURATION_MS.toFloat()
            val radius = dotRadius + (rippleMaxRadius - dotRadius) * fraction
            ripplePaint.alpha = ((1f - fraction) * 220f).toInt().coerceIn(0, 255)
            canvas.drawCircle(cx, cy, radius, ripplePaint)
        }

        // Subtle dark drop shadow + crisp signal-orange dot with white outline
        canvas.drawCircle(cx, cy + 2f * density, dotRadius + ringStroke * 0.5f, shadowPaint)
        canvas.drawCircle(cx, cy, dotRadius, fillPaint)
        canvas.drawCircle(cx, cy, dotRadius, outlinePaint)

        if (!step.arrived || rippleActive) {
            postInvalidateOnAnimation()
        }
    }

    override fun onDetachedFromWindow() {
        super.onDetachedFromWindow()
        mainHandler.removeCallbacks(fadeRunnable)
    }

    companion object {
        private const val AUTO_FADE_DELAY_MS = 5_000L
        private const val FADE_OUT_MS = 300L
        private const val RIPPLE_DURATION_MS = 250L
        internal const val LERP_FACTOR = 0.42f
        internal const val SNAP_EPSILON = 0.0008f

        internal fun interpolateStep(
            displayX: Float,
            displayY: Float,
            targetX: Float,
            targetY: Float,
        ): PointerInterpolationStep {
            val dx = targetX - displayX
            val dy = targetY - displayY
            val dist = hypot(dx.toDouble(), dy.toDouble()).toFloat()
            if (dist <= SNAP_EPSILON) {
                return PointerInterpolationStep(x = targetX, y = targetY, arrived = true)
            }
            return PointerInterpolationStep(
                x = displayX + dx * LERP_FACTOR,
                y = displayY + dy * LERP_FACTOR,
                arrived = false,
            )
        }
    }
}
