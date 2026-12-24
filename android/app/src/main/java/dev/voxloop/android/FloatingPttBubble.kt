package dev.voxloop.android

import android.animation.ValueAnimator
import android.annotation.SuppressLint
import android.content.ComponentCallbacks
import android.content.Context
import android.content.res.Configuration
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RadialGradient
import android.graphics.RectF
import android.graphics.Shader
import android.graphics.Typeface
import android.graphics.drawable.Drawable
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.provider.Settings
import android.text.TextUtils
import android.util.Log
import android.util.TypedValue
import android.view.Gravity
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.WindowManager
import android.view.animation.DecelerateInterpolator
import android.view.animation.LinearInterpolator
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import androidx.core.content.ContextCompat
import androidx.core.graphics.drawable.DrawableCompat
import kotlinx.coroutines.CoroutineExceptionHandler
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlin.math.PI
import kotlin.math.min
import kotlin.math.roundToInt
import kotlin.math.sin

/**
 * Sleek draggable 58dp hardware-synth Floating Push-to-Talk overlay bubble managed via
 * [WindowManager] (`TYPE_APPLICATION_OVERLAY`, `FLAG_NOT_FOCUSABLE | FLAG_LAYOUT_IN_SCREEN`).
 */
class FloatingPttBubble(
    private val context: Context,
    private val prefs: VoxLoopPrefs,
    private val isManualRecordingActive: () -> Boolean,
    private val onStartManualRecording: () -> Boolean,
    private val onStopManualRecordingAndSend: () -> Unit,
    private val onCancelManualRecording: () -> Unit,
    private val onCancelHandsFreeUtterance: () -> Unit = {},
    private val onStopTtsPlayback: () -> Unit = {},
    private val onCameraCaptureRequested: () -> Unit = {},
    private val hasPendingScreenshotAttachment: () -> Boolean = { false },
    private val onOpenPopoverUrl: (label: String, url: String) -> Unit = { _, _ -> },
    private val onSelectLiveTargetOverride: (peer: String) -> Unit = {},
    private val onClearPinnedTarget: () -> Unit = {},
) {
    private val windowManager: WindowManager? = context.getSystemService(WindowManager::class.java)
    private val mainHandler = Handler(Looper.getMainLooper())
    private val uiErrorHandler = CoroutineExceptionHandler { _, err ->
        Log.e(TAG, "Uncaught UI coroutine error in FloatingPttBubble", err)
    }

    private var bubbleView: FloatingBubbleButtonView? = null
    private var layoutParams: WindowManager.LayoutParams? = null
    private var uiScope: CoroutineScope? = null
    private var stateCollectJob: Job? = null
    private var snapAnimator: ValueAnimator? = null
    private var configCallbacks: ComponentCallbacks? = null

    private var popoverView: ReplyPopoverCardView? = null
    private var popoverParams: WindowManager.LayoutParams? = null
    private val popoverController = BubblePopoverLifecycleController()

    private enum class SecondaryActionMode {
        NONE,
        MANUAL_CANCEL,
        HANDS_FREE_CANCEL,
        TTS_STOP,
    }

    private var cancelButtonView: CancelBubbleButtonView? = null
    private var cancelButtonParams: WindowManager.LayoutParams? = null
    private var cancelButtonPlacement: BubbleCancelPlacement? = null
    private var cancelButtonMode: SecondaryActionMode = SecondaryActionMode.NONE
    private var lastServiceState: VoxLoopServiceState = VoxLoopStateBus.state.value

    private var cameraButtonView: CameraBubbleButtonView? = null
    private var cameraButtonParams: WindowManager.LayoutParams? = null
    private var cameraButtonPlacement: BubbleCancelPlacement? = null

    private var quickPickStripView: QuickPickTargetStripView? = null
    private var quickPickStripParams: WindowManager.LayoutParams? = null

    private val density = context.resources.displayMetrics.density
    private val buttonDiameterPx = dpToPx(BUTTON_DIAMETER_DP)
    private val haloPaddingPx = dpToPx(HALO_PADDING_DP)
    private val windowSizePx = buttonDiameterPx + haloPaddingPx * 2
    private val windowEdgeMarginPx = (dpToPx(VISUAL_EDGE_MARGIN_DP) - haloPaddingPx).coerceAtLeast(0)
    private val popoverGapPx = dpToPx(BubblePopoverLayout.GAP_DP)
    private val popoverMaxPreferredWidthPx = dpToPx(BubblePopoverLayout.MAX_WIDTH_DP)
    private val popoverReservedHorizontalPx = dpToPx(BubblePopoverLayout.RESERVED_HORIZONTAL_DP)
    private val popoverSafeMarginPx = dpToPx(POPOVER_SAFE_MARGIN_DP)
    private val cancelButtonSizePx = dpToPx(BubbleCancelLayout.BUTTON_SIZE_DP)
    private val cancelWindowPaddingPx = dpToPx(CANCEL_WINDOW_PADDING_DP)
    private val cancelWindowSizePx = cancelButtonSizePx + cancelWindowPaddingPx * 2
    private val cancelGapPx = dpToPx(BubbleCancelLayout.GAP_DP)
    private val cameraGapPx = dpToPx(BubbleCancelLayout.CAMERA_GAP_DP)
    private val quickPickGapPx = dpToPx(BubbleQuickPickLayout.GAP_DP)
    private val cancelTouchSlopPx = dpToPxFloat(BubbleCancelLayout.TOUCH_SLOP_DP)

    private val gesture = BubbleGestureController(
        touchSlopPx = dpToPxFloat(BubbleGestureController.DEFAULT_TOUCH_SLOP_DP),
    )

    private var dragStartWindowX = 0
    private var dragStartWindowY = 0
    private var dragStartRawX = 0f
    private var dragStartRawY = 0f

    private val popoverAutoDismissRunnable = Runnable {
        applyPopoverTransition(popoverController.onAutoDismissTimeout())
    }

    val isAttached: Boolean
        get() = bubbleView != null

    fun show(): Boolean {
        if (bubbleView != null) return true
        val wm = windowManager ?: return false
        if (!Settings.canDrawOverlays(context)) return false

        val bounds = currentScreenBounds()
        val initialPos = computeInitialPosition(bounds)

        val params = WindowManager.LayoutParams(
            windowSizePx,
            windowSizePx,
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            android.graphics.PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.START
            x = initialPos.x
            y = initialPos.y
        }

        val view = FloatingBubbleButtonView(context, buttonDiameterPx.toFloat(), haloPaddingPx.toFloat())
        attachTouchListener(view)
        view.setIdleOpacityPercent(prefs.floatingBubbleOpacity)
        view.updateFromState(VoxLoopStateBus.state.value)

        return try {
            wm.addView(view, params)
            bubbleView = view
            layoutParams = params
            startObservingState(view)
            registerConfigCallbacks()
            val currentState = VoxLoopStateBus.state.value
            lastServiceState = currentState
            syncActionButtonsForState(currentState)
            syncQuickPickStripForState(currentState)
            true
        } catch (err: SecurityException) {
            Log.w(TAG, "Overlay permission revoked while showing PTT bubble", err)
            false
        } catch (err: WindowManager.BadTokenException) {
            Log.w(TAG, "WindowManager rejected PTT bubble overlay token", err)
            false
        } catch (err: Exception) {
            Log.w(TAG, "Failed to attach PTT bubble overlay", err)
            false
        }
    }

    fun hide() {
        dismissReplyPopover(messageId = null)
        hideRecordingActionButtons()
        hideQuickPickStrip()
        snapAnimator?.cancel()
        snapAnimator = null
        unregisterConfigCallbacks()
        stateCollectJob?.cancel()
        stateCollectJob = null
        uiScope?.cancel()
        uiScope = null

        val view = bubbleView
        bubbleView = null
        layoutParams = null
        if (view != null) {
            view.stopAnimations()
            safeRemoveOverlayView(view, "PTT bubble")
        }
    }

    fun refreshAppearance() {
        bubbleView?.setIdleOpacityPercent(prefs.floatingBubbleOpacity)
    }

    fun refreshQuickPickStrip() {
        syncQuickPickStripForState(VoxLoopStateBus.state.value)
    }

    fun performRecordingStartHaptic() {
        bubbleView?.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
    }

    fun setScreenshotAttached(attached: Boolean, triggerConfirmHaptic: Boolean = false) {
        val camView = cameraButtonView
        camView?.setAttached(attached)
        if (attached && triggerConfirmHaptic) {
            val confirmFeedback = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                HapticFeedbackConstants.CONFIRM
            } else {
                HapticFeedbackConstants.KEYBOARD_TAP
            }
            (camView ?: bubbleView)?.performHapticFeedback(confirmFeedback)
        }
    }

    fun showReplyPopover(message: BubblePopoverMessage, expectAudio: Boolean) {
        if (!isAttached || !prefs.floatingBubbleEnabled || !prefs.bubbleReplyPopoverEnabled) return
        val wm = windowManager ?: return
        if (isManualRecordingActive()) return
        if (!Settings.canDrawOverlays(context)) return
        if (message.spokenText.isBlank()) return

        mainHandler.removeCallbacks(popoverAutoDismissRunnable)
        val transition = popoverController.onShowPopover(
            messageId = message.messageId,
            expectAudio = expectAudio,
            pausedForMedia = message.pausedForMedia,
        )

        val bounds = currentScreenBounds()
        val maxWidthPx = computePopoverMaxWidthPx(bounds)

        val card = popoverView ?: ReplyPopoverCardView(
            context = context,
            onDismissClicked = { dismissReplyPopover(messageId = null) },
            onBodyClicked = {
                applyPopoverTransition(popoverController.onBodyClicked())
            },
            onLinkClicked = { label, url ->
                onOpenPopoverUrl(label, url)
                applyPopoverTransition(popoverController.onLinkClicked())
            },
        )
        card.bind(
            message = message,
            maxWidthPx = maxWidthPx,
            isSpeaking = transition.state.isSpeaking,
            pausedForMedia = transition.state.pausedForMedia,
            audioFinished = transition.state.audioFinished,
        )

        val (measuredW, measuredH) = measurePopover(card, maxWidthPx)
        val placement = computePopoverPlacement(bounds, measuredW, measuredH)

        val existingParams = popoverParams
        if (popoverView != null && existingParams != null) {
            existingParams.width = WindowManager.LayoutParams.WRAP_CONTENT
            existingParams.height = WindowManager.LayoutParams.WRAP_CONTENT
            existingParams.x = placement.x
            existingParams.y = placement.y
            safeUpdatePopoverLayout(card, existingParams)
        } else {
            val params = WindowManager.LayoutParams(
                WindowManager.LayoutParams.WRAP_CONTENT,
                WindowManager.LayoutParams.WRAP_CONTENT,
                WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
                WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                    WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
                android.graphics.PixelFormat.TRANSLUCENT,
            ).apply {
                gravity = Gravity.TOP or Gravity.START
                x = placement.x
                y = placement.y
            }
            try {
                wm.addView(card, params)
                popoverView = card
                popoverParams = params
            } catch (err: SecurityException) {
                Log.w(TAG, "Overlay permission revoked while showing reply popover", err)
                popoverController.onDismiss(messageId = null)
                mainHandler.removeCallbacks(popoverAutoDismissRunnable)
                return
            } catch (err: WindowManager.BadTokenException) {
                Log.w(TAG, "WindowManager rejected reply popover overlay token", err)
                popoverController.onDismiss(messageId = null)
                mainHandler.removeCallbacks(popoverAutoDismissRunnable)
                return
            } catch (err: Exception) {
                Log.w(TAG, "Failed to attach reply popover overlay", err)
                popoverController.onDismiss(messageId = null)
                mainHandler.removeCallbacks(popoverAutoDismissRunnable)
                return
            }
        }

        // Re-align once laid out in case line wrapping changed final height/width.
        card.post { updatePopoverPosition() }
        applyPopoverTimer(transition.timer)
        hideQuickPickStrip()
        syncActionButtonsForState(VoxLoopStateBus.state.value)
    }

    fun onMessagePlaybackStarted(messageId: String?) {
        val transition = popoverController.onPlaybackStarted(messageId)
        applyPopoverTransition(transition)
        if (transition.visualsChanged) {
            popoverView?.post { updatePopoverPosition() }
        }
    }

    fun onMessagePlaybackFinished(messageId: String?) {
        applyPopoverTransition(popoverController.onPlaybackFinished(messageId))
    }

    fun setMediaPausedIndicator(pausedForMedia: Boolean) {
        val transition = popoverController.onMediaPausedChanged(pausedForMedia)
        applyPopoverTransition(transition)
        if (transition.visualsChanged) {
            popoverView?.post { updatePopoverPosition() }
        }
    }

    fun onPopoverPreferenceChanged(enabled: Boolean) {
        if (!enabled) {
            dismissReplyPopover(messageId = null)
        }
    }

    fun dismissReplyPopover(messageId: String? = null) {
        val transition = popoverController.onDismiss(messageId)
        applyPopoverTimer(transition.timer)
        if (transition.shouldDismissView || (messageId == null && popoverView != null)) {
            detachPopoverView()
        }
    }

    private fun applyPopoverTransition(transition: PopoverTransition) {
        applyPopoverTimer(transition.timer)
        if (transition.shouldDismissView) {
            detachPopoverView()
            return
        }
        if (transition.visualsChanged) {
            refreshPopoverVisuals(transition.state)
        }
    }

    private fun applyPopoverTimer(command: PopoverTimerCommand) {
        when (command) {
            PopoverTimerCommand.NONE -> Unit
            PopoverTimerCommand.CANCEL -> mainHandler.removeCallbacks(popoverAutoDismissRunnable)
            PopoverTimerCommand.SCHEDULE_AUTO_DISMISS -> schedulePopoverAutoDismiss()
        }
    }

    private fun detachPopoverView() {
        mainHandler.removeCallbacks(popoverAutoDismissRunnable)
        val view = popoverView
        popoverView = null
        popoverParams = null
        if (view != null) {
            safeRemoveOverlayView(view, "reply popover")
        }
        if (isAttached) {
            val currentState = VoxLoopStateBus.state.value
            syncActionButtonsForState(currentState)
            syncQuickPickStripForState(currentState)
        }
    }

    private fun safeRemoveOverlayView(view: View, label: String) {
        val wm = windowManager ?: return
        try {
            wm.removeViewImmediate(view)
        } catch (_: IllegalArgumentException) {
            // Already detached.
        } catch (err: Exception) {
            Log.w(TAG, "removeViewImmediate failed for $label; falling back to removeView", err)
            runCatching { wm.removeView(view) }
                .onFailure { fallbackErr ->
                    if (fallbackErr !is IllegalArgumentException) {
                        Log.w(TAG, "Error detaching $label", fallbackErr)
                    }
                }
        }
    }

    private fun schedulePopoverAutoDismiss() {
        mainHandler.removeCallbacks(popoverAutoDismissRunnable)
        mainHandler.postDelayed(popoverAutoDismissRunnable, BubblePopoverLayout.AUTO_DISMISS_MS)
    }

    private fun refreshPopoverVisuals(state: PopoverLifecycleState) {
        val card = popoverView ?: return
        card.updateStatus(
            isSpeaking = state.isSpeaking,
            pausedForMedia = state.pausedForMedia,
            audioFinished = state.audioFinished,
        )
    }

    private fun updatePopoverPosition() {
        val card = popoverView ?: return
        val pParams = popoverParams ?: return
        if (!card.isAttachedToWindow) return
        val bounds = currentScreenBounds()
        val maxWidthPx = computePopoverMaxWidthPx(bounds)
        card.updateMaxWidth(maxWidthPx)
        val (w, h) = if (card.width > 0 && card.height > 0 && card.width <= maxWidthPx) {
            card.width to card.height
        } else {
            measurePopover(card, maxWidthPx)
        }
        val placement = computePopoverPlacement(bounds, w, h)
        if (pParams.x != placement.x || pParams.y != placement.y) {
            pParams.x = placement.x
            pParams.y = placement.y
            safeUpdatePopoverLayout(card, pParams)
        }
    }

    private fun computePopoverMaxWidthPx(bounds: ScreenBounds): Int {
        return BubblePopoverLayout.computeMaxWidthPx(
            screenWidthPx = bounds.width,
            bubbleSizePx = buttonDiameterPx,
            maxPreferredWidthPx = popoverMaxPreferredWidthPx,
            reservedHorizontalPx = popoverReservedHorizontalPx,
            safeLeftPx = bounds.leftInset + popoverSafeMarginPx,
            safeRightPx = bounds.width - bounds.rightInset - popoverSafeMarginPx,
        )
    }

    private fun computePopoverPlacement(
        bounds: ScreenBounds,
        popoverWidthPx: Int,
        popoverHeightPx: Int,
    ): BubblePopoverPlacement {
        val bParams = layoutParams
        val visualBubbleX = (bParams?.x ?: 0) + haloPaddingPx
        val visualBubbleY = (bParams?.y ?: 0) + haloPaddingPx
        return BubblePopoverLayout.computePlacement(
            screenWidthPx = bounds.width,
            screenHeightPx = bounds.height,
            safeLeftPx = bounds.leftInset + popoverSafeMarginPx,
            safeTopPx = bounds.topInset + popoverSafeMarginPx,
            safeRightPx = bounds.width - bounds.rightInset - popoverSafeMarginPx,
            safeBottomPx = bounds.height - bounds.bottomInset - popoverSafeMarginPx,
            bubbleX = visualBubbleX,
            bubbleY = visualBubbleY,
            bubbleSizePx = buttonDiameterPx,
            popoverWidthPx = popoverWidthPx,
            popoverHeightPx = popoverHeightPx,
            gapPx = popoverGapPx,
            maxPreferredWidthPx = popoverMaxPreferredWidthPx,
            reservedHorizontalPx = popoverReservedHorizontalPx,
        )
    }

    private fun measurePopover(card: View, maxWidthPx: Int): Pair<Int, Int> {
        val widthSpec = View.MeasureSpec.makeMeasureSpec(maxWidthPx, View.MeasureSpec.AT_MOST)
        val heightSpec = View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED)
        card.measure(widthSpec, heightSpec)
        return card.measuredWidth.coerceAtLeast(1) to card.measuredHeight.coerceAtLeast(1)
    }

    private fun safeUpdatePopoverLayout(view: View, params: WindowManager.LayoutParams) {
        val wm = windowManager ?: return
        try {
            wm.updateViewLayout(view, params)
        } catch (err: SecurityException) {
            Log.w(TAG, "Overlay permission revoked during popover update", err)
            dismissReplyPopover(messageId = null)
        } catch (err: WindowManager.BadTokenException) {
            Log.w(TAG, "Invalid overlay token during popover update", err)
            dismissReplyPopover(messageId = null)
        } catch (_: IllegalArgumentException) {
            // Already detached.
        } catch (err: Exception) {
            Log.w(TAG, "Unexpected error during popover layout update", err)
            dismissReplyPopover(messageId = null)
        }
    }

    private fun resolveSecondaryActionMode(state: VoxLoopServiceState): SecondaryActionMode = when {
        state.manualRecording -> SecondaryActionMode.MANUAL_CANCEL
        state.isPlayingTts -> SecondaryActionMode.TTS_STOP
        (state.alwaysListening && state.vadPhase == VadPhase.SPEAKING) || state.transcribing -> {
            SecondaryActionMode.HANDS_FREE_CANCEL
        }
        else -> SecondaryActionMode.NONE
    }

    private fun syncActionButtonsForState(state: VoxLoopServiceState) {
        if (!isAttached || !Settings.canDrawOverlays(context)) return
        when (val mode = resolveSecondaryActionMode(state)) {
            SecondaryActionMode.MANUAL_CANCEL -> {
                if (popoverController.activeMessageId() != null) {
                    dismissReplyPopover(messageId = null)
                }
                showRecordingActionButtons()
            }
            SecondaryActionMode.HANDS_FREE_CANCEL,
            SecondaryActionMode.TTS_STOP,
            -> {
                hideCameraButton()
                val bounds = currentScreenBounds()
                val cancelPlacement = computeBelowCancelPlacement(bounds)
                showCancelButton(
                    placement = cancelPlacement,
                    mode = mode,
                    playingAgentLabel = state.activePlayingAgentLabel(),
                )
            }
            SecondaryActionMode.NONE -> {
                if (cancelButtonView != null || cameraButtonView != null) {
                    hideRecordingActionButtons()
                }
            }
        }
    }

    private fun showRecordingActionButtons() {
        if (!isAttached || !Settings.canDrawOverlays(context)) return
        dismissReplyPopover(messageId = null)
        val bounds = currentScreenBounds()
        val cancelPlacement = computeCancelPlacement(bounds)
        showCancelButton(cancelPlacement, SecondaryActionMode.MANUAL_CANCEL)
        val cameraPlacement = computeCameraPlacement(bounds, cancelPlacement)
        showCameraButton(cameraPlacement)
    }

    private fun hideRecordingActionButtons() {
        hideCancelButton()
        hideCameraButton()
    }

    private fun updateRecordingActionButtonPositions() {
        val bounds = currentScreenBounds()
        val cancelPlacement = if (cancelButtonMode == SecondaryActionMode.MANUAL_CANCEL) {
            computeCancelPlacement(bounds)
        } else {
            computeBelowCancelPlacement(bounds)
        }
        cancelButtonView?.let { view ->
            val params = cancelButtonParams
            if (params != null) {
                cancelButtonPlacement = cancelPlacement
                val targetX = cancelPlacement.x - cancelWindowPaddingPx
                val targetY = cancelPlacement.y - cancelWindowPaddingPx
                if (params.x != targetX || params.y != targetY) {
                    params.x = targetX
                    params.y = targetY
                    safeUpdateCancelLayout(view, params)
                }
            }
        }
        cameraButtonView?.let { view ->
            val params = cameraButtonParams
            if (params != null) {
                val cameraPlacement = computeCameraPlacement(bounds, cancelPlacement)
                cameraButtonPlacement = cameraPlacement
                val targetX = cameraPlacement.x - cancelWindowPaddingPx
                val targetY = cameraPlacement.y - cancelWindowPaddingPx
                if (params.x != targetX || params.y != targetY) {
                    params.x = targetX
                    params.y = targetY
                    safeUpdateCameraLayout(view, params)
                }
            }
        }
    }

    @SuppressLint("ClickableViewAccessibility")
    private fun showCancelButton(
        placement: BubbleCancelPlacement,
        mode: SecondaryActionMode,
        playingAgentLabel: String? = null,
    ) {
        cancelButtonPlacement = placement
        cancelButtonMode = mode
        val accessibilityLabel = if (mode == SecondaryActionMode.TTS_STOP) {
            if (!playingAgentLabel.isNullOrBlank()) {
                "Stop $playingAgentLabel speaking"
            } else {
                "Stop agent speech"
            }
        } else {
            "Cancel recording"
        }

        val existingView = cancelButtonView
        val existingParams = cancelButtonParams
        if (existingView != null && existingParams != null) {
            existingView.contentDescription = accessibilityLabel
            existingParams.x = placement.x - cancelWindowPaddingPx
            existingParams.y = placement.y - cancelWindowPaddingPx
            safeUpdateCancelLayout(existingView, existingParams)
            return
        }

        val cancelView = CancelBubbleButtonView(
            context = context,
            buttonDiameterPx = cancelButtonSizePx.toFloat(),
            paddingPx = cancelWindowPaddingPx.toFloat(),
        ).apply {
            contentDescription = accessibilityLabel
        }
        cancelView.setOnTouchListener { v, event ->
            val currentPlacement = cancelButtonPlacement ?: return@setOnTouchListener false
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    cancelView.setHighlighted(true)
                    v.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                    true
                }
                MotionEvent.ACTION_MOVE -> {
                    val inside = BubbleCancelLayout.isPointInsideCancelTarget(
                        rawX = event.rawX,
                        rawY = event.rawY,
                        cancelX = currentPlacement.x,
                        cancelY = currentPlacement.y,
                        cancelSizePx = cancelButtonSizePx,
                        extraSlopPx = cancelTouchSlopPx,
                    )
                    cancelView.setHighlighted(inside)
                    true
                }
                MotionEvent.ACTION_UP -> {
                    val inside = BubbleCancelLayout.isPointInsideCancelTarget(
                        rawX = event.rawX,
                        rawY = event.rawY,
                        cancelX = currentPlacement.x,
                        cancelY = currentPlacement.y,
                        cancelSizePx = cancelButtonSizePx,
                        extraSlopPx = cancelTouchSlopPx,
                    )
                    cancelView.setHighlighted(false)
                    if (inside) {
                        performCancelHaptic(v)
                        hideRecordingActionButtons()
                        when {
                            isManualRecordingActive() -> onCancelManualRecording()
                            lastServiceState.isPlayingTts -> onStopTtsPlayback()
                            else -> onCancelHandsFreeUtterance()
                        }
                    }
                    true
                }
                MotionEvent.ACTION_CANCEL -> {
                    cancelView.setHighlighted(false)
                    true
                }
                else -> false
            }
        }

        val params = WindowManager.LayoutParams(
            cancelWindowSizePx,
            cancelWindowSizePx,
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            android.graphics.PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.START
            x = placement.x - cancelWindowPaddingPx
            y = placement.y - cancelWindowPaddingPx
        }

        cancelView.alpha = 0f
        cancelView.scaleX = 0.78f
        cancelView.scaleY = 0.78f

        val wm = windowManager ?: run {
            cancelButtonPlacement = null
            return
        }
        try {
            wm.addView(cancelView, params)
            cancelButtonView = cancelView
            cancelButtonParams = params
            cancelView.animate()
                .alpha(1f)
                .scaleX(1f)
                .scaleY(1f)
                .setDuration(CANCEL_APPEAR_ANIMATION_MS)
                .setInterpolator(DecelerateInterpolator())
                .start()
        } catch (err: SecurityException) {
            Log.w(TAG, "Overlay permission revoked while showing cancel button", err)
            cancelButtonPlacement = null
        } catch (err: WindowManager.BadTokenException) {
            Log.w(TAG, "WindowManager rejected cancel button overlay token", err)
            cancelButtonPlacement = null
        } catch (err: Exception) {
            Log.w(TAG, "Failed to attach cancel button overlay", err)
            cancelButtonPlacement = null
        }
    }

    private fun hideCancelButton() {
        cancelButtonPlacement = null
        cancelButtonMode = SecondaryActionMode.NONE
        val view = cancelButtonView
        cancelButtonView = null
        cancelButtonParams = null
        if (view != null) {
            view.animate().cancel()
            view.stopAnimations()
            safeRemoveOverlayView(view, "cancel button")
        }
    }

    @SuppressLint("ClickableViewAccessibility")
    private fun showCameraButton(placement: BubbleCancelPlacement) {
        cameraButtonPlacement = placement

        val existingView = cameraButtonView
        val existingParams = cameraButtonParams
        if (existingView != null && existingParams != null) {
            existingView.setAttached(hasPendingScreenshotAttachment())
            existingParams.x = placement.x - cancelWindowPaddingPx
            existingParams.y = placement.y - cancelWindowPaddingPx
            safeUpdateCameraLayout(existingView, existingParams)
            return
        }

        val cameraView = CameraBubbleButtonView(
            context = context,
            buttonDiameterPx = cancelButtonSizePx.toFloat(),
            paddingPx = cancelWindowPaddingPx.toFloat(),
        ).apply {
            setAttached(hasPendingScreenshotAttachment())
        }
        cameraView.setOnTouchListener { v, event ->
            val currentPlacement = cameraButtonPlacement ?: return@setOnTouchListener false
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    cameraView.setHighlighted(true)
                    v.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                    true
                }
                MotionEvent.ACTION_MOVE -> {
                    val inside = BubbleCancelLayout.isPointInsideCancelTarget(
                        rawX = event.rawX,
                        rawY = event.rawY,
                        cancelX = currentPlacement.x,
                        cancelY = currentPlacement.y,
                        cancelSizePx = cancelButtonSizePx,
                        extraSlopPx = cancelTouchSlopPx,
                    )
                    cameraView.setHighlighted(inside)
                    true
                }
                MotionEvent.ACTION_UP -> {
                    val inside = BubbleCancelLayout.isPointInsideCancelTarget(
                        rawX = event.rawX,
                        rawY = event.rawY,
                        cancelX = currentPlacement.x,
                        cancelY = currentPlacement.y,
                        cancelSizePx = cancelButtonSizePx,
                        extraSlopPx = cancelTouchSlopPx,
                    )
                    cameraView.setHighlighted(false)
                    if (inside) {
                        onCameraCaptureRequested()
                    }
                    true
                }
                MotionEvent.ACTION_CANCEL -> {
                    cameraView.setHighlighted(false)
                    true
                }
                else -> false
            }
        }

        val params = WindowManager.LayoutParams(
            cancelWindowSizePx,
            cancelWindowSizePx,
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            android.graphics.PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.START
            x = placement.x - cancelWindowPaddingPx
            y = placement.y - cancelWindowPaddingPx
        }

        cameraView.alpha = 0f
        cameraView.scaleX = 0.78f
        cameraView.scaleY = 0.78f

        val wm = windowManager ?: run {
            cameraButtonPlacement = null
            return
        }
        try {
            wm.addView(cameraView, params)
            cameraButtonView = cameraView
            cameraButtonParams = params
            cameraView.animate()
                .alpha(1f)
                .scaleX(1f)
                .scaleY(1f)
                .setDuration(CANCEL_APPEAR_ANIMATION_MS)
                .setInterpolator(DecelerateInterpolator())
                .start()
        } catch (err: SecurityException) {
            Log.w(TAG, "Overlay permission revoked while showing camera button", err)
            cameraButtonPlacement = null
        } catch (err: WindowManager.BadTokenException) {
            Log.w(TAG, "WindowManager rejected camera button overlay token", err)
            cameraButtonPlacement = null
        } catch (err: Exception) {
            Log.w(TAG, "Failed to attach camera button overlay", err)
            cameraButtonPlacement = null
        }
    }

    private fun hideCameraButton() {
        cameraButtonPlacement = null
        val view = cameraButtonView
        cameraButtonView = null
        cameraButtonParams = null
        if (view != null) {
            view.animate().cancel()
            view.stopAnimations()
            safeRemoveOverlayView(view, "camera button")
        }
    }

    private fun shouldShowQuickPickStrip(state: VoxLoopServiceState): Boolean {
        if (!isAttached || !Settings.canDrawOverlays(context)) return false
        if (popoverView != null) return false
        val isLive = state.manualRecording ||
            (state.alwaysListening && state.vadPhase == VadPhase.SPEAKING) ||
            state.transcribing
        if (!isLive) return false
        if (!state.pinnedPeer.isNullOrBlank()) return true
        if (!VoxLoopPrefs.isLiveTargetPreviewEnabled(context)) return false
        return state.quickPickSessions.isNotEmpty()
    }

    private fun syncQuickPickStripForState(state: VoxLoopServiceState) {
        if (!shouldShowQuickPickStrip(state)) {
            hideQuickPickStrip()
            return
        }
        val wm = windowManager ?: return
        val bounds = currentScreenBounds()
        val visualBubbleX = (layoutParams?.x ?: 0) + haloPaddingPx
        val alignRight = (visualBubbleX + buttonDiameterPx / 2) >= bounds.width / 2
        val chips = state.quickPickSessions.take(3)
        val pinnedLabel = state.activePinnedDisplayLabel()

        val existing = quickPickStripView
        if (existing != null) {
            val changed = existing.bind(
                sessions = chips,
                activePeer = state.liveTargetPeer,
                locked = state.liveTargetLocked,
                alignRight = alignRight,
                pinnedLabel = pinnedLabel,
            )
            updateQuickPickStripPosition()
            if (changed) {
                existing.post { updateQuickPickStripPosition() }
            }
            return
        }

        val strip = QuickPickTargetStripView(
            context = context,
            onChipSelected = { peer -> onSelectLiveTargetOverride(peer) },
            onClearPinnedTarget = { onClearPinnedTarget() },
        )
        strip.bind(
            sessions = chips,
            activePeer = state.liveTargetPeer,
            locked = state.liveTargetLocked,
            alignRight = alignRight,
            pinnedLabel = pinnedLabel,
        )

        val (measuredW, measuredH) = measureQuickPickStrip(strip, bounds)
        val placement = computeQuickPickPlacement(bounds, measuredW, measuredH)
        val params = WindowManager.LayoutParams(
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            android.graphics.PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.START
            x = placement.x
            y = placement.y
        }

        strip.alpha = 0f
        try {
            wm.addView(strip, params)
            quickPickStripView = strip
            quickPickStripParams = params
            strip.animate()
                .alpha(1f)
                .setDuration(CANCEL_APPEAR_ANIMATION_MS)
                .setInterpolator(DecelerateInterpolator())
                .start()
            strip.post { updateQuickPickStripPosition() }
        } catch (err: SecurityException) {
            Log.w(TAG, "Overlay permission revoked while showing quick-pick target strip", err)
        } catch (err: WindowManager.BadTokenException) {
            Log.w(TAG, "WindowManager rejected quick-pick target strip overlay token", err)
        } catch (err: Exception) {
            Log.w(TAG, "Failed to attach quick-pick target strip overlay", err)
        }
    }

    private fun hideQuickPickStrip() {
        val view = quickPickStripView
        quickPickStripView = null
        quickPickStripParams = null
        if (view != null) {
            view.animate().cancel()
            safeRemoveOverlayView(view, "quick-pick target strip")
        }
    }

    private fun updateQuickPickStripPosition() {
        val strip = quickPickStripView ?: return
        val params = quickPickStripParams ?: return
        if (!strip.isAttachedToWindow) return
        val bounds = currentScreenBounds()
        val visualBubbleX = (layoutParams?.x ?: 0) + haloPaddingPx
        val alignRight = (visualBubbleX + buttonDiameterPx / 2) >= bounds.width / 2
        strip.updateAlignment(alignRight)
        val (w, h) = measureQuickPickStrip(strip, bounds)
        val placement = computeQuickPickPlacement(bounds, w, h)
        if (params.x != placement.x || params.y != placement.y) {
            params.x = placement.x
            params.y = placement.y
            safeUpdateQuickPickLayout(strip, params)
        }
    }

    private fun measureQuickPickStrip(strip: View, bounds: ScreenBounds): Pair<Int, Int> {
        val maxWidthPx = (bounds.width - bounds.leftInset - bounds.rightInset - popoverSafeMarginPx * 2)
            .coerceAtLeast(1)
        val widthSpec = View.MeasureSpec.makeMeasureSpec(maxWidthPx, View.MeasureSpec.AT_MOST)
        val heightSpec = View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED)
        strip.measure(widthSpec, heightSpec)
        return strip.measuredWidth.coerceAtLeast(1) to strip.measuredHeight.coerceAtLeast(1)
    }

    private fun computeQuickPickPlacement(
        bounds: ScreenBounds,
        stripWidthPx: Int,
        stripHeightPx: Int,
    ): BubbleQuickPickPlacement {
        val bParams = layoutParams
        val visualBubbleX = (bParams?.x ?: 0) + haloPaddingPx
        val visualBubbleY = (bParams?.y ?: 0) + haloPaddingPx
        val cancelY = cancelButtonPlacement?.y
        val cameraY = cameraButtonPlacement?.y
        val occupiedTop = minOf(
            visualBubbleY,
            cancelY ?: visualBubbleY,
            cameraY ?: visualBubbleY,
        )
        val occupiedBottom = maxOf(
            visualBubbleY + buttonDiameterPx,
            cancelY?.plus(cancelButtonSizePx) ?: (visualBubbleY + buttonDiameterPx),
            cameraY?.plus(cancelButtonSizePx) ?: (visualBubbleY + buttonDiameterPx),
        )
        return BubbleQuickPickLayout.computePlacement(
            screenWidthPx = bounds.width,
            safeLeftPx = bounds.leftInset + popoverSafeMarginPx,
            safeTopPx = bounds.topInset + popoverSafeMarginPx,
            safeRightPx = bounds.width - bounds.rightInset - popoverSafeMarginPx,
            safeBottomPx = bounds.height - bounds.bottomInset - popoverSafeMarginPx,
            bubbleX = visualBubbleX,
            bubbleY = visualBubbleY,
            bubbleSizePx = buttonDiameterPx,
            stripWidthPx = stripWidthPx,
            stripHeightPx = stripHeightPx,
            gapPx = quickPickGapPx,
            occupiedTopPx = occupiedTop,
            occupiedBottomPx = occupiedBottom,
        )
    }

    private fun safeUpdateQuickPickLayout(view: View, params: WindowManager.LayoutParams) {
        val wm = windowManager ?: return
        try {
            wm.updateViewLayout(view, params)
        } catch (err: SecurityException) {
            Log.w(TAG, "Overlay permission revoked during quick-pick strip update", err)
            hideQuickPickStrip()
        } catch (err: WindowManager.BadTokenException) {
            Log.w(TAG, "Invalid overlay token during quick-pick strip update", err)
            hideQuickPickStrip()
        } catch (_: IllegalArgumentException) {
            // Already detached.
        } catch (err: Exception) {
            Log.w(TAG, "Unexpected error during quick-pick strip layout update", err)
            hideQuickPickStrip()
        }
    }

    private fun computeCancelPlacement(bounds: ScreenBounds): BubbleCancelPlacement {
        val bParams = layoutParams
        val visualBubbleX = (bParams?.x ?: 0) + haloPaddingPx
        val visualBubbleY = (bParams?.y ?: 0) + haloPaddingPx
        return BubbleCancelLayout.computePlacement(
            screenWidthPx = bounds.width,
            screenHeightPx = bounds.height,
            safeLeftPx = bounds.leftInset + popoverSafeMarginPx,
            safeTopPx = bounds.topInset + popoverSafeMarginPx,
            safeRightPx = bounds.width - bounds.rightInset - popoverSafeMarginPx,
            safeBottomPx = bounds.height - bounds.bottomInset - popoverSafeMarginPx,
            bubbleX = visualBubbleX,
            bubbleY = visualBubbleY,
            bubbleSizePx = buttonDiameterPx,
            cancelSizePx = cancelButtonSizePx,
            gapPx = cancelGapPx,
        )
    }

    private fun computeBelowCancelPlacement(bounds: ScreenBounds): BubbleCancelPlacement {
        val bParams = layoutParams
        val visualBubbleX = (bParams?.x ?: 0) + haloPaddingPx
        val visualBubbleY = (bParams?.y ?: 0) + haloPaddingPx
        return BubbleCancelLayout.computeBelowPlacement(
            screenWidthPx = bounds.width,
            screenHeightPx = bounds.height,
            safeLeftPx = bounds.leftInset + popoverSafeMarginPx,
            safeTopPx = bounds.topInset + popoverSafeMarginPx,
            safeRightPx = bounds.width - bounds.rightInset - popoverSafeMarginPx,
            safeBottomPx = bounds.height - bounds.bottomInset - popoverSafeMarginPx,
            bubbleX = visualBubbleX,
            bubbleY = visualBubbleY,
            bubbleSizePx = buttonDiameterPx,
            cancelSizePx = cancelButtonSizePx,
            gapPx = cancelGapPx,
        )
    }

    private fun computeCameraPlacement(
        bounds: ScreenBounds,
        cancelPlacement: BubbleCancelPlacement,
    ): BubbleCancelPlacement {
        return BubbleCancelLayout.computeCameraPlacement(
            safeLeftPx = bounds.leftInset + popoverSafeMarginPx,
            safeTopPx = bounds.topInset + popoverSafeMarginPx,
            safeRightPx = bounds.width - bounds.rightInset - popoverSafeMarginPx,
            safeBottomPx = bounds.height - bounds.bottomInset - popoverSafeMarginPx,
            cancelPlacement = cancelPlacement,
            cancelSizePx = cancelButtonSizePx,
            cameraSizePx = cancelButtonSizePx,
            gapPx = cameraGapPx,
        )
    }

    private fun safeUpdateCancelLayout(view: View, params: WindowManager.LayoutParams) {
        val wm = windowManager ?: return
        try {
            wm.updateViewLayout(view, params)
        } catch (err: SecurityException) {
            Log.w(TAG, "Overlay permission revoked during cancel button update", err)
            hideCancelButton()
        } catch (err: WindowManager.BadTokenException) {
            Log.w(TAG, "Invalid overlay token during cancel button update", err)
            hideCancelButton()
        } catch (_: IllegalArgumentException) {
            // Already detached.
        } catch (err: Exception) {
            Log.w(TAG, "Unexpected error during cancel button layout update", err)
            hideCancelButton()
        }
    }

    private fun safeUpdateCameraLayout(view: View, params: WindowManager.LayoutParams) {
        val wm = windowManager ?: return
        try {
            wm.updateViewLayout(view, params)
        } catch (err: SecurityException) {
            Log.w(TAG, "Overlay permission revoked during camera button update", err)
            hideCameraButton()
        } catch (err: WindowManager.BadTokenException) {
            Log.w(TAG, "Invalid overlay token during camera button update", err)
            hideCameraButton()
        } catch (_: IllegalArgumentException) {
            // Already detached.
        } catch (err: Exception) {
            Log.w(TAG, "Unexpected error during camera button layout update", err)
            hideCameraButton()
        }
    }

    private fun performCancelHaptic(view: View?) {
        val cancelFeedback = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            HapticFeedbackConstants.REJECT
        } else {
            HapticFeedbackConstants.KEYBOARD_TAP
        }
        view?.performHapticFeedback(cancelFeedback)
    }

    @SuppressLint("ClickableViewAccessibility")
    private fun attachTouchListener(view: FloatingBubbleButtonView) {
        view.setOnTouchListener { v, event ->
            val params = layoutParams ?: return@setOnTouchListener false
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    snapAnimator?.cancel()
                    snapAnimator = null
                    dragStartWindowX = params.x
                    dragStartWindowY = params.y
                    dragStartRawX = event.rawX
                    dragStartRawY = event.rawY

                    val result = gesture.onDown(
                        rawX = event.rawX,
                        rawY = event.rawY,
                        nowMs = SystemClock.elapsedRealtime(),
                        isAlreadyRecording = isManualRecordingActive(),
                    )
                    applyGestureResult(result, v)
                    true
                }
                MotionEvent.ACTION_MOVE -> {
                    val result = gesture.onMove(event.rawX, event.rawY)
                    applyGestureResult(result, v)
                    if (result.drag == BubbleDragCommand.START_AND_MOVE ||
                        result.drag == BubbleDragCommand.MOVE
                    ) {
                        moveWindowDuringDrag(event.rawX, event.rawY)
                    }
                    true
                }
                MotionEvent.ACTION_UP -> {
                    val result = gesture.onUp(SystemClock.elapsedRealtime())
                    applyGestureResult(result, v)
                    true
                }
                MotionEvent.ACTION_CANCEL -> {
                    val result = gesture.onCancel()
                    applyGestureResult(result, v)
                    true
                }
                else -> false
            }
        }
    }

    private fun applyGestureResult(result: BubbleGestureResult, view: View?) {
        when (result.recording) {
            BubbleRecordingCommand.NONE -> Unit
            BubbleRecordingCommand.START -> {
                if (onStartManualRecording()) {
                    view?.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                    dismissReplyPopover(messageId = null)
                    showRecordingActionButtons()
                }
            }
            BubbleRecordingCommand.STOP_AND_SEND -> {
                hideRecordingActionButtons()
                val confirmFeedback = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    HapticFeedbackConstants.CONFIRM
                } else {
                    HapticFeedbackConstants.KEYBOARD_TAP
                }
                view?.performHapticFeedback(confirmFeedback)
                onStopManualRecordingAndSend()
            }
        }

        when (result.drag) {
            BubbleDragCommand.START_AND_MOVE -> bubbleView?.setDragging(true)
            BubbleDragCommand.FINISH_AND_SNAP -> {
                bubbleView?.setDragging(false)
                snapToNearestEdgeAndPersist()
            }
            BubbleDragCommand.NONE,
            BubbleDragCommand.MOVE -> Unit
        }
    }

    private fun moveWindowDuringDrag(rawX: Float, rawY: Float) {
        val view = bubbleView ?: return
        val params = layoutParams ?: return
        val bounds = currentScreenBounds()
        val dx = (rawX - dragStartRawX).roundToInt()
        val dy = (rawY - dragStartRawY).roundToInt()
        val (clampedX, clampedY) = BubbleEdgeSnap.clampDuringDrag(
            rawWindowX = dragStartWindowX + dx,
            rawWindowY = dragStartWindowY + dy,
            windowSizePx = windowSizePx,
            screenWidthPx = bounds.width,
            screenHeightPx = bounds.height,
            topInsetPx = bounds.topInset,
            bottomInsetPx = bounds.bottomInset,
        )
        params.x = clampedX
        params.y = clampedY
        safeUpdateLayout(view, params)
        updatePopoverPosition()
        updateRecordingActionButtonPositions()
        updateQuickPickStripPosition()
    }

    private fun snapToNearestEdgeAndPersist() {
        val view = bubbleView ?: return
        val params = layoutParams ?: return
        val bounds = currentScreenBounds()
        val target = BubbleEdgeSnap.snapToEdge(
            currentX = params.x,
            currentY = params.y,
            windowSizePx = windowSizePx,
            screenWidthPx = bounds.width,
            screenHeightPx = bounds.height,
            edgeMarginPx = windowEdgeMarginPx,
            topInsetPx = bounds.topInset,
            bottomInsetPx = bounds.bottomInset,
        )
        prefs.saveBubblePosition(target.x, target.y, target.snapRight)

        val startX = params.x
        val startY = params.y
        snapAnimator?.cancel()
        if (startX == target.x && startY == target.y) {
            updatePopoverPosition()
            updateRecordingActionButtonPositions()
            updateQuickPickStripPosition()
            return
        }
        snapAnimator = ValueAnimator.ofFloat(0f, 1f).apply {
            duration = SNAP_ANIMATION_MS
            interpolator = DecelerateInterpolator()
            addUpdateListener { anim ->
                val curView = bubbleView ?: return@addUpdateListener
                val curParams = layoutParams ?: return@addUpdateListener
                val frac = anim.animatedValue as Float
                curParams.x = (startX + (target.x - startX) * frac).roundToInt()
                curParams.y = (startY + (target.y - startY) * frac).roundToInt()
                safeUpdateLayout(curView, curParams)
                updatePopoverPosition()
                updateRecordingActionButtonPositions()
                updateQuickPickStripPosition()
            }
            start()
        }
    }

    private fun reapplyEdgeSnapForCurrentScreen() {
        val view = bubbleView ?: return
        val params = layoutParams ?: return
        val bounds = currentScreenBounds()
        val desiredY = if (prefs.hasSavedBubblePosition()) prefs.bubbleY else params.y
        val target = BubbleEdgeSnap.clampForEdge(
            snapRight = prefs.bubbleSnapRight,
            desiredY = desiredY,
            windowSizePx = windowSizePx,
            screenWidthPx = bounds.width,
            screenHeightPx = bounds.height,
            edgeMarginPx = windowEdgeMarginPx,
            topInsetPx = bounds.topInset,
            bottomInsetPx = bounds.bottomInset,
        )
        params.x = target.x
        params.y = target.y
        safeUpdateLayout(view, params)
        updatePopoverPosition()
        updateRecordingActionButtonPositions()
        updateQuickPickStripPosition()
    }

    private fun safeUpdateLayout(view: View, params: WindowManager.LayoutParams) {
        val wm = windowManager ?: return
        try {
            wm.updateViewLayout(view, params)
        } catch (err: SecurityException) {
            Log.w(TAG, "Overlay permission revoked during layout update", err)
            hide()
        } catch (err: WindowManager.BadTokenException) {
            Log.w(TAG, "Invalid overlay token during layout update", err)
            hide()
        } catch (_: IllegalArgumentException) {
            // View already detached.
        } catch (err: Exception) {
            Log.w(TAG, "Unexpected error during bubble layout update", err)
            hide()
        }
    }

    private fun startObservingState(view: FloatingBubbleButtonView) {
        stateCollectJob?.cancel()
        uiScope?.cancel()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate + uiErrorHandler)
        uiScope = scope
        stateCollectJob = scope.launch {
            VoxLoopStateBus.state.collect { state ->
                lastServiceState = state
                view.updateFromState(state)
                syncActionButtonsForState(state)
                syncQuickPickStripForState(state)
            }
        }
    }

    private fun registerConfigCallbacks() {
        if (configCallbacks != null) return
        val cb = object : ComponentCallbacks {
            override fun onConfigurationChanged(newConfig: Configuration) {
                mainHandler.post { reapplyEdgeSnapForCurrentScreen() }
            }

            override fun onLowMemory() = Unit
        }
        configCallbacks = cb
        context.applicationContext.registerComponentCallbacks(cb)
    }

    private fun unregisterConfigCallbacks() {
        val cb = configCallbacks ?: return
        configCallbacks = null
        runCatching { context.applicationContext.unregisterComponentCallbacks(cb) }
    }

    private fun computeInitialPosition(bounds: ScreenBounds): BubblePosition {
        return if (prefs.hasSavedBubblePosition()) {
            BubbleEdgeSnap.clampForEdge(
                snapRight = prefs.bubbleSnapRight,
                desiredY = prefs.bubbleY,
                windowSizePx = windowSizePx,
                screenWidthPx = bounds.width,
                screenHeightPx = bounds.height,
                edgeMarginPx = windowEdgeMarginPx,
                topInsetPx = bounds.topInset,
                bottomInsetPx = bounds.bottomInset,
            )
        } else {
            val defaultY = (bounds.height * DEFAULT_Y_FRACTION).roundToInt() - windowSizePx / 2
            BubbleEdgeSnap.clampForEdge(
                snapRight = true,
                desiredY = defaultY,
                windowSizePx = windowSizePx,
                screenWidthPx = bounds.width,
                screenHeightPx = bounds.height,
                edgeMarginPx = windowEdgeMarginPx,
                topInsetPx = bounds.topInset,
                bottomInsetPx = bounds.bottomInset,
            )
        }
    }

    private data class ScreenBounds(
        val width: Int,
        val height: Int,
        val leftInset: Int,
        val topInset: Int,
        val rightInset: Int,
        val bottomInset: Int,
    )

    private fun currentScreenBounds(): ScreenBounds {
        val wm = windowManager
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R && wm != null) {
            val resolved = runCatching {
                val metrics = wm.currentWindowMetrics
                val bounds = metrics.bounds
                val insets = metrics.windowInsets.getInsetsIgnoringVisibility(
                    WindowInsets.Type.statusBars() or
                        WindowInsets.Type.navigationBars() or
                        WindowInsets.Type.displayCutout(),
                )
                ScreenBounds(
                    width = bounds.width().coerceAtLeast(windowSizePx),
                    height = bounds.height().coerceAtLeast(windowSizePx),
                    leftInset = insets.left,
                    topInset = insets.top,
                    rightInset = insets.right,
                    bottomInset = insets.bottom,
                )
            }.getOrNull()
            if (resolved != null) return resolved
        }
        val dm = context.resources.displayMetrics
        return ScreenBounds(
            width = dm.widthPixels.coerceAtLeast(windowSizePx),
            height = dm.heightPixels.coerceAtLeast(windowSizePx),
            leftInset = 0,
            topInset = dpToPx(24f),
            rightInset = 0,
            bottomInset = dpToPx(24f),
        )
    }

    private fun dpToPx(dp: Float): Int = dpToPxFloat(dp).roundToInt()

    private fun dpToPxFloat(dp: Float): Float = TypedValue.applyDimension(
        TypedValue.COMPLEX_UNIT_DIP,
        dp,
        context.resources.displayMetrics,
    ).coerceAtLeast(dp * density)

    companion object {
        private const val TAG = "FloatingPttBubble"
        private const val BUTTON_DIAMETER_DP = 58f
        private const val HALO_PADDING_DP = 4f
        private const val VISUAL_EDGE_MARGIN_DP = 12f
        private const val POPOVER_SAFE_MARGIN_DP = 8f
        private const val CANCEL_WINDOW_PADDING_DP = 4f
        private const val DEFAULT_Y_FRACTION = 0.62f
        private const val SNAP_ANIMATION_MS = 180L
        private const val CANCEL_APPEAR_ANIMATION_MS = 130L
    }
}

