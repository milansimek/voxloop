//! Blur-hide race guard and transition suppression for the tray popover.
//!
//! Manages two related problems:
//! 1. **Tray-click race**: clicking the tray icon blurs the visible popover milliseconds
//!    before the tray click arrives. A 150 ms guard prevents the click from immediately
//!    re-opening the popover that blur just hid.
//! 2. **Transition / dialog blur suppression**: switching monitors, resizing the popover,
//!    toggling window mode (including Wayland hide/show remaps and KWin reconfigures),
//!    or opening an external portal dialog emits transient `Focused(false)` events that
//!    must NOT dismiss the popover.

use std::time::{Duration, Instant};

/// Default suppression window (in milliseconds) after a blur-induced hide.
pub const DEFAULT_BLUR_GUARD_MS: u64 = 150;

/// Default hard suppression window (in milliseconds) during window transitions
/// such as monitor switches, popover size changes, and Wayland remaps.
pub const DEFAULT_TRANSITION_SUPPRESS_MS: u64 = 1500;

/// Action decided by `BlurHideGuard::decide_tray_toggle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToggleAction {
    /// Window is visible -> hide it.
    Hide,
    /// Window is hidden -> show and focus it.
    Show,
    /// Window was hidden by a blur event less than `window` ago -> ignore this click.
    IgnoreRecentBlur,
}

/// Tracks blur-induced window hides and temporary blur-suppression windows.
#[derive(Debug, Clone)]
pub struct BlurHideGuard {
    window: Duration,
    last_blur_hide: Option<Instant>,
    /// Cleared early when the window regains focus (e.g. external portal dialog).
    suppress_until_refocus: Option<Instant>,
    /// Held through intermediate focus bounces until expiration (e.g. monitor switch / Wayland remap).
    suppress_through_focus: Option<Instant>,
}

impl Default for BlurHideGuard {
    fn default() -> Self {
        Self::new()
    }
}

fn extend_deadline(slot: &mut Option<Instant>, candidate: Instant) {
    match slot {
        Some(existing) if *existing >= candidate => {}
        _ => *slot = Some(candidate),
    }
}

impl BlurHideGuard {
    /// Create a guard with the standard 150 ms post-blur tray-toggle window.
    pub fn new() -> Self {
        Self::with_window(Duration::from_millis(DEFAULT_BLUR_GUARD_MS))
    }

    /// Create a guard with a custom post-blur tray-toggle window.
    pub fn with_window(window: Duration) -> Self {
        Self {
            window,
            last_blur_hide: None,
            suppress_until_refocus: None,
            suppress_through_focus: None,
        }
    }

    /// Suppress blur-hide until `now + duration` OR until the window regains focus
    /// (suitable for external dialogs such as xdg-desktop-portal shortcut binding).
    pub fn suppress_until_refocus(&mut self, duration: Duration, now: Instant) {
        if let Some(deadline) = now.checked_add(duration) {
            extend_deadline(&mut self.suppress_until_refocus, deadline);
        }
    }

    /// Suppress blur-hide for the full `[now, now + duration)` window even across
    /// intermediate `Focused(true)` / `Focused(false)` bounces (suitable for monitor
    /// switches, popover resizes, mode changes, and KDE Wayland remaps).
    pub fn suppress_for_transition(&mut self, duration: Duration, now: Instant) {
        self.last_blur_hide = None;
        if let Some(deadline) = now.checked_add(duration) {
            extend_deadline(&mut self.suppress_through_focus, deadline);
        }
    }

    /// Returns `true` if blur-induced auto-hide is currently suppressed at `now`.
    pub fn is_blur_suppressed(&self, now: Instant) -> bool {
        self.suppress_through_focus.is_some_and(|until| now < until)
            || self.suppress_until_refocus.is_some_and(|until| now < until)
    }

    /// Handle `WindowEvent::Focused(true)`.
    ///
    /// Clears any dialog-style `suppress_until_refocus` window and recent blur-hide
    /// timestamp, while intentionally keeping an active `suppress_for_transition` window
    /// alive until its deadline so focus flapping during a monitor jump cannot close the popover.
    pub fn on_focus_gained(&mut self, now: Instant) {
        self.last_blur_hide = None;
        self.suppress_until_refocus = None;
        if self.suppress_through_focus.is_some_and(|until| now >= until) {
            self.suppress_through_focus = None;
        }
    }

    /// Handle `WindowEvent::Focused(false)`.
    ///
    /// Returns `true` when the window was visible, blur-hide is not suppressed, and the
    /// window should now be hidden (arming the 150 ms tray-click race guard).
    pub fn on_focus_lost(&mut self, currently_visible: bool, now: Instant) -> bool {
        if self.suppress_through_focus.is_some_and(|until| now >= until) {
            self.suppress_through_focus = None;
        }
        if self.suppress_until_refocus.is_some_and(|until| now >= until) {
            self.suppress_until_refocus = None;
        }

        if self.is_blur_suppressed(now) {
            return false;
        }

        if currently_visible {
            self.last_blur_hide = Some(now);
            true
        } else {
            false
        }
    }

    /// Explicitly record a blur-induced hide at `now`.
    pub fn record_blur_hide(&mut self, now: Instant) {
        self.last_blur_hide = Some(now);
    }

