#!/usr/bin/env bash
set -euo pipefail

APP_ID="dev.voxloop.desktop"
SOURCE_PATH="${BASH_SOURCE[0]:-}"
if [[ -n "${SOURCE_PATH}" && -f "${SOURCE_PATH}" ]]; then
  SCRIPT_DIR="$(cd "$(dirname "${SOURCE_PATH}")" && pwd)"
  REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
  KWIN_RULE_FILE="${SCRIPT_DIR}/voxloop.kwinrule"
  ICON_SRC="${REPO_ROOT}/crates/desktop/src-tauri/icons/128x128.png"
else
  SCRIPT_DIR=""
  REPO_ROOT=""
  KWIN_RULE_FILE=""
  ICON_SRC="/usr/share/icons/hicolor/128x128/apps/voxloop-desktop.png"
fi

DESKTOP_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
ICON_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/128x128/apps"
DESKTOP_FILE="${DESKTOP_DIR}/${APP_ID}.desktop"

APPLY_KWIN=false
ENABLE_AUTOSTART=false
BIN_PATH=""
TARGET_MONITOR=""
POS_OVERRIDE=""

usage() {
  cat <<EOF
Usage: $(basename "${BASH_SOURCE[0]:-install-linux-desktop.sh}") [--bin /path/to/voxloop-desktop] [--apply-kwin-rule] [--autostart] [--monitor NAME] [--pos X,Y]

Installs the reverse-DNS .desktop entry for Linux desktop environments
(GNOME, KDE Plasma, Hyprland/Sway, XFCE — Ubuntu/Debian, Fedora/openSUSE, Arch),
checks 'input' group membership for the default evdev Push-to-Talk backend,
and prints desktop-specific guidance (or applies the KWin Window Rule on KDE).

Options:
  --bin PATH          Explicit path to the compiled voxloop-desktop binary
  --apply-kwin-rule   Append/update the KWin rule in ~/.config/kwinrulesrc and reload KWin (KDE Plasma)
  --autostart         Also install ~/.config/autostart/${APP_ID}.desktop
  --monitor NAME      Anchor KWin popover rule to a specific enabled output (e.g. DP-2)
  --pos X,Y           Override KWin popover position with explicit logical coordinates
  -h, --help          Show this help text
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --bin)
      BIN_PATH="${2:?--bin requires a path}"
      shift 2
      ;;
    --apply-kwin-rule)
      APPLY_KWIN=true
      shift
      ;;
    --autostart)
      ENABLE_AUTOSTART=true
      shift
      ;;
    --monitor)
      TARGET_MONITOR="${2:?--monitor requires an output name (e.g. DP-2)}"
      shift 2
      ;;
    --pos)
      POS_OVERRIDE="${2:?--pos requires X,Y coordinates}"
      if [[ ! "${POS_OVERRIDE}" =~ ^-?[0-9]+,-?[0-9]+$ ]]; then
        echo "Invalid --pos value '${POS_OVERRIDE}' (expected X,Y integers, e.g. 1526,462)" >&2
        exit 1
      fi
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 1
      ;;
  esac
done

if [[ -z "${BIN_PATH}" ]]; then
  if [[ -n "${REPO_ROOT}" && -x "${REPO_ROOT}/crates/desktop/src-tauri/target/release/voxloop-desktop" ]]; then
    BIN_PATH="${REPO_ROOT}/crates/desktop/src-tauri/target/release/voxloop-desktop"
  elif [[ -x "/usr/bin/voxloop-launch" ]]; then
    BIN_PATH="/usr/bin/voxloop-launch"
  elif command -v voxloop-launch >/dev/null 2>&1; then
    BIN_PATH="$(command -v voxloop-launch)"
  elif command -v voxloop-desktop >/dev/null 2>&1; then
    BIN_PATH="$(command -v voxloop-desktop)"
  else
    BIN_PATH="voxloop-desktop"
  fi
fi

mkdir -p "${DESKTOP_DIR}" "${ICON_DIR}"

ICON_NAME="${APP_ID}"
if [[ -f "${ICON_SRC}" ]]; then
  cp "${ICON_SRC}" "${ICON_DIR}/${APP_ID}.png"
elif [[ -f "/usr/share/icons/hicolor/128x128/apps/voxloop-desktop.png" ]]; then
  cp "/usr/share/icons/hicolor/128x128/apps/voxloop-desktop.png" "${ICON_DIR}/${APP_ID}.png"