/**
 * ScrollView capped at [maxHeightPx] so short replies shrink cleanly to `WRAP_CONTENT` while
 * longer replies remain scrollable without blowing up the overlay.
 */
private class MaxHeightScrollView(
    context: Context,
    private val maxHeightPx: Int,
) : ScrollView(context) {
    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val cappedHeightSpec = MeasureSpec.makeMeasureSpec(maxHeightPx, MeasureSpec.AT_MOST)
        super.onMeasure(widthMeasureSpec, cappedHeightSpec)
    }
}

/**
 * Hardware-Synth Matte Carbon reply text popover anchored next to the floating PTT bubble.
 * Uses a uniform 1dp border (#2E2E38) with zero colored side/top/bottom accent bars.
 */
private class ReplyPopoverCardView(
    context: Context,
    private val onDismissClicked: () -> Unit,
    private val onBodyClicked: () -> Unit,
    private val onLinkClicked: (label: String, url: String) -> Unit,
) : LinearLayout(context) {

    private val density = context.resources.displayMetrics.density
    private val statusDotDrawable = GradientDrawable().apply {
        shape = GradientDrawable.OVAL
    }
    private val statusDot: View
    private val tvSender: TextView
    private val tvPausedPill: TextView
    private val btnDismiss: TextView
    private val bodyScroll: MaxHeightScrollView
    private val tvBody: TextView
    private val linksScroll: HorizontalScrollView
    private val linksContainer: LinearLayout

    private var maxWidthPx: Int = dpToPx(BubblePopoverLayout.MAX_WIDTH_DP)

    init {
        orientation = VERTICAL
        elevation = dpToPxFloat(10f)
        isClickable = true
        isFocusable = false
        background = GradientDrawable().apply {
            shape = GradientDrawable.RECTANGLE
            cornerRadius = dpToPxFloat(16f)
            setColor(Color.argb(242, 0x16, 0x16, 0x1B)) // #16161B @ ~0.95 alpha
            setStroke(dpToPx(1f), Color.parseColor("#2E2E38"))
        }
        setPadding(dpToPx(12f), dpToPx(10f), dpToPx(10f), dpToPx(10f))
        setOnClickListener { onBodyClicked() }

        // Header row: status dot + sender + optional "Paused · media" pill + dismiss button
        val headerRow = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            layoutParams = LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT)
        }

        statusDot = View(context).apply {
            val dotPx = dpToPx(7f)
            layoutParams = LayoutParams(dotPx, dotPx).apply {
                marginEnd = dpToPx(7f)
            }
            background = statusDotDrawable
        }
        headerRow.addView(statusDot)

        tvSender = TextView(context).apply {
            layoutParams = LayoutParams(0, LayoutParams.WRAP_CONTENT, 1f).apply {
                marginEnd = dpToPx(6f)
            }
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setTextColor(Color.parseColor("#F4F4F5"))
            typeface = Typeface.DEFAULT_BOLD
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
        }
        headerRow.addView(tvSender)

        tvPausedPill = TextView(context).apply {
            layoutParams = LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.WRAP_CONTENT).apply {
                marginEnd = dpToPx(4f)
            }
            text = "Paused · media"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 10f)
            setTextColor(Color.parseColor("#FF6B35"))
            typeface = Typeface.DEFAULT_BOLD
            setPadding(dpToPx(6f), dpToPx(2f), dpToPx(6f), dpToPx(2f))
            background = GradientDrawable().apply {
                shape = GradientDrawable.RECTANGLE
                cornerRadius = dpToPxFloat(999f)
                setColor(Color.parseColor("#2BFF6B35"))
                setStroke(dpToPx(1f), Color.parseColor("#59FF6B35"))
            }
            visibility = View.GONE
        }
        headerRow.addView(tvPausedPill)

        btnDismiss = TextView(context).apply {
            val hitPx = dpToPx(28f)
            layoutParams = LayoutParams(hitPx, hitPx)
            gravity = Gravity.CENTER
            text = "×"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 17f)
            setTextColor(Color.parseColor("#A1A1AA"))
            contentDescription = "Dismiss reply preview"
            isClickable = true
            isFocusable = false
            setOnClickListener { onDismissClicked() }
        }
        headerRow.addView(btnDismiss)
        addView(headerRow)

        // Scrollable body text
        bodyScroll = MaxHeightScrollView(context, dpToPx(BubblePopoverLayout.MAX_BODY_HEIGHT_DP)).apply {
            layoutParams = LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT).apply {
                topMargin = dpToPx(4f)
            }
            isVerticalScrollBarEnabled = true
            overScrollMode = View.OVER_SCROLL_IF_CONTENT_SCROLLS
        }

        tvBody = TextView(context).apply {
            layoutParams = ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            )
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f)
            setTextColor(Color.parseColor("#E4E4E7"))
            setLineSpacing(0f, 1.25f)
            setOnClickListener { onBodyClicked() }
        }
        bodyScroll.addView(tvBody)
        addView(bodyScroll)

        // Optional link chips row
        linksScroll = HorizontalScrollView(context).apply {
            layoutParams = LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT).apply {
                topMargin = dpToPx(8f)
            }
            isHorizontalScrollBarEnabled = false
            visibility = View.GONE
        }
        linksContainer = LinearLayout(context).apply {
            orientation = HORIZONTAL
            layoutParams = ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            )
        }
        linksScroll.addView(linksContainer)
        addView(linksScroll)
    }

    fun updateMaxWidth(newMaxWidthPx: Int) {
        if (maxWidthPx != newMaxWidthPx) {
            maxWidthPx = newMaxWidthPx.coerceAtLeast(1)
            requestLayout()
        }
    }

    fun bind(
        message: BubblePopoverMessage,
        maxWidthPx: Int,
        isSpeaking: Boolean,
        pausedForMedia: Boolean,
        audioFinished: Boolean,
    ) {
        this.maxWidthPx = maxWidthPx.coerceAtLeast(1)
        tvSender.text = message.senderLabel.ifBlank { "Agent" }
        tvBody.text = message.spokenText
        bodyScroll.scrollTo(0, 0)

        linksContainer.removeAllViews()
        val safeLinks = message.links.filter { UrlValidator.isSafeHttpUrl(it.url) }
        if (safeLinks.isNotEmpty()) {
            safeLinks.forEachIndexed { idx, link ->
                val chip = TextView(context).apply {
                    layoutParams = LayoutParams(
                        LayoutParams.WRAP_CONTENT,
                        LayoutParams.WRAP_CONTENT,
                    ).apply {
                        if (idx > 0) marginStart = dpToPx(6f)
                    }
                    val display = link.label.ifBlank { link.url }
                    text = "↗ $display"
                    maxLines = 1
                    ellipsize = TextUtils.TruncateAt.END
                    maxWidth = dpToPx(200f)
                    setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f)
                    setTextColor(Color.parseColor("#FF6B35"))
                    typeface = Typeface.DEFAULT_BOLD
                    setPadding(dpToPx(10f), dpToPx(5f), dpToPx(10f), dpToPx(5f))
                    background = GradientDrawable().apply {
                        shape = GradientDrawable.RECTANGLE
                        cornerRadius = dpToPxFloat(999f)
                        setColor(Color.parseColor("#22222A"))
                        setStroke(dpToPx(1f), Color.parseColor("#3A3A46"))
                    }
                    isClickable = true
                    isFocusable = false
                    setOnClickListener { onLinkClicked(display, link.url) }
                }
                linksContainer.addView(chip)
            }
            linksScroll.visibility = View.VISIBLE
            linksScroll.scrollTo(0, 0)
        } else {
            linksScroll.visibility = View.GONE
        }

        updateStatus(
            isSpeaking = isSpeaking,
            pausedForMedia = pausedForMedia,
            audioFinished = audioFinished,
        )
        requestLayout()
    }

    fun updateStatus(
        isSpeaking: Boolean,
        pausedForMedia: Boolean,
        audioFinished: Boolean,
    ) {
        val dotColor = when {
            isSpeaking -> Color.parseColor("#F59E0B")
            audioFinished -> Color.parseColor("#71717A")
            else -> Color.parseColor("#FF6B35")
        }
        statusDotDrawable.setColor(dotColor)
        tvPausedPill.visibility = if (pausedForMedia && !isSpeaking && !audioFinished) {
            View.VISIBLE
        } else {
            View.GONE
        }
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val maxSpec = MeasureSpec.makeMeasureSpec(maxWidthPx, MeasureSpec.AT_MOST)
        super.onMeasure(maxSpec, heightMeasureSpec)
    }

    private fun dpToPx(dp: Float): Int = dpToPxFloat(dp).roundToInt()

    private fun dpToPxFloat(dp: Float): Float = TypedValue.applyDimension(
        TypedValue.COMPLEX_UNIT_DIP,
        dp,
        context.resources.displayMetrics,
    ).coerceAtLeast(dp * density)
}