    /// Clear any recorded blur-hide timestamp (e.g. after explicitly showing the window).
    pub fn clear(&mut self) {
        self.last_blur_hide = None;
    }

    /// Decide what a tray left-click should do given the current visibility and timestamp.
    pub fn decide_tray_toggle(&mut self, currently_visible: bool, now: Instant) -> ToggleAction {
        if currently_visible {
            self.last_blur_hide = None;
            return ToggleAction::Hide;
        }

        if let Some(last_hide) = self.last_blur_hide {
            if now.saturating_duration_since(last_hide) < self.window {
                return ToggleAction::IgnoreRecentBlur;
            }
        }

        self.last_blur_hide = None;
        ToggleAction::Show
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggles_normally_without_prior_blur() {
        let mut guard = BlurHideGuard::new();
        let t0 = Instant::now();

        assert_eq!(guard.decide_tray_toggle(false, t0), ToggleAction::Show);
        assert_eq!(
            guard.decide_tray_toggle(true, t0 + Duration::from_millis(20)),
            ToggleAction::Hide
        );
    }

    #[test]
    fn suppresses_reopen_within_150ms_of_blur_hide() {
        let mut guard = BlurHideGuard::new();
        let t0 = Instant::now();

        assert!(guard.on_focus_lost(true, t0));
        assert_eq!(
            guard.decide_tray_toggle(false, t0),
            ToggleAction::IgnoreRecentBlur
        );
        assert_eq!(
            guard.decide_tray_toggle(false, t0 + Duration::from_millis(40)),
            ToggleAction::IgnoreRecentBlur
        );
        assert_eq!(
            guard.decide_tray_toggle(false, t0 + Duration::from_millis(149)),
            ToggleAction::IgnoreRecentBlur
        );
        // At exactly 150ms the guard window has elapsed.
        assert_eq!(
            guard.decide_tray_toggle(false, t0 + Duration::from_millis(150)),
            ToggleAction::Show
        );
    }

    #[test]
    fn focus_lost_while_already_hidden_does_not_arm_guard() {
        let mut guard = BlurHideGuard::new();
        let t0 = Instant::now();

        assert!(!guard.on_focus_lost(false, t0));
        assert_eq!(
            guard.decide_tray_toggle(false, t0 + Duration::from_millis(10)),
            ToggleAction::Show
        );
    }

    #[test]
    fn clear_disarms_guard_immediately() {
        let mut guard = BlurHideGuard::new();
        let t0 = Instant::now();

        guard.record_blur_hide(t0);
        guard.clear();
        assert_eq!(
            guard.decide_tray_toggle(false, t0 + Duration::from_millis(5)),
            ToggleAction::Show
        );
    }

    #[test]
    fn transition_suppression_survives_focus_bounces_during_monitor_switch() {
        let mut guard = BlurHideGuard::new();
        let t0 = Instant::now();

        guard.suppress_for_transition(Duration::from_millis(DEFAULT_TRANSITION_SUPPRESS_MS), t0);
        assert!(guard.is_blur_suppressed(t0 + Duration::from_millis(10)));

        // Blur from hide() / KWin reconfigure is suppressed.
        assert!(!guard.on_focus_lost(true, t0 + Duration::from_millis(40)));
        // Transient Focused(true) during remap must NOT cancel the transition suppression.
        guard.on_focus_gained(t0 + Duration::from_millis(120));
        assert!(guard.is_blur_suppressed(t0 + Duration::from_millis(150)));
        // Trailing Focused(false) right after remap onto another monitor is still suppressed.
        assert!(!guard.on_focus_lost(true, t0 + Duration::from_millis(220)));

        // Once the transition window elapses, click-outside dismissal resumes normally.
        assert!(guard.on_focus_lost(true, t0 + Duration::from_millis(DEFAULT_TRANSITION_SUPPRESS_MS)));
    }

    #[test]
    fn rapid_monitor_switches_extend_transition_suppression_monotonically() {
        let mut guard = BlurHideGuard::new();
        let t0 = Instant::now();

        guard.suppress_for_transition(Duration::from_millis(1500), t0);
        // Second click 800ms later extends deadline to t0 + 2300ms.
        guard.suppress_for_transition(Duration::from_millis(1500), t0 + Duration::from_millis(800));
        // Shorter suppression request must never shrink an active longer deadline.
        guard.suppress_for_transition(Duration::from_millis(200), t0 + Duration::from_millis(900));

        assert!(!guard.on_focus_lost(true, t0 + Duration::from_millis(1600)));
        assert!(!guard.on_focus_lost(true, t0 + Duration::from_millis(2299)));
        assert!(guard.on_focus_lost(true, t0 + Duration::from_millis(2300)));
    }

    #[test]
    fn refocus_suppression_clears_when_focus_returns() {
        let mut guard = BlurHideGuard::new();
        let t0 = Instant::now();

        guard.suppress_until_refocus(Duration::from_secs(10), t0);
        // External dialog opens -> focus lost is suppressed.
        assert!(!guard.on_focus_lost(true, t0 + Duration::from_millis(100)));
        // User returns to popover -> suppression clears early.
        guard.on_focus_gained(t0 + Duration::from_secs(2));
        assert!(!guard.is_blur_suppressed(t0 + Duration::from_secs(2)));
        // Next click outside hides normally.
        assert!(guard.on_focus_lost(true, t0 + Duration::from_secs(3)));
    }
}