else
  ICON_NAME="voxloop-desktop"
fi

cat > "${DESKTOP_FILE}" <<EOF
[Desktop Entry]
Type=Application
Name=VoxLoop
Comment=VoxLoop system tray companion for coding agents
Exec=${BIN_PATH}
Icon=${ICON_NAME}
Terminal=false
Categories=Utility;Audio;
StartupNotify=false
StartupWMClass=${APP_ID}
Actions=Toggle;

[Desktop Action Toggle]
Name=Toggle VoxLoop
Exec=${BIN_PATH} --toggle
EOF

chmod 644 "${DESKTOP_FILE}"
echo "[ok] Installed desktop entry: ${DESKTOP_FILE}"

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "${DESKTOP_DIR}" >/dev/null 2>&1 || true
fi

if [[ "${ENABLE_AUTOSTART}" == "true" ]]; then
  AUTOSTART_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/autostart"
  mkdir -p "${AUTOSTART_DIR}"
  cat > "${AUTOSTART_DIR}/${APP_ID}.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=VoxLoop
Comment=VoxLoop system tray companion for coding agents
Exec=${BIN_PATH}
Icon=${ICON_NAME}
Terminal=false
X-GNOME-Autostart-enabled=true
StartupNotify=false
EOF
  chmod 644 "${AUTOSTART_DIR}/${APP_ID}.desktop"
  echo "[ok] Installed autostart entry: ${AUTOSTART_DIR}/${APP_ID}.desktop"
fi

USER_NAME="${USER:-$(id -un)}"

echo
if id -nG "${USER_NAME}" 2>/dev/null | tr ' ' '\n' | grep -qx "input"; then
  echo "[ok] User '${USER_NAME}' is in the 'input' group (evdev Push-to-Talk ready)."
else
  echo "[warn] User '${USER_NAME}' is NOT in the 'input' group."
  echo "       For the default evdev Push-to-Talk backend (RightAlt / RightCtrl / Pause / F13), run:"
  echo "         sudo usermod -aG input ${USER_NAME}"
  echo "       Zero-reboot start: sg input -c \"${BIN_PATH} >/dev/null 2>&1 &\" (or log out and back in)."
  echo "       (Alternatively, switch to 'xdg-desktop-portal' in VoxLoop Settings — works immediately without logout.)"
fi

detect_desktop_env() {
  local raw="${XDG_CURRENT_DESKTOP:-${DESKTOP_SESSION:-}}"
  local lower
  lower="$(printf '%s' "${raw}" | tr '[:upper:]' '[:lower:]')"
  case ":${lower}:" in
    *:kde:*|*:plasma:*|*kde*|*plasma*) printf 'kde\n' ;;
    *gnome*|*ubuntu*|*budgie*)         printf 'gnome\n' ;;
    *hyprland*)                        printf 'hyprland\n' ;;
    *sway*|*river*|*wayfire*|*niri*|*labwc*) printf 'wlroots\n' ;;
    *xfce*)                            printf 'xfce\n' ;;
    *)                                 printf 'other\n' ;;
  esac
}

DETECTED_DE="$(detect_desktop_env)"