private enum class BubbleVisualMode {
    IDLE,
    RECORDING_MANUAL,
    RECORDING_VAD,
    TRANSCRIBING,
    AGENT_SPEAKING,
}

/**
 * Circular hardware-synth button view styled in VoxLoop's Matte Carbon + Signal Coral-Orange /
 * Warm Amber palette, with reactive audio halo & zero idle animation battery overhead.
 */
private class FloatingBubbleButtonView(
    context: Context,
    private val buttonDiameterPx: Float,
    private val haloPaddingPx: Float,
) : View(context) {

    private val density = context.resources.displayMetrics.density
    private val colorCarbon = Color.parseColor("#16161B")
    private val colorCarbonHighlight = Color.parseColor("#202028")
    private val colorCarbonRecording = Color.parseColor("#231217")
    private val colorIdleRim = Color.parseColor("#2E2E38")
    private val colorSignal = Color.parseColor("#FF6B35")
    private val colorSignalGlow = Color.parseColor("#FF5A1F")
    private val colorCrimson = Color.parseColor("#EF4444")
    private val colorAmber = Color.parseColor("#F59E0B")
    private val colorWhite = Color.WHITE

    private val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
    }
    private val glowPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
    }
    private val rimPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeCap = Paint.Cap.ROUND
    }
    private val haloPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
    }
    private val cuePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
        color = colorWhite
    }
    private val shadowPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
        color = Color.argb(92, 0, 0, 0)
    }

    private val arcBounds = RectF()
    private val stopSquareBounds = RectF()
    private val barBounds = RectF()

    private val brandIcon: Drawable? = ContextCompat.getDrawable(context, R.drawable.ic_notification)?.mutate()
    private val pinBadgeIcon: Drawable? = ContextCompat.getDrawable(context, R.drawable.ic_pin)?.mutate()
    private val pinBadgeFillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
        color = colorCarbon
    }
    private val pinBadgeRingPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 1.4f * density
        color = colorSignal
    }

    private var mode: BubbleVisualMode = BubbleVisualMode.IDLE
    private var isPinned: Boolean = false
    private var idleAlpha: Float = VoxLoopPrefs.DEFAULT_FLOATING_BUBBLE_OPACITY / 100f
    private var dragging: Boolean = false
    private var targetMicLevel: Float = 0f
    private var smoothedMicLevel: Float = 0f
    private var animPhase: Float = 0f

    private var pulseAnimator: ValueAnimator? = null

    init {
        isClickable = true
        isFocusable = false
        contentDescription = "VoxLoop Push-to-Talk"
        applyAlpha()
    }

    fun setIdleOpacityPercent(percent: Int) {
        val nextAlpha = VoxLoopPrefs.normalizeFloatingBubbleOpacity(percent) / 100f
        if (idleAlpha != nextAlpha) {
            idleAlpha = nextAlpha
            applyAlpha()
            invalidate()
        }
    }

    fun setDragging(isDragging: Boolean) {
        if (dragging != isDragging) {
            dragging = isDragging
            applyAlpha()
        }
    }

    private fun applyAlpha() {
        alpha = when {
            dragging -> 1.0f
            mode == BubbleVisualMode.IDLE -> idleAlpha
            else -> 1.0f
        }
    }

    fun updateFromState(state: VoxLoopServiceState) {
        val nextMode = when {
            state.manualRecording -> BubbleVisualMode.RECORDING_MANUAL
            state.alwaysListening && state.vadPhase == VadPhase.SPEAKING -> BubbleVisualMode.RECORDING_VAD
            state.transcribing -> BubbleVisualMode.TRANSCRIBING
            state.isPlayingTts -> BubbleVisualMode.AGENT_SPEAKING
            else -> BubbleVisualMode.IDLE
        }

        targetMicLevel = if (nextMode == BubbleVisualMode.RECORDING_MANUAL ||
            nextMode == BubbleVisualMode.RECORDING_VAD
        ) {
            if (state.micLevel.isFinite()) state.micLevel.coerceIn(0f, 1f) else 0f
        } else {
            0f
        }

        val nextPinned = !state.pinnedPeer.isNullOrBlank()
        isPinned = nextPinned
        val nextContentDescription = when {
            nextMode == BubbleVisualMode.AGENT_SPEAKING -> {
                val speaker = state.activePlayingAgentLabel()
                if (speaker != null) {
                    "VoxLoop Push-to-Talk ($speaker speaking)"
                } else {
                    "VoxLoop Push-to-Talk (Agent speaking)"
                }
            }
            nextPinned -> "VoxLoop Push-to-Talk (Pinned to ${state.activePinnedDisplayLabel()})"
            else -> "VoxLoop Push-to-Talk"
        }
        if (contentDescription != nextContentDescription) {
            contentDescription = nextContentDescription
        }

        if (nextMode != mode) {
            mode = nextMode
            applyAlpha()
            if (mode == BubbleVisualMode.IDLE) {
                smoothedMicLevel = 0f
                stopAnimations()
            } else {
                ensureAnimationRunning()
            }
        }
        invalidate()
    }

    fun stopAnimations() {
        pulseAnimator?.cancel()
        pulseAnimator = null
    }

    private fun ensureAnimationRunning() {
        if (pulseAnimator?.isRunning == true) return
        pulseAnimator = ValueAnimator.ofFloat(0f, 1f).apply {
            duration = 1_100L
            repeatCount = ValueAnimator.INFINITE
            interpolator = LinearInterpolator()
            addUpdateListener { anim ->
                animPhase = anim.animatedValue as Float
                smoothedMicLevel += (targetMicLevel - smoothedMicLevel) * 0.28f
                invalidate()
            }
            start()
        }
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        if (width <= 0 || height <= 0) return
        val cx = width / 2f
        val cy = height / 2f
        val radius = min(buttonDiameterPx / 2f, (min(width, height) / 2f) - haloPaddingPx)
        if (radius <= 0f) return
        val wave = (0.5f + 0.5f * sin(animPhase * 2.0 * PI)).toFloat()

        // Subtle grounded drop shadow beneath the hardware button
        canvas.drawCircle(cx, cy + 1.5f * density, radius, shadowPaint)

        // Outer reactive halo for active states
        when (mode) {
            BubbleVisualMode.RECORDING_MANUAL,
            BubbleVisualMode.RECORDING_VAD -> {
                val energy = (smoothedMicLevel * 0.85f + wave * 0.15f).coerceIn(0f, 1f)
                val haloRadius = radius + (1.2f + energy * 2.6f) * density
                haloPaint.color = Color.argb((64 + energy * 116).roundToInt(), 239, 68, 68)
                haloPaint.strokeWidth = (2.0f + energy * 1.4f) * density
                canvas.drawCircle(cx, cy, haloRadius, haloPaint)
            }
            BubbleVisualMode.AGENT_SPEAKING -> {
                val haloRadius = radius + (1.0f + wave * 2.0f) * density
                haloPaint.color = Color.argb((44 + wave * 76).roundToInt(), 245, 158, 11)
                haloPaint.strokeWidth = 2.0f * density
                canvas.drawCircle(cx, cy, haloRadius, haloPaint)
            }
            else -> Unit
        }

        // Main circular matte-carbon body
        val bodyBaseColor = when (mode) {
            BubbleVisualMode.RECORDING_MANUAL,
            BubbleVisualMode.RECORDING_VAD -> colorCarbonRecording
            else -> colorCarbon
        }
        fillPaint.shader = RadialGradient(
            cx - radius * 0.32f,
            cy - radius * 0.35f,
            radius * 1.45f,
            if (mode == BubbleVisualMode.RECORDING_MANUAL || mode == BubbleVisualMode.RECORDING_VAD) {
                Color.parseColor("#30161D")
            } else {
                colorCarbonHighlight
            },
            bodyBaseColor,
            Shader.TileMode.CLAMP,
        )
        canvas.drawCircle(cx, cy, radius, fillPaint)
        fillPaint.shader = null

        // Subtle internal backlight glow behind icon
        val glowColor = when (mode) {
            BubbleVisualMode.IDLE -> Color.argb(46, 255, 90, 31)
            BubbleVisualMode.RECORDING_MANUAL,
            BubbleVisualMode.RECORDING_VAD -> Color.argb((58 + smoothedMicLevel * 60).roundToInt(), 239, 68, 68)
            BubbleVisualMode.TRANSCRIBING,
            BubbleVisualMode.AGENT_SPEAKING -> Color.argb((42 + wave * 34).roundToInt(), 245, 158, 11)
        }
        glowPaint.shader = RadialGradient(
            cx,
            cy,
            radius * 0.78f,
            glowColor,
            Color.TRANSPARENT,
            Shader.TileMode.CLAMP,
        )
        canvas.drawCircle(cx, cy, radius * 0.78f, glowPaint)
        glowPaint.shader = null

        // Outer rim / animated ring
        val rimInset = 0.9f * density
        when (mode) {
            BubbleVisualMode.IDLE -> {
                rimPaint.color = colorIdleRim
                rimPaint.strokeWidth = 1.5f * density
                canvas.drawCircle(cx, cy, radius - rimInset, rimPaint)
            }
            BubbleVisualMode.RECORDING_MANUAL,
            BubbleVisualMode.RECORDING_VAD -> {
                rimPaint.color = colorCrimson
                rimPaint.strokeWidth = 2.2f * density
                canvas.drawCircle(cx, cy, radius - rimInset, rimPaint)
            }
            BubbleVisualMode.TRANSCRIBING -> {
                rimPaint.color = Color.argb(66, 245, 158, 11)
                rimPaint.strokeWidth = 2.0f * density
                canvas.drawCircle(cx, cy, radius - rimInset, rimPaint)

                arcBounds.set(
                    cx - (radius - rimInset),
                    cy - (radius - rimInset),
                    cx + (radius - rimInset),
                    cy + (radius - rimInset),
                )
                rimPaint.color = colorAmber
                rimPaint.strokeWidth = 2.2f * density
                canvas.drawArc(arcBounds, animPhase * 360f - 90f, 220f, false, rimPaint)
            }
            BubbleVisualMode.AGENT_SPEAKING -> {
                rimPaint.color = Color.argb((150 + wave * 105).roundToInt(), 245, 158, 11)
                rimPaint.strokeWidth = 2.0f * density
                canvas.drawCircle(cx, cy, radius - rimInset, rimPaint)
            }
        }

        // Center icon / cue
        when (mode) {
            BubbleVisualMode.IDLE -> drawBrandIcon(canvas, cx, cy, colorSignal)
            BubbleVisualMode.TRANSCRIBING -> drawBrandIcon(canvas, cx, cy, colorAmber)
            BubbleVisualMode.AGENT_SPEAKING -> drawBrandIcon(canvas, cx, cy, colorAmber)
            BubbleVisualMode.RECORDING_MANUAL -> drawManualRecordingCue(canvas, cx, cy, smoothedMicLevel, wave)
            BubbleVisualMode.RECORDING_VAD -> drawVadSpeakingBars(canvas, cx, cy, smoothedMicLevel, wave)
        }

        if (isPinned) {
            drawPinnedBadge(canvas, cx, cy, radius)
        }
    }

    private fun drawPinnedBadge(canvas: Canvas, cx: Float, cy: Float, radius: Float) {
        val badgeRadius = 7.5f * density
        val badgeCx = cx + radius * 0.68f
        val badgeCy = cy - radius * 0.68f
        canvas.drawCircle(badgeCx, badgeCy, badgeRadius, pinBadgeFillPaint)
        canvas.drawCircle(badgeCx, badgeCy, badgeRadius - 0.7f * density, pinBadgeRingPaint)
        val drawable = pinBadgeIcon ?: return
        val half = (4.6f * density).roundToInt()
        DrawableCompat.setTint(drawable, colorSignal)
        drawable.setBounds(
            badgeCx.roundToInt() - half,
            badgeCy.roundToInt() - half,
            badgeCx.roundToInt() + half,
            badgeCy.roundToInt() + half,
        )
        drawable.draw(canvas)
    }

    private fun drawBrandIcon(canvas: Canvas, cx: Float, cy: Float, tint: Int) {
        val drawable = brandIcon ?: return
        val half = (13.5f * density).roundToInt()
        DrawableCompat.setTint(drawable, tint)
        drawable.setBounds(
            cx.roundToInt() - half,
            cy.roundToInt() - half,
            cx.roundToInt() + half,
            cy.roundToInt() + half,
        )
        drawable.draw(canvas)
    }

    private fun drawManualRecordingCue(
        canvas: Canvas,
        cx: Float,
        cy: Float,
        level: Float,
        wave: Float,
    ) {
        // Subtle live level ring around crisp white stop square
        val innerRingR = (12.5f + (level * 0.7f + wave * 0.3f) * 3.0f) * density
        rimPaint.color = Color.argb((84 + level * 110).roundToInt(), 255, 255, 255)
        rimPaint.strokeWidth = 1.4f * density
        canvas.drawCircle(cx, cy, innerRingR, rimPaint)

        val halfSquare = 6.5f * density
        val corner = 3.2f * density
        stopSquareBounds.set(
            cx - halfSquare,
            cy - halfSquare,
            cx + halfSquare,
            cy + halfSquare,
        )
        cuePaint.color = colorWhite
        canvas.drawRoundRect(stopSquareBounds, corner, corner, cuePaint)
    }

    private fun drawVadSpeakingBars(
        canvas: Canvas,
        cx: Float,
        cy: Float,
        level: Float,
        wave: Float,
    ) {
        val barWidth = 3.2f * density
        val gap = 3.6f * density
        val radius = barWidth / 2f
        val energy = (level * 0.8f + wave * 0.2f).coerceIn(0.15f, 1f)
        val heights = floatArrayOf(
            (7.5f + energy * 7.5f) * density,
            (11.0f + energy * 10.5f) * density,
            (7.5f + energy * 7.5f) * density,
        )
        val startX = cx - (barWidth * 1.5f + gap)
        cuePaint.color = colorWhite
        for (i in 0..2) {
            val left = startX + i * (barWidth + gap)
            val h = heights[i]
            barBounds.set(left, cy - h / 2f, left + barWidth, cy + h / 2f)
            canvas.drawRoundRect(barBounds, radius, radius, cuePaint)
        }
    }
}

