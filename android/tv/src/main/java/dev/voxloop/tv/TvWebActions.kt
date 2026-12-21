package dev.voxloop.tv

import java.net.URI
import java.util.Locale

data class PointerPos(
    val x: Float,
    val y: Float,
)

object TvWebActions {
    const val MIN_ZOOM = 50
    const val MAX_ZOOM = 300
    const val DEFAULT_ZOOM = 100
    const val ZOOM_STEP = 15
    const val DEFAULT_SCROLL_AMOUNT = 0.75

    const val DESKTOP_USER_AGENT =
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36"

    fun isAllowedUrl(rawUrl: String): Boolean {
        val trimmed = rawUrl.trim()
        if (trimmed.isEmpty()) return false
        if (trimmed.any { it.isWhitespace() || it.code < 0x20 }) return false
        val uri = runCatching { URI(trimmed) }.getOrNull() ?: return false
        val scheme = uri.scheme?.lowercase(Locale.US) ?: return false
        if (scheme != "http" && scheme != "https") return false
        val host = uri.host ?: uri.rawAuthority?.substringBefore(':')?.takeIf { it.isNotBlank() }
        return !host.isNullOrBlank()
    }

    fun clampZoom(percent: Int): Int = percent.coerceIn(MIN_ZOOM, MAX_ZOOM)

    fun nextZoom(currentZoom: Int, action: String, explicitZoomPercent: Int? = null): Int {
        return when (action.trim().lowercase(Locale.US)) {
            "zoom_in" -> clampZoom(currentZoom + ZOOM_STEP)
            "zoom_out" -> clampZoom(currentZoom - ZOOM_STEP)
            "zoom_reset" -> DEFAULT_ZOOM
            "zoom_set" -> clampZoom(explicitZoomPercent ?: DEFAULT_ZOOM)
            else -> clampZoom(currentZoom)
        }
    }

    fun movePointer(x: Float, y: Float, dx: Double?, dy: Double?): PointerPos {
        val safeDx = (dx?.takeIf { it.isFinite() } ?: 0.0).coerceIn(-2.0, 2.0).toFloat()
        val safeDy = (dy?.takeIf { it.isFinite() } ?: 0.0).coerceIn(-2.0, 2.0).toFloat()
        return PointerPos(
            x = (x + safeDx).coerceIn(0f, 1f),
            y = (y + safeDy).coerceIn(0f, 1f),
        )
    }

    fun buildZoomJs(percent: Int): String {
        val clamped = clampZoom(percent)
        return "(function(){if(document.documentElement){document.documentElement.style.zoom='${clamped}%';}})();"
    }

    private const val MAX_SCROLL_BACKLOG_PX = 4000

    private val SCROLL_PRELUDE_JS = """
        var root = document.scrollingElement || document.documentElement || document.body;
        var target = null;
        if (root && (root.scrollHeight > root.clientHeight + 8 || root.scrollWidth > root.clientWidth + 8)) {
          target = root;
        } else {
          var cached = window.__vlScrollTarget;
          if (cached && cached.isConnected && (cached.scrollHeight > cached.clientHeight + 8 || cached.scrollWidth > cached.clientWidth + 8)) {
            target = cached;
          } else {
            var best = null;
            var bestArea = 0;
            var nodes = document.querySelectorAll('*');
            for (var i = 0; i < nodes.length; i++) {
              var el = nodes[i];
              if (el.scrollHeight <= el.clientHeight + 8 && el.scrollWidth <= el.clientWidth + 8) continue;
              var st = window.getComputedStyle(el);
              if (!st) continue;
              var canV = (st.overflowY === 'auto' || st.overflowY === 'scroll') && el.scrollHeight > el.clientHeight + 8;
              var canH = (st.overflowX === 'auto' || st.overflowX === 'scroll') && el.scrollWidth > el.clientWidth + 8;
              if (!canV && !canH) continue;
              if (st.display === 'none' || st.visibility === 'hidden') continue;
              var r = el.getBoundingClientRect();
              var area = r.width * r.height;
              if (area > bestArea) {
                bestArea = area;
                best = el;
              }
            }
            window.__vlScrollTarget = best;
            target = best || root;
          }
        }
        if (!target) return 'no_target';
        var sc = window.__vlScroller;
        if (!sc) {
          sc = window.__vlScroller = { remX: 0, remY: 0, raf: 0, lastTs: 0, target: null };
        }
        function step(ts) {
          var t = sc.target;
          if (!t || (t !== root && !t.isConnected)) {
            sc.remX = 0;
            sc.remY = 0;
            sc.raf = 0;
            sc.lastTs = 0;
            return;
          }
          var dt = sc.lastTs ? Math.min(48, Math.max(4, ts - sc.lastTs)) : 16.67;
          sc.lastTs = ts;
          var factor = 1 - Math.exp(-dt / 42);
          var dx = Math.abs(sc.remX) < 0.75 ? sc.remX : sc.remX * factor;
          var dy = Math.abs(sc.remY) < 0.75 ? sc.remY : sc.remY * factor;
          sc.remX -= dx;
          sc.remY -= dy;
          try {
            t.scrollBy({ left: dx, top: dy, behavior: 'instant' });
          } catch (e) {
            t.scrollLeft += dx;
            t.scrollTop += dy;
          }
          if (Math.abs(sc.remX) > 0.01 || Math.abs(sc.remY) > 0.01) {
            sc.raf = window.requestAnimationFrame(step);
          } else {
            sc.remX = 0;
            sc.remY = 0;
            sc.raf = 0;
            sc.lastTs = 0;
          }
        }
        function enqueue(t, pxX, pxY) {
          if (sc.target && sc.target !== t) {
            sc.remX = 0;
            sc.remY = 0;
          }
          sc.target = t;
          sc.remX = Math.max(-$MAX_SCROLL_BACKLOG_PX, Math.min($MAX_SCROLL_BACKLOG_PX, sc.remX + pxX));
          sc.remY = Math.max(-$MAX_SCROLL_BACKLOG_PX, Math.min($MAX_SCROLL_BACKLOG_PX, sc.remY + pxY));
          if (sc.raf === 0 && (Math.abs(sc.remX) > 0.01 || Math.abs(sc.remY) > 0.01)) {
            sc.lastTs = 0;
            sc.raf = window.requestAnimationFrame(step);
          }
        }
    """.trimIndent()