echo
if [[ "${APPLY_KWIN}" == "true" ]]; then
  KWIN_RC="${XDG_CONFIG_HOME:-$HOME/.config}/kwinrulesrc"
  RULE_UUID="voxloop-popover"
  if command -v kwriteconfig6 >/dev/null 2>&1; then
    # Compute bottom-right logical coordinates (popover 378x560 + 16px right / 58px bottom panel margin)
    POS_X=1526
    POS_Y=462
    OUT_NAME="default"
    OUT_ORIGIN="0,0"
    OUT_SIZE="1920x1080"
    OUT_SCALE="1"
    POS_NOTE=""

    if [[ -n "${POS_OVERRIDE}" ]]; then
      IFS=',' read -r POS_X POS_Y <<< "${POS_OVERRIDE}"
      POS_NOTE="manual --pos -> pos ${POS_X},${POS_Y}"
    elif command -v kscreen-doctor >/dev/null 2>&1; then
      read -r DETECT_STATUS OUT_NAME OUT_ORIGIN OUT_SIZE OUT_SCALE POS_X POS_Y <<< "$(
        kscreen-doctor -o 2>/dev/null | sed 's/\x1b\[[0-9;]*m//g' | awk -v target="${TARGET_MONITOR}" '
          function record_current() {
            if (!in_output || !is_enabled || !got_geom || w <= 0 || h <= 0) return;
            sc = (scale_val + 0 > 0) ? (scale_val + 0) : 1.0;
            sc_str = (scale_str != "") ? scale_str : "1";
            cx = int(ox + (w / sc) - 378 - 16);
            cy = int(oy + (h / sc) - 560 - 58);
            if (target != "" && out_name == target && !found_target) {
              tn = out_name; tox = ox; toy = oy; tw = w; th = h; tsc = sc_str; tx = cx; ty = cy; found_target = 1;
            }
            if (is_primary && !found_primary) {
              pn = out_name; pox = ox; poy = oy; pw = w; ph = h; psc = sc_str; px = cx; py = cy; found_primary = 1;
            }
            if (!has_fallback) {
              fn = out_name; fox = ox; foy = oy; fw = w; fh = h; fsc = sc_str; fx = cx; fy = cy; has_fallback = 1;
            }
          }
          /^Output:/ {
            record_current();
            in_output = 1;
            out_name = $3;
            is_enabled = 0; is_primary = 0; got_geom = 0;
            ox = 0; oy = 0; w = 0; h = 0; scale_val = 1.0; scale_str = "1";
            next;
          }
          /^[[:space:]]*enabled[[:space:]]*$/ { is_enabled = 1; next }
          /^[[:space:]]*priority 1([[:space:]]|$)/ { is_primary = 1; next }
          /^[[:space:]]*Geometry:/ {
            split($2, xy, ",");
            split($3, wh, "x");
            ox = xy[1] + 0; oy = xy[2] + 0; w = wh[1] + 0; h = wh[2] + 0;
            got_geom = 1;
            next;
          }
          /^[[:space:]]*Scale:/ {
            scale_val = $2 + 0;
            scale_str = $2;
            next;
          }
          END {
            record_current();
            if (target != "") {
              if (found_target) printf "OK %s %d,%d %dx%d %s %d %d\n", tn, tox, toy, tw, th, tsc, tx, ty;
              else print "NOT_FOUND";
            } else if (found_primary) {
              printf "OK %s %d,%d %dx%d %s %d %d\n", pn, pox, poy, pw, ph, psc, px, py;
            } else if (has_fallback) {
              printf "OK %s %d,%d %dx%d %s %d %d\n", fn, fox, foy, fw, fh, fsc, fx, fy;
            } else {
              print "DEFAULT fallback 0,0 1920x1080 1 1526 462";
            }
          }
        '
      )"
      if [[ "${DETECT_STATUS}" == "NOT_FOUND" ]]; then
        echo "[error] Enabled output '${TARGET_MONITOR}' not found in 'kscreen-doctor -o'." >&2
        exit 1
      fi
      POS_NOTE="output: ${OUT_NAME}, geom: ${OUT_ORIGIN} ${OUT_SIZE}, scale: ${OUT_SCALE} -> pos ${POS_X},${POS_Y}"
    elif command -v xrandr >/dev/null 2>&1; then
      read -r DETECT_STATUS OUT_NAME OUT_ORIGIN OUT_SIZE OUT_SCALE POS_X POS_Y <<< "$(
        xrandr --current 2>/dev/null | awk -v target="${TARGET_MONITOR}" '
          / connected / {
            name = $1;
            is_primary = ($0 ~ / connected primary /);
            for (i = 1; i <= NF; i++) {
              if ($i ~ /^[0-9]+x[0-9]+\+[0-9]+\+[0-9]+$/) {
                split($i, a, "[x+]");
                w = a[1] + 0; h = a[2] + 0; ox = a[3] + 0; oy = a[4] + 0;
                if (w > 0 && h > 0) {
                  cx = int(ox + w - 378 - 16);
                  cy = int(oy + h - 560 - 58);
                  if (target != "" && name == target && !found_target) {
                    tn = name; tox = ox; toy = oy; tw = w; th = h; tx = cx; ty = cy; found_target = 1;
                  }
                  if (is_primary && !found_primary) {
                    pn = name; pox = ox; poy = oy; pw = w; ph = h; px = cx; py = cy; found_primary = 1;
                  }
                  if (!has_fallback) {
                    fn = name; fox = ox; foy = oy; fw = w; fh = h; fx = cx; fy = cy; has_fallback = 1;
                  }
                }
              }
            }
          }
          END {
            if (target != "") {
              if (found_target) printf "OK %s %d,%d %dx%d 1 %d %d\n", tn, tox, toy, tw, th, tx, ty;
              else print "NOT_FOUND";
            } else if (found_primary) {
              printf "OK %s %d,%d %dx%d 1 %d %d\n", pn, pox, poy, pw, ph, px, py;
            } else if (has_fallback) {
              printf "OK %s %d,%d %dx%d 1 %d %d\n", fn, fox, foy, fw, fh, fx, fy;
            } else {
              print "DEFAULT fallback 0,0 1920x1080 1 1526 462";
            }
          }
        '
      )"
      if [[ "${DETECT_STATUS}" == "NOT_FOUND" ]]; then
        echo "[error] Enabled output '${TARGET_MONITOR}' not found in 'xrandr --current'." >&2
        exit 1
      fi
      POS_NOTE="output: ${OUT_NAME}, geom: ${OUT_ORIGIN} ${OUT_SIZE}, scale: ${OUT_SCALE} -> pos ${POS_X},${POS_Y}"
    else
      POS_NOTE="output: ${OUT_NAME}, geom: ${OUT_ORIGIN} ${OUT_SIZE}, scale: ${OUT_SCALE} -> pos ${POS_X},${POS_Y}"
    fi

    kwriteconfig6 --file "${KWIN_RC}" --group "${RULE_UUID}" --key Description "VoxLoop Popover"
    kwriteconfig6 --file "${KWIN_RC}" --group "${RULE_UUID}" --key wmclass "voxloop-desktop"
    kwriteconfig6 --file "${KWIN_RC}" --group "${RULE_UUID}" --key wmclassmatch 2
    kwriteconfig6 --file "${KWIN_RC}" --group "${RULE_UUID}" --key wmclasscomplete false
    kwriteconfig6 --file "${KWIN_RC}" --group "${RULE_UUID}" --key title "VoxLoop"
    kwriteconfig6 --file "${KWIN_RC}" --group "${RULE_UUID}" --key titlematch 1
    kwriteconfig6 --file "${KWIN_RC}" --group "${RULE_UUID}" --key above true
    kwriteconfig6 --file "${KWIN_RC}" --group "${RULE_UUID}" --key aboverule 2
    kwriteconfig6 --file "${KWIN_RC}" --group "${RULE_UUID}" --key skiptaskbar true
    kwriteconfig6 --file "${KWIN_RC}" --group "${RULE_UUID}" --key skiptaskbarrule 2
    kwriteconfig6 --file "${KWIN_RC}" --group "${RULE_UUID}" --key skippager true
    kwriteconfig6 --file "${KWIN_RC}" --group "${RULE_UUID}" --key skippagerrule 2
    kwriteconfig6 --file "${KWIN_RC}" --group "${RULE_UUID}" --key skipswitcher true
    kwriteconfig6 --file "${KWIN_RC}" --group "${RULE_UUID}" --key skipswitcherrule 2
    kwriteconfig6 --file "${KWIN_RC}" --group "${RULE_UUID}" --key noborder true
    kwriteconfig6 --file "${KWIN_RC}" --group "${RULE_UUID}" --key noborderrule 2
    kwriteconfig6 --file "${KWIN_RC}" --group "${RULE_UUID}" --key size "378,560"
    kwriteconfig6 --file "${KWIN_RC}" --group "${RULE_UUID}" --key sizerule 2
    kwriteconfig6 --file "${KWIN_RC}" --group "${RULE_UUID}" --key position "${POS_X},${POS_Y}"
    kwriteconfig6 --file "${KWIN_RC}" --group "${RULE_UUID}" --key positionrule 2
    kwriteconfig6 --file "${KWIN_RC}" --group "${RULE_UUID}" --key desktops '\0'
    kwriteconfig6 --file "${KWIN_RC}" --group "${RULE_UUID}" --key desktopsrule 2

    EXISTING_RULES="$(kreadconfig6 --file "${KWIN_RC}" --group General --key rules 2>/dev/null || true)"
    if [[ ",${EXISTING_RULES}," != *",${RULE_UUID},"* ]]; then
      if [[ -n "${EXISTING_RULES}" ]]; then
        NEW_RULES="${EXISTING_RULES},${RULE_UUID}"
      else
        NEW_RULES="${RULE_UUID}"
      fi
      COUNT="$(awk -F',' '{print NF}' <<< "${NEW_RULES}")"
      kwriteconfig6 --file "${KWIN_RC}" --group General --key rules "${NEW_RULES}"
      kwriteconfig6 --file "${KWIN_RC}" --group General --key count "${COUNT}"
    fi

    if command -v qdbus6 >/dev/null 2>&1; then
      qdbus6 org.kde.KWin /KWin reconfigure >/dev/null 2>&1 || true
    elif command -v qdbus >/dev/null 2>&1; then
      qdbus org.kde.KWin /KWin reconfigure >/dev/null 2>&1 || true
    fi
    echo "[ok] Applied KWin Window Rule '${RULE_UUID}' (${POS_NOTE}) and reloaded KWin."
  else
    if [[ -n "${KWIN_RULE_FILE}" && -f "${KWIN_RULE_FILE}" ]]; then
      echo "[warn] kwriteconfig6 not found; import ${KWIN_RULE_FILE} manually in System Settings."
    else
      echo "[warn] kwriteconfig6 not found; KWin Window Rules require KDE Plasma 6."
    fi
  fi