/**
 * Circular 44dp Hardware-Synth Matte Carbon Cancel (`×`) overlay button anchored beside the
 * floating PTT bubble during manual recording, or directly below the bubble during hands-free
 * capture/transcription and agent TTS playback. Smoothly highlights to crimson and scales to
 * 1.10x when pressed.
 */
private class CancelBubbleButtonView(
    context: Context,
    private val buttonDiameterPx: Float,
    private val paddingPx: Float,
) : View(context) {

    private val density = context.resources.displayMetrics.density

    private val fillIdleColor = Color.argb(240, 0x16, 0x16, 0x1B) // #16161B @ 0.94 alpha
    private val fillActiveColor = Color.argb(248, 0x3B, 0x15, 0x18) // #3B1518
    private val borderIdleColor = Color.parseColor("#3A3A46")
    private val borderActiveColor = Color.parseColor("#EF4444")
    private val iconIdleColor = Color.parseColor("#E4E4E7")
    private val iconActiveColor = Color.WHITE

    private val shadowPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
        color = Color.argb(88, 0, 0, 0)
    }
    private val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
    }
    private val borderPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 1.5f * density
    }
    private val crossPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeCap = Paint.Cap.ROUND
        strokeWidth = 2.1f * density
    }

    private var highlighted: Boolean = false
    private var highlightProgress: Float = 0f
    private var highlightAnimator: ValueAnimator? = null

    init {
        isClickable = true
        isFocusable = false
        contentDescription = "Cancel recording"
    }

    fun setHighlighted(active: Boolean) {
        if (highlighted == active) return
        highlighted = active
        val target = if (active) 1f else 0f
        highlightAnimator?.cancel()
        highlightAnimator = ValueAnimator.ofFloat(highlightProgress, target).apply {
            duration = HIGHLIGHT_ANIMATION_MS
            interpolator = DecelerateInterpolator()
            addUpdateListener { anim ->
                highlightProgress = anim.animatedValue as Float
                invalidate()
            }
            start()
        }
    }

    fun stopAnimations() {
        highlightAnimator?.cancel()
        highlightAnimator = null
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        if (width <= 0 || height <= 0) return
        val cx = width / 2f
        val cy = height / 2f
        val scale = 1f + (ACTIVE_SCALE - 1f) * highlightProgress
        val baseRadius = min(buttonDiameterPx / 2f, (min(width, height) / 2f) - paddingPx)
        val radius = baseRadius * scale
        if (radius <= 0f) return

        canvas.drawCircle(cx, cy + 1.5f * density, radius, shadowPaint)

        fillPaint.color = blendArgb(fillIdleColor, fillActiveColor, highlightProgress)
        canvas.drawCircle(cx, cy, radius, fillPaint)

        borderPaint.color = blendArgb(borderIdleColor, borderActiveColor, highlightProgress)
        val borderInset = borderPaint.strokeWidth / 2f
        canvas.drawCircle(cx, cy, (radius - borderInset).coerceAtLeast(1f), borderPaint)

        crossPaint.color = blendArgb(iconIdleColor, iconActiveColor, highlightProgress)
        val halfArm = 6.8f * density * scale
        canvas.drawLine(cx - halfArm, cy - halfArm, cx + halfArm, cy + halfArm, crossPaint)
        canvas.drawLine(cx + halfArm, cy - halfArm, cx - halfArm, cy + halfArm, crossPaint)
    }

    private fun blendArgb(from: Int, to: Int, fraction: Float): Int {
        val f = fraction.coerceIn(0f, 1f)
        val a = (Color.alpha(from) + (Color.alpha(to) - Color.alpha(from)) * f).roundToInt()
        val r = (Color.red(from) + (Color.red(to) - Color.red(from)) * f).roundToInt()
        val g = (Color.green(from) + (Color.green(to) - Color.green(from)) * f).roundToInt()
        val b = (Color.blue(from) + (Color.blue(to) - Color.blue(from)) * f).roundToInt()
        return Color.argb(a, r, g, b)
    }

    companion object {
        private const val ACTIVE_SCALE = 1.10f
        private const val HIGHLIGHT_ANIMATION_MS = 110L
    }
}