    fun buildScrollJs(action: String, amount: Double? = null): String {
        val normalizedAction = action.trim().lowercase(Locale.US)
        val clampedAmount = (amount?.takeIf { it.isFinite() } ?: DEFAULT_SCROLL_AMOUNT)
            .coerceIn(0.1, 5.0)
        val amountFormatted = String.format(Locale.US, "%.3f", clampedAmount)
        return """
            (function(){
            $SCROLL_PRELUDE_JS
              var act = ${jsStringLiteral(normalizedAction)};
              var dist = (target.clientHeight || window.innerHeight || 720) * $amountFormatted;
              if (act === 'scroll_down') {
                enqueue(target, 0, dist);
              } else if (act === 'scroll_up') {
                enqueue(target, 0, -dist);
              } else if (act === 'scroll_top') {
                if (sc.raf) {
                  window.cancelAnimationFrame(sc.raf);
                  sc.raf = 0;
                }
                sc.remX = 0;
                sc.remY = 0;
                sc.lastTs = 0;
                try {
                  target.scrollTo({ top: 0, behavior: 'instant' });
                } catch (e) {
                  target.scrollTop = 0;
                }
              } else if (act === 'scroll_bottom') {
                if (sc.raf) {
                  window.cancelAnimationFrame(sc.raf);
                  sc.raf = 0;
                }
                sc.remX = 0;
                sc.remY = 0;
                sc.lastTs = 0;
                try {
                  target.scrollTo({ top: target.scrollHeight, behavior: 'instant' });
                } catch (e) {
                  target.scrollTop = target.scrollHeight;
                }
              }
              return 'ok';
            })();
        """.trimIndent()
    }

    fun buildScrollByJs(dx: Double?, dy: Double?): String {
        val clampedDx = (dx?.takeIf { it.isFinite() } ?: 0.0).coerceIn(-5.0, 5.0)
        val clampedDy = (dy?.takeIf { it.isFinite() } ?: 0.0).coerceIn(-5.0, 5.0)
        val dxFormatted = String.format(Locale.US, "%.4f", clampedDx)
        val dyFormatted = String.format(Locale.US, "%.4f", clampedDy)
        return """
            (function(){
            $SCROLL_PRELUDE_JS
              var pxX = (target.clientWidth || window.innerWidth || 1280) * $dxFormatted;
              var pxY = (target.clientHeight || window.innerHeight || 720) * $dyFormatted;
              enqueue(target, pxX, pxY);
              return 'ok';
            })();
        """.trimIndent()
    }