elif [[ "${DETECTED_DE}" == "kde" ]]; then
  echo "[info] Detected KDE Plasma (${XDG_CURRENT_DESKTOP:-KDE})."
  if [[ -n "${KWIN_RULE_FILE}" && -f "${KWIN_RULE_FILE}" ]]; then
    echo "       KWin Window Rule file: ${KWIN_RULE_FILE}"
    echo "       Import via: System Settings -> Window Management -> Window Rules -> Import"
  fi
  echo "       Or re-run this script with --apply-kwin-rule to install the bottom-right popover rule automatically."
elif [[ "${DETECTED_DE}" == "gnome" ]]; then
  echo "[info] Detected GNOME (${XDG_CURRENT_DESKTOP:-GNOME})."
  echo "       System tray: enable 'AppIndicator and KStatusNotifierItem Support' (preinstalled on Ubuntu;"
  echo "         on Fedora: 'sudo dnf install gnome-shell-extension-appindicator'; on Arch: 'gnome-shell-extension-appindicator')."
  echo "       Screenshots: automatically uses gnome-screenshot or GNOME's xdg-desktop-portal."
  echo "       Clipboard images: install 'wl-clipboard' (Wayland) or 'xclip' (X11)."
elif [[ "${DETECTED_DE}" == "hyprland" ]]; then
  echo "[info] Detected Hyprland (${XDG_CURRENT_DESKTOP:-Hyprland})."
  echo "       System tray: supported by Waybar (tray module), AGS, eww, or SwayNC."
  echo "       Recommended ~/.config/hypr/hyprland.conf rules for the popover:"
  echo "         windowrulev2 = float, class:^(voxloop-desktop|dev\\.voxloop\\.desktop)$"
  echo "         windowrulev2 = pin, class:^(voxloop-desktop|dev\\.voxloop\\.desktop)$"
  echo "       Screenshots: install 'grim', 'slurp', and 'wl-clipboard' (active window uses hyprctl automatically)."