/**
 * Circular 44dp Hardware-Synth Matte Carbon Camera (`📷`) overlay button anchored beside the
 * Cancel (`×`) button during active manual recording. Turns emerald (`#22C55E` border /
 * `#122B1D` fill + checkmark indicator) as soon as a screenshot is attached.
 */
private class CameraBubbleButtonView(
    context: Context,
    private val buttonDiameterPx: Float,
    private val paddingPx: Float,
) : View(context) {

    private val density = context.resources.displayMetrics.density

    private val fillIdleColor = Color.argb(240, 0x16, 0x16, 0x1B) // #16161B @ 0.94 alpha
    private val fillPressedColor = Color.argb(248, 0x24, 0x24, 0x2E)
    private val fillAttachedColor = Color.argb(245, 0x12, 0x2B, 0x1D) // #122B1D
    private val borderIdleColor = Color.parseColor("#3A3A46")
    private val borderPressedColor = Color.parseColor("#FF6B35")
    private val borderAttachedColor = Color.parseColor("#22C55E")
    private val iconIdleColor = Color.parseColor("#E4E4E7")
    private val iconPressedColor = Color.WHITE
    private val iconAttachedColor = Color.parseColor("#22C55E")
    private val checkColor = Color.parseColor("#4ADE80")

    private val shadowPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
        color = Color.argb(88, 0, 0, 0)
    }
    private val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
    }
    private val borderPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 1.5f * density
    }
    private val iconStrokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeCap = Paint.Cap.ROUND
        strokeJoin = Paint.Join.ROUND
        strokeWidth = 1.7f * density
    }
    private val iconFillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
    }
    private val checkPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeCap = Paint.Cap.ROUND
        strokeJoin = Paint.Join.ROUND
        strokeWidth = 2.0f * density
        color = checkColor
    }

    private val bodyRect = RectF()
    private val topBumpPath = Path()
    private val checkPath = Path()

    private var highlighted: Boolean = false
    private var attached: Boolean = false
    private var highlightProgress: Float = 0f
    private var highlightAnimator: ValueAnimator? = null

    init {
        isClickable = true
        isFocusable = false
        contentDescription = "Attach screenshot"
    }

    fun setAttached(isAttached: Boolean) {
        if (attached != isAttached) {
            attached = isAttached
            contentDescription = if (isAttached) "Screenshot attached" else "Attach screenshot"
            invalidate()
        }
    }

    fun setHighlighted(active: Boolean) {
        if (highlighted == active) return
        highlighted = active
        val target = if (active) 1f else 0f
        highlightAnimator?.cancel()
        highlightAnimator = ValueAnimator.ofFloat(highlightProgress, target).apply {
            duration = HIGHLIGHT_ANIMATION_MS
            interpolator = DecelerateInterpolator()
            addUpdateListener { anim ->
                highlightProgress = anim.animatedValue as Float
                invalidate()
            }
            start()
        }
    }

    fun stopAnimations() {
        highlightAnimator?.cancel()
        highlightAnimator = null
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        if (width <= 0 || height <= 0) return
        val cx = width / 2f
        val cy = height / 2f
        val scale = 1f + (ACTIVE_SCALE - 1f) * highlightProgress
        val baseRadius = min(buttonDiameterPx / 2f, (min(width, height) / 2f) - paddingPx)
        val radius = baseRadius * scale
        if (radius <= 0f) return

        canvas.drawCircle(cx, cy + 1.2f * density, radius, shadowPaint)

        val baseFill = if (attached) fillAttachedColor else fillIdleColor
        val targetFill = if (attached) fillAttachedColor else fillPressedColor
        fillPaint.color = blendArgb(baseFill, targetFill, highlightProgress)
        canvas.drawCircle(cx, cy, radius, fillPaint)

        val baseBorder = if (attached) borderAttachedColor else borderIdleColor
        val targetBorder = if (attached) checkColor else borderPressedColor
        borderPaint.color = blendArgb(baseBorder, targetBorder, highlightProgress)
        val borderInset = borderPaint.strokeWidth / 2f
        canvas.drawCircle(cx, cy, (radius - borderInset).coerceAtLeast(1f), borderPaint)

        val baseIcon = if (attached) iconAttachedColor else iconIdleColor
        val targetIcon = if (attached) checkColor else iconPressedColor
        val iconColor = blendArgb(baseIcon, targetIcon, highlightProgress)
        iconStrokePaint.color = iconColor
        iconFillPaint.color = iconColor

        // Crisp camera outline: rounded body + top viewfinder notch + circular lens
        val bodyHalfW = 8.4f * density * scale
        val bodyHalfH = 5.6f * density * scale
        val bodyCenterY = cy + 1.0f * density * scale
        bodyRect.set(
            cx - bodyHalfW,
            bodyCenterY - bodyHalfH,
            cx + bodyHalfW,
            bodyCenterY + bodyHalfH,
        )
        canvas.drawRoundRect(bodyRect, 2.4f * density * scale, 2.4f * density * scale, iconStrokePaint)

        // Viewfinder hump on top of camera body
        val bumpHalfBase = 4.2f * density * scale
        val bumpHalfTop = 2.6f * density * scale
        val bumpHeight = 2.6f * density * scale
        val bodyTop = bodyRect.top
        topBumpPath.reset()
        topBumpPath.moveTo(cx - bumpHalfBase, bodyTop)
        topBumpPath.lineTo(cx - bumpHalfTop, bodyTop - bumpHeight)
        topBumpPath.lineTo(cx + bumpHalfTop, bodyTop - bumpHeight)
        topBumpPath.lineTo(cx + bumpHalfBase, bodyTop)
        canvas.drawPath(topBumpPath, iconStrokePaint)

        if (attached) {
            // Crisp checkmark inside the camera frame to clearly confirm screenshot attached
            checkPath.reset()
            checkPath.moveTo(cx - 3.6f * density * scale, bodyCenterY + 0.2f * density * scale)
            checkPath.lineTo(cx - 1.0f * density * scale, bodyCenterY + 2.7f * density * scale)
            checkPath.lineTo(cx + 3.8f * density * scale, bodyCenterY - 2.3f * density * scale)
            canvas.drawPath(checkPath, checkPaint)
        } else {
            // Circular lens + subtle flash dot
            canvas.drawCircle(cx, bodyCenterY, 2.8f * density * scale, iconStrokePaint)
            canvas.drawCircle(
                cx + 5.2f * density * scale,
                bodyCenterY - 2.7f * density * scale,
                0.95f * density * scale,
                iconFillPaint,
            )
        }
    }

    private fun blendArgb(from: Int, to: Int, fraction: Float): Int {
        val f = fraction.coerceIn(0f, 1f)
        val a = (Color.alpha(from) + (Color.alpha(to) - Color.alpha(from)) * f).roundToInt()
        val r = (Color.red(from) + (Color.red(to) - Color.red(from)) * f).roundToInt()
        val g = (Color.green(from) + (Color.green(to) - Color.green(from)) * f).roundToInt()
        val b = (Color.blue(from) + (Color.blue(to) - Color.blue(from)) * f).roundToInt()
        return Color.argb(a, r, g, b)
    }

    companion object {
        private const val ACTIVE_SCALE = 1.10f
        private const val HIGHLIGHT_ANIMATION_MS = 110L
    }
}