    fun buildClickJs(selector: String, text: String): String {
        val cleanSelector = selector.trim()
        val cleanText = text.trim()
        return """
            (function(){
              var sel = ${jsStringLiteral(cleanSelector)};
              var needle = ${jsStringLiteral(cleanText)}.toLowerCase().replace(/\s+/g, ' ').trim();
              var chosen = null;
              if (sel) {
                try { chosen = document.querySelector(sel); } catch (e) { chosen = null; }
              }
              if (!chosen && needle) {
                var candidates = document.querySelectorAll('a, button, [role="button"], [role="tab"], summary, input[type="submit"], label');
                var partial = null;
                for (var i = 0; i < candidates.length; i++) {
                  var el = candidates[i];
                  var st = window.getComputedStyle(el);
                  if (!st || st.display === 'none' || st.visibility === 'hidden') continue;
                  var r = el.getBoundingClientRect();
                  if (r.width <= 0 || r.height <= 0) continue;
                  var rawLabel = (el.innerText || el.textContent || el.getAttribute('aria-label') || el.getAttribute('title') || el.value || '');
                  var norm = String(rawLabel).toLowerCase().replace(/\s+/g, ' ').trim();
                  if (!norm) continue;
                  if (norm === needle) {
                    chosen = el;
                    break;
                  }
                  if (!partial && norm.indexOf(needle) !== -1) {
                    partial = el;
                  }
                }
                if (!chosen) chosen = partial;
              }
              if (!chosen) return 'not_found';
              try { chosen.scrollIntoView({ behavior: 'smooth', block: 'center' }); } catch (e) {}
              var prevOutline = chosen.style.outline;
              var prevOffset = chosen.style.outlineOffset;
              chosen.style.outline = '3px solid #FF5A1F';
              chosen.style.outlineOffset = '2px';
              setTimeout(function(){
                chosen.style.outline = prevOutline;
                chosen.style.outlineOffset = prevOffset;
              }, 350);
              chosen.click();
              return 'clicked';
            })();
        """.trimIndent()
    }

    fun buildInputTextJs(text: String, submit: Boolean = false): String {
        return """
            (function(){
              var val = ${jsStringLiteral(text)};
              var shouldSubmit = ${if (submit) "true" else "false"};
              var el = document.activeElement;
              if (!el || el === document.body || el === document.documentElement) {
                return 'no_active_element';
              }
              var tag = (el.tagName || '').toUpperCase();
              if (tag === 'INPUT' || tag === 'TEXTAREA') {
                var start = (typeof el.selectionStart === 'number') ? el.selectionStart : el.value.length;
                var end = (typeof el.selectionEnd === 'number') ? el.selectionEnd : el.value.length;
                var nextValue = el.value.slice(0, start) + val + el.value.slice(end);
                var proto = (tag === 'TEXTAREA') ? window.HTMLTextAreaElement.prototype : window.HTMLInputElement.prototype;
                var desc = Object.getOwnPropertyDescriptor(proto, 'value');
                if (desc && desc.set) {
                  desc.set.call(el, nextValue);
                } else {
                  el.value = nextValue;
                }
                var caret = start + val.length;
                try { el.setSelectionRange(caret, caret); } catch (e) {}
                el.dispatchEvent(new Event('input', { bubbles: true }));
                el.dispatchEvent(new Event('change', { bubbles: true }));
              } else if (el.isContentEditable) {
                var inserted = false;
                try { inserted = document.execCommand('insertText', false, val); } catch (e) { inserted = false; }
                if (!inserted) {
                  el.textContent = (el.textContent || '') + val;
                }
                el.dispatchEvent(new Event('input', { bubbles: true }));
              } else {
                return 'not_editable';
              }
              if (shouldSubmit) {
                var evInit = { key: 'Enter', code: 'Enter', keyCode: 13, which: 13, bubbles: true, cancelable: true };
                var downEv = new KeyboardEvent('keydown', evInit);
                var notCancelled = el.dispatchEvent(downEv);
                el.dispatchEvent(new KeyboardEvent('keypress', evInit));
                el.dispatchEvent(new KeyboardEvent('keyup', evInit));
                if (notCancelled && el.form) {
                  if (typeof el.form.requestSubmit === 'function') {
                    el.form.requestSubmit();
                  } else {
                    el.form.submit();
                  }
                }
              }
              return 'ok';
            })();
        """.trimIndent()
    }

    fun jsStringLiteral(input: String): String {
        val sb = StringBuilder(input.length + 2)
        sb.append('"')
        for (ch in input) {
            when (ch) {
                '\\' -> sb.append("\\\\")
                '"' -> sb.append("\\\"")
                '\'' -> sb.append("\\'")
                '\n' -> sb.append("\\n")
                '\r' -> sb.append("\\r")
                '\t' -> sb.append("\\t")
                '<' -> sb.append("\\u003C")
                '>' -> sb.append("\\u003E")
                '\u2028' -> sb.append("\\u2028")
                '\u2029' -> sb.append("\\u2029")
                else -> {
                    if (ch.code < 0x20) {
                        sb.append(String.format(Locale.US, "\\u%04x", ch.code))
                    } else {
                        sb.append(ch)
                    }
                }
            }
        }
        sb.append('"')
        return sb.toString()
    }
}