elif [[ "${DETECTED_DE}" == "wlroots" ]]; then
  echo "[info] Detected wlroots compositor (${XDG_CURRENT_DESKTOP:-wlroots})."
  echo "       System tray: supported by Waybar or swaybar."
  echo "       Sway floating rule example:"
  echo "         for_window [app_id=\"dev.voxloop.desktop\"] floating enable, sticky enable"
  echo "       Screenshots: install 'grim', 'slurp', and 'wl-clipboard'."
elif [[ "${DETECTED_DE}" == "xfce" ]]; then
  echo "[info] Detected XFCE (${XDG_CURRENT_DESKTOP:-XFCE})."
  echo "       System tray: displayed natively via the XFCE Panel Status Tray Plugin."
  echo "       Screenshots: automatically uses xfce4-screenshooter and xclip."
else
  echo "[info] Desktop environment: ${XDG_CURRENT_DESKTOP:-${DESKTOP_SESSION:-generic Linux}}."
  echo "       System tray: requires a StatusNotifierItem / AppIndicator tray host."
  echo "       Screenshots: auto-detects spectacle, gnome-screenshot, xdg-desktop-portal, grim+slurp, xfce4-screenshooter, import, or scrot."
  echo "       KDE Plasma users can pass --apply-kwin-rule to configure KWin bottom-right popover placement."
fi