/**
 * Compact floating strip of up to 3 rounded pill chips anchored near the PTT bubble during
 * active speech/transcription so the user sees the predicted target live and can tap any
 * chip to lock a manual routing override. Uses clean uniform borders only (no side/top/bottom
 * accent bars).
 */
private class QuickPickTargetStripView(
    context: Context,
    private val onChipSelected: (peer: String) -> Unit,
    private val onClearPinnedTarget: () -> Unit,
) : LinearLayout(context) {

    private val density = context.resources.displayMetrics.density
    private val chipSpacingPx = dpToPx(BubbleQuickPickLayout.CHIP_SPACING_DP)
    private val maxChipWidthPx = dpToPx(BubbleQuickPickLayout.MAX_CHIP_WIDTH_DP)

    private var boundSessions: List<QuickPickSession> = emptyList()
    private var boundActivePeer: String? = null
    private var boundLocked: Boolean = false
    private var boundAlignRight: Boolean = true
    private var boundPinnedLabel: String? = null

    init {
        orientation = VERTICAL
        gravity = Gravity.END
        clipChildren = false
        clipToPadding = false
    }

    fun updateAlignment(alignRight: Boolean) {
        if (boundAlignRight != alignRight) {
            boundAlignRight = alignRight
            gravity = if (alignRight) Gravity.END else Gravity.START
            requestLayout()
        }
    }

    fun bind(
        sessions: List<QuickPickSession>,
        activePeer: String?,
        locked: Boolean,
        alignRight: Boolean,
        pinnedLabel: String? = null,
    ): Boolean {
        val normalizedPinned = pinnedLabel?.trim()?.takeIf { it.isNotEmpty() }
        val limited = if (normalizedPinned != null) emptyList() else sessions.take(3)
        val expectedCount = if (normalizedPinned != null) 1 else limited.size
        if (limited == boundSessions &&
            activePeer == boundActivePeer &&
            locked == boundLocked &&
            alignRight == boundAlignRight &&
            normalizedPinned == boundPinnedLabel &&
            childCount == expectedCount
        ) {
            return false
        }
        boundSessions = limited
        boundActivePeer = activePeer
        boundLocked = locked
        boundAlignRight = alignRight
        boundPinnedLabel = normalizedPinned
        gravity = if (alignRight) Gravity.END else Gravity.START

        removeAllViews()
        if (normalizedPinned != null) {
            val shortLabel = formatQuickPickLabel(normalizedPinned, maxChars = 16)
            val pinnedPill = TextView(context).apply {
                layoutParams = LayoutParams(
                    LayoutParams.WRAP_CONTENT,
                    LayoutParams.WRAP_CONTENT,
                )
                text = "Pinned: $shortLabel  ✕"
                maxLines = 1
                ellipsize = TextUtils.TruncateAt.END
                maxWidth = dpToPx(220f)
                minHeight = dpToPx(32f)
                gravity = Gravity.CENTER_VERTICAL
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
                typeface = Typeface.DEFAULT_BOLD
                setTextColor(Color.parseColor("#FFF7ED"))
                setPadding(dpToPx(12f), dpToPx(5f), dpToPx(12f), dpToPx(5f))
                elevation = dpToPxFloat(6f)
                background = GradientDrawable().apply {
                    shape = GradientDrawable.RECTANGLE
                    cornerRadius = dpToPxFloat(999f)
                    setColor(Color.parseColor("#EB3B1C0E"))
                    setStroke(dpToPx(1.5f), Color.parseColor("#FF6B35"))
                }
                isClickable = true
                isFocusable = false
                contentDescription = "Pinned to $normalizedPinned. Tap to unpin."
                setOnClickListener { v ->
                    v.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                    onClearPinnedTarget()
                }
            }
            addView(pinnedPill)
            return true
        }
        limited.forEachIndexed { index, session ->
            val isActive = session.peer == activePeer
            val chip = TextView(context).apply {
                layoutParams = LayoutParams(
                    LayoutParams.WRAP_CONTENT,
                    LayoutParams.WRAP_CONTENT,
                ).apply {
                    if (index > 0) topMargin = chipSpacingPx
                }
                val prefix = when {
                    isActive && locked -> "✓ "
                    isActive -> "→ "
                    else -> ""
                }
                text = "$prefix${session.label}"
                maxLines = 1
                ellipsize = TextUtils.TruncateAt.END
                maxWidth = maxChipWidthPx
                minHeight = dpToPx(30f)
                gravity = Gravity.CENTER_VERTICAL
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
                typeface = if (isActive) Typeface.DEFAULT_BOLD else Typeface.DEFAULT
                setTextColor(if (isActive) Color.parseColor("#FFF7ED") else Color.WHITE)
                setPadding(dpToPx(11f), dpToPx(5f), dpToPx(11f), dpToPx(5f))
                elevation = dpToPxFloat(6f)
                background = GradientDrawable().apply {
                    shape = GradientDrawable.RECTANGLE
                    cornerRadius = dpToPxFloat(999f)
                    if (isActive) {
                        setColor(Color.parseColor("#EB3B1C0E"))
                        setStroke(dpToPx(1.5f), Color.parseColor("#FF6B35"))
                    } else {
                        setColor(Color.parseColor("#EB1C2028"))
                        setStroke(dpToPx(1f), Color.parseColor("#40FFFFFF"))
                    }
                }
                isClickable = true
                isFocusable = false
                contentDescription = "Route voice message to ${session.label}"
                setOnClickListener { v ->
                    v.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                    onChipSelected(session.peer)
                }
            }
            addView(chip)
        }
        return true
    }

    private fun dpToPx(dp: Float): Int = dpToPxFloat(dp).roundToInt()

    private fun dpToPxFloat(dp: Float): Float = TypedValue.applyDimension(
        TypedValue.COMPLEX_UNIT_DIP,
        dp,
        context.resources.displayMetrics,
    ).coerceAtLeast(dp * density)
}
