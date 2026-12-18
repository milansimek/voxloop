#!/usr/bin/env bash
# VoxLoop unified installer for Linux & macOS.
#
# Quick install (auto-selects CLI + Desktop on GUI sessions, CLI on headless Linux):
#   curl -fsSL https://raw.githubusercontent.com/milansimek/voxloop/main/scripts/install.sh | bash
#
# Explicit roles:
#   curl -fsSL https://raw.githubusercontent.com/milansimek/voxloop/main/scripts/install.sh | bash -s -- --all
#   curl -fsSL https://raw.githubusercontent.com/milansimek/voxloop/main/scripts/install.sh | bash -s -- --server
#   curl -fsSL https://raw.githubusercontent.com/milansimek/voxloop/main/scripts/install.sh | bash -s -- --desktop --server https://voice.example.ts.net
#   curl -fsSL https://raw.githubusercontent.com/milansimek/voxloop/main/scripts/install.sh | bash -s -- --cli --server https://voice.example.ts.net --token <token>

set -euo pipefail

REPO="${VOXLOOP_REPO:-milansimek/voxloop}"
APP_ID="dev.voxloop.desktop"
BIN_DIR="${VOXLOOP_BIN_DIR:-$HOME/.local/bin}"
CONFIG_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/voxloop"
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/voxloop"
DESKTOP_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
AUTOSTART_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/autostart"
ICON_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/128x128/apps"

# Safe under `set -u` even when piped via `curl ... | bash`
SCRIPT_SOURCE="${BASH_SOURCE[0]:-}"
LOCAL_REPO_ROOT=""
if [[ -n "${SCRIPT_SOURCE}" && -f "${SCRIPT_SOURCE}" ]]; then
  _script_dir="$(cd "$(dirname "${SCRIPT_SOURCE}")" && pwd)"
  if [[ -f "${_script_dir}/../Cargo.toml" ]]; then
    LOCAL_REPO_ROOT="$(cd "${_script_dir}/.." && pwd)"
  fi
fi

INSTALL_CLI=false
INSTALL_DESKTOP=false
INSTALL_SERVER=false
ROLE_EXPLICIT=false
VERSION="${VOXLOOP_VERSION:-latest}"
SERVER_URL="${VOXLOOP_SERVER:-}"
TOKEN="${VOXLOOP_TOKEN:-}"
TARGET_MONITOR=""
POS_OVERRIDE=""
SKIP_MODELS=false
ENABLE_AUTOSTART=true
DRY_RUN=false

log()  { printf '[voxloop] %s\n' "$*"; }
ok()   { printf '[ok] %s\n' "$*"; }
warn() { printf '[warn] %s\n' "$*" >&2; }
die()  { printf '[error] %s\n' "$*" >&2; exit 1; }

usage() {
  cat <<'EOF'
VoxLoop installer (Linux & macOS)

Usage:
  install.sh [ROLES...] [OPTIONS...]

Roles (if none specified: --cli, plus --desktop when running on macOS or Linux GUI):
  --all                 Install server + CLI + agent skill + desktop app
  --desktop             Install desktop system tray app (Linux .deb/.rpm/.AppImage, macOS .dmg)
  --cli                 Install `voxloop` CLI and agent SKILL.md
  --server              Install `voxloop-server`, local STT/TTS models, token, and systemd unit

Options:
  --server URL          Pre-seed VoxLoop server URL (e.g. https://voice.example.ts.net)
  --server-url URL      Explicit alias for pre-seeding the server URL (usable alongside --server role)
  --token TOKEN         Optional bearer token for `voxloop` authentication
  --version TAG         Release tag to install (default: latest, e.g. v0.3.0)
  --monitor NAME        Linux KDE Plasma: anchor popover rule to a specific display (e.g. DP-2)
  --pos X,Y             Linux KDE Plasma: override popover coordinates with logical X,Y
  --skip-models         With --server: skip downloading Parakeet v3 + Kokoro-82M models now
  --no-autostart        With --desktop: skip creating ~/.config/autostart desktop entry
  --dry-run             Print planned actions without downloading or modifying the system
  -h, --help            Show this help text

Examples:
  curl -fsSL https://raw.githubusercontent.com/milansimek/voxloop/main/scripts/install.sh | bash
  curl -fsSL https://raw.githubusercontent.com/milansimek/voxloop/main/scripts/install.sh | bash -s -- --all
  curl -fsSL https://raw.githubusercontent.com/milansimek/voxloop/main/scripts/install.sh | bash -s -- --server
  curl -fsSL https://raw.githubusercontent.com/milansimek/voxloop/main/scripts/install.sh | bash -s -- --desktop --server https://voice.example.ts.net
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --all)
      INSTALL_CLI=true
      INSTALL_DESKTOP=true
      INSTALL_SERVER=true
      ROLE_EXPLICIT=true
      shift
      ;;
    --cli)
      INSTALL_CLI=true
      ROLE_EXPLICIT=true
      shift
      ;;
    --desktop)
      INSTALL_DESKTOP=true
      ROLE_EXPLICIT=true
      shift
      ;;
    --server)
      if [[ $# -ge 2 && "$2" =~ ^https?:// ]]; then
        SERVER_URL="$2"
        shift 2
      else
        INSTALL_SERVER=true
        ROLE_EXPLICIT=true
        shift
      fi
      ;;
    --server=*)
      SERVER_URL="${1#--server=}"
      shift
      ;;
    --server-url)
      [[ $# -ge 2 ]] || die "--server-url requires an http:// or https:// URL"
      SERVER_URL="$2"
      shift 2
      ;;
    --server-url=*)
      SERVER_URL="${1#--server-url=}"
      shift
      ;;
    --token)
      [[ $# -ge 2 ]] || die "--token requires a value"
      TOKEN="$2"
      shift 2
      ;;
    --token=*)
      TOKEN="${1#--token=}"
      shift
      ;;
    --version)
      [[ $# -ge 2 ]] || die "--version requires a release tag (e.g. v0.2.4)"
      VERSION="$2"
      shift 2
      ;;
    --version=*)
      VERSION="${1#--version=}"
      shift
      ;;
    --monitor)
      [[ $# -ge 2 ]] || die "--monitor requires an output name (e.g. DP-2)"
      TARGET_MONITOR="$2"
      shift 2
      ;;
    --pos)
      [[ $# -ge 2 ]] || die "--pos requires X,Y coordinates"
      POS_OVERRIDE="$2"
      if [[ ! "${POS_OVERRIDE}" =~ ^-?[0-9]+,-?[0-9]+$ ]]; then
        die "Invalid --pos value '${POS_OVERRIDE}' (expected integer X,Y, e.g. 1526,462)"
      fi
      shift 2
      ;;
    --skip-models)
      SKIP_MODELS=true
      shift
      ;;
    --no-autostart)
      ENABLE_AUTOSTART=false
      shift
      ;;
    --dry-run)
      DRY_RUN=true
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      die "Unknown argument: $1 (run with --help for usage)"
      ;;
  esac
done

# Normalize optional SERVER_URL
if [[ -n "${SERVER_URL}" ]]; then
  SERVER_URL="${SERVER_URL%/}"
  if [[ ! "${SERVER_URL}" =~ ^https?:// ]]; then
    die "Server URL must start with http:// or https:// (got '${SERVER_URL}')"
  fi
fi

# Detect OS and CPU architecture
UNAME_S="$(uname -s)"
UNAME_M="$(uname -m)"

case "${UNAME_S}" in
  Linux)  OS="linux" ;;
  Darwin) OS="macos" ;;
  *)      die "Unsupported operating system: ${UNAME_S} (use scripts/install.ps1 on Windows)" ;;
esac

case "${UNAME_M}" in
  x86_64|amd64)   ARCH="x86_64" ;;
  aarch64|arm64)  ARCH="arm64" ;;
  *)              die "Unsupported CPU architecture: ${UNAME_M}" ;;
esac

# Default role selection when no role flag was passed
if [[ "${ROLE_EXPLICIT}" == "false" ]]; then
  INSTALL_CLI=true
  if [[ "${OS}" == "macos" ]]; then
    INSTALL_DESKTOP=true
  elif [[ -n "${DISPLAY:-}" || -n "${WAYLAND_DISPLAY:-}" ]]; then
    INSTALL_DESKTOP=true
  fi
fi

# Always include CLI when desktop or server is selected? Keep explicit choices honored,
# except default path already enables CLI + Desktop on GUI sessions.
if [[ "${DRY_RUN}" == "true" ]]; then
  log "Dry run summary:"
  log "  Repo:      ${REPO}"
  log "  Version:   ${VERSION}"
  log "  Platform:  ${OS}-${ARCH}"
  log "  Roles:     cli=${INSTALL_CLI} desktop=${INSTALL_DESKTOP} server=${INSTALL_SERVER}"
  log "  ServerURL: ${SERVER_URL:-<none>}"
  log "  Bin dir:   ${BIN_DIR}"
  exit 0
fi

command -v curl >/dev/null 2>&1 || die "curl is required to install VoxLoop"

TMP_DIR="$(mktemp -d)"
cleanup() {
  rm -rf "${TMP_DIR}"
}
trap cleanup EXIT

RELEASE_JSON_FILE="${TMP_DIR}/release.json"
RELEASE_TAG=""

fetch_release_metadata() {
  if [[ -s "${RELEASE_JSON_FILE}" ]]; then
    return 0
  fi

  local api_url
  if [[ "${VERSION}" == "latest" ]]; then
    api_url="https://api.github.com/repos/${REPO}/releases/latest"
  else
    api_url="https://api.github.com/repos/${REPO}/releases/tags/${VERSION}"
  fi

  log "Fetching release metadata from ${REPO} (${VERSION})..."
  local curl_args=(-fsSL -H "Accept: application/vnd.github+json" -H "User-Agent: voxloop-installer")
  if [[ -n "${GITHUB_TOKEN:-}" ]]; then
    curl_args+=(-H "Authorization: Bearer ${GITHUB_TOKEN}")
  fi

  if ! curl "${curl_args[@]}" "${api_url}" -o "${RELEASE_JSON_FILE}"; then
    die "Failed to fetch release metadata from ${api_url}. Check network access or verify that a GitHub Release exists."
  fi

  RELEASE_TAG="$(grep -m1 '"tag_name"' "${RELEASE_JSON_FILE}" | sed -E 's/.*"tag_name"[[:space:]]*:[[:space:]]*"([^"]+)".*/\1/' || true)"
  if [[ -z "${RELEASE_TAG}" ]]; then
    die "Could not parse tag_name from GitHub release response."
  fi
  ok "Resolved release ${RELEASE_TAG}"
}

find_asset_url() {
  local pattern="$1"
  grep -oE '"browser_download_url"[[:space:]]*:[[:space:]]*"[^"]+"' "${RELEASE_JSON_FILE}" \
    | sed -E 's/.*"browser_download_url"[[:space:]]*:[[:space:]]*"([^"]+)".*/\1/' \
    | grep -E "${pattern}" \
    | head -n 1 || true
}

verify_sha256_if_available() {
  local file_path="$1"
  local asset_name
  asset_name="$(basename "${file_path}")"
  local sha_url
  sha_url="$(find_asset_url "/${asset_name}\.sha256$" || true)"
  if [[ -z "${sha_url}" ]]; then
    return 0
  fi

  local sha_file="${TMP_DIR}/${asset_name}.sha256"
  if ! curl -fsSL -H "User-Agent: voxloop-installer" "${sha_url}" -o "${sha_file}" 2>/dev/null; then
    return 0
  fi

  local expected actual
  expected="$(awk '{print $1}' "${sha_file}")"
  if [[ -z "${expected}" ]]; then
    return 0
  fi

  if command -v sha256sum >/dev/null 2>&1; then
    actual="$(sha256sum "${file_path}" | awk '{print $1}')"
  elif command -v shasum >/dev/null 2>&1; then
    actual="$(shasum -a 256 "${file_path}" | awk '{print $1}')"
  else
    warn "No sha256sum/shasum tool found; skipping checksum verification for ${asset_name}."
    return 0
  fi

  if [[ "${expected}" != "${actual}" ]]; then
    die "SHA-256 mismatch for ${asset_name} (expected ${expected}, got ${actual})"
  fi
  ok "Verified SHA-256 for ${asset_name}"
}

download_asset() {
  local pattern="$1"
  local label="$2"
  local url
  url="$(find_asset_url "${pattern}")"
  if [[ -z "${url}" ]]; then
    return 1
  fi

  local filename
  filename="$(basename "${url}")"
  local dest="${TMP_DIR}/${filename}"
  log "Downloading ${label} (${filename})..."
  curl -fL --progress-bar -H "User-Agent: voxloop-installer" "${url}" -o "${dest}"
  verify_sha256_if_available "${dest}"
  printf '%s\n' "${dest}"
}

ensure_bin_dir() {
  mkdir -p "${BIN_DIR}"
}

install_agent_skills() {
  local skill_tmp="${TMP_DIR}/SKILL.md"
  if [[ -n "${LOCAL_REPO_ROOT}" && -f "${LOCAL_REPO_ROOT}/skill/SKILL.md" ]]; then
    cp "${LOCAL_REPO_ROOT}/skill/SKILL.md" "${skill_tmp}"
  else
    local ref="${RELEASE_TAG:-main}"
    local raw_url="https://raw.githubusercontent.com/${REPO}/${ref}/skill/SKILL.md"
    if ! curl -fsSL -H "User-Agent: voxloop-installer" "${raw_url}" -o "${skill_tmp}" 2>/dev/null; then
      curl -fsSL -H "User-Agent: voxloop-installer" \
        "https://raw.githubusercontent.com/${REPO}/main/skill/SKILL.md" -o "${skill_tmp}" \
        || warn "Could not download skill/SKILL.md; skipping skill installation."
    fi
  fi

  if [[ ! -s "${skill_tmp}" ]]; then
    return 0
  fi

  local agents_skill_dir="${HOME}/.agents/skills/voxloop"
  mkdir -p "${agents_skill_dir}"
  cp "${skill_tmp}" "${agents_skill_dir}/SKILL.md"
  ok "Installed agent skill: ${agents_skill_dir}/SKILL.md"

  if [[ -d "${HOME}/.claude" ]]; then
    local claude_skill_dir="${HOME}/.claude/skills/voxloop"
    mkdir -p "${claude_skill_dir}"
    cp "${skill_tmp}" "${claude_skill_dir}/SKILL.md"
    ok "Installed Claude Code skill: ${claude_skill_dir}/SKILL.md"
  fi
}

install_cli() {
  fetch_release_metadata
  ensure_bin_dir

  local archive
  archive="$(download_asset "/voxloop-${OS}-${ARCH}\.tar\.gz$" "voxloop CLI" || true)"
  if [[ -z "${archive}" ]]; then
    die "No prebuilt voxloop binary found for ${OS}-${ARCH} in release ${RELEASE_TAG}."
  fi

  local extract_dir="${TMP_DIR}/voxloop-extract"
  mkdir -p "${extract_dir}"
  tar -xzf "${archive}" -C "${extract_dir}"

  local cli_bin
  cli_bin="$(find "${extract_dir}" -type f -name "voxloop" | head -n 1 || true)"
  [[ -n "${cli_bin}" ]] || die "voxloop binary not found inside ${archive}"

  install -m 0755 "${cli_bin}" "${BIN_DIR}/voxloop"
  ok "Installed voxloop CLI: ${BIN_DIR}/voxloop"

  install_agent_skills

  if [[ -n "${SERVER_URL}" ]]; then
    local cfg_args=(config set --server "${SERVER_URL}")
    if [[ -n "${TOKEN}" ]]; then
      cfg_args+=(--token "${TOKEN}")
    fi
    "${BIN_DIR}/voxloop" "${cfg_args[@]}"
    ok "Configured voxloop server URL: ${SERVER_URL}"
  fi
}

apply_kde_kwin_rule() {
  local kwin_rc="${XDG_CONFIG_HOME:-$HOME/.config}/kwinrulesrc"
  local rule_uuid="voxloop-popover"

  if ! command -v kwriteconfig6 >/dev/null 2>&1; then
    return 0
  fi

  # Compute bottom-right logical coordinates (popover 378x560 + 16px right / 58px bottom panel margin)
  local pos_x=1526
  local pos_y=462
  local out_name="default"
  local out_origin="0,0"
  local out_size="1920x1080"
  local out_scale="1"
  local pos_note=""
  local detect_status=""

  if [[ -n "${POS_OVERRIDE}" ]]; then
    IFS=',' read -r pos_x pos_y <<< "${POS_OVERRIDE}"
    pos_note="manual --pos -> pos ${pos_x},${pos_y}"
  elif command -v kscreen-doctor >/dev/null 2>&1; then
    read -r detect_status out_name out_origin out_size out_scale pos_x pos_y <<< "$(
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
            else print "NOT_FOUND fallback 0,0 1920x1080 1 1526 462";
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
    if [[ "${detect_status}" == "NOT_FOUND" ]]; then
      die "Enabled monitor '${TARGET_MONITOR}' not found in 'kscreen-doctor -o'."
    fi
    pos_note="output: ${out_name}, geom: ${out_origin} ${out_size}, scale: ${out_scale} -> pos ${pos_x},${pos_y}"
  elif command -v xrandr >/dev/null 2>&1; then
    read -r detect_status out_name out_origin out_size out_scale pos_x pos_y <<< "$(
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
            else print "NOT_FOUND fallback 0,0 1920x1080 1 1526 462";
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
    if [[ "${detect_status}" == "NOT_FOUND" ]]; then
      die "Enabled monitor '${TARGET_MONITOR}' not found in 'xrandr --current'."
    fi
    pos_note="output: ${out_name}, geom: ${out_origin} ${out_size}, scale: ${out_scale} -> pos ${pos_x},${pos_y}"
  else
    pos_note="default 1920x1080 -> pos ${pos_x},${pos_y}"
  fi

  kwriteconfig6 --file "${kwin_rc}" --group "${rule_uuid}" --key Description "VoxLoop Popover"
  kwriteconfig6 --file "${kwin_rc}" --group "${rule_uuid}" --key wmclass "voxloop-desktop"
  kwriteconfig6 --file "${kwin_rc}" --group "${rule_uuid}" --key wmclassmatch 2
  kwriteconfig6 --file "${kwin_rc}" --group "${rule_uuid}" --key wmclasscomplete false
  kwriteconfig6 --file "${kwin_rc}" --group "${rule_uuid}" --key title "VoxLoop"
  kwriteconfig6 --file "${kwin_rc}" --group "${rule_uuid}" --key titlematch 1
  kwriteconfig6 --file "${kwin_rc}" --group "${rule_uuid}" --key above true
  kwriteconfig6 --file "${kwin_rc}" --group "${rule_uuid}" --key aboverule 2
  kwriteconfig6 --file "${kwin_rc}" --group "${rule_uuid}" --key skiptaskbar true
  kwriteconfig6 --file "${kwin_rc}" --group "${rule_uuid}" --key skiptaskbarrule 2
  kwriteconfig6 --file "${kwin_rc}" --group "${rule_uuid}" --key skippager true
  kwriteconfig6 --file "${kwin_rc}" --group "${rule_uuid}" --key skippagerrule 2
  kwriteconfig6 --file "${kwin_rc}" --group "${rule_uuid}" --key skipswitcher true
  kwriteconfig6 --file "${kwin_rc}" --group "${rule_uuid}" --key skipswitcherrule 2
  kwriteconfig6 --file "${kwin_rc}" --group "${rule_uuid}" --key noborder true
  kwriteconfig6 --file "${kwin_rc}" --group "${rule_uuid}" --key noborderrule 2
  kwriteconfig6 --file "${kwin_rc}" --group "${rule_uuid}" --key size "378,560"
  kwriteconfig6 --file "${kwin_rc}" --group "${rule_uuid}" --key sizerule 2
  kwriteconfig6 --file "${kwin_rc}" --group "${rule_uuid}" --key position "${pos_x},${pos_y}"
  kwriteconfig6 --file "${kwin_rc}" --group "${rule_uuid}" --key positionrule 2
  kwriteconfig6 --file "${kwin_rc}" --group "${rule_uuid}" --key desktops '\0'
  kwriteconfig6 --file "${kwin_rc}" --group "${rule_uuid}" --key desktopsrule 2

  local existing_rules new_rules count
  existing_rules="$(kreadconfig6 --file "${kwin_rc}" --group General --key rules 2>/dev/null || true)"
  if [[ ",${existing_rules}," != *",${rule_uuid},"* ]]; then
    if [[ -n "${existing_rules}" ]]; then
      new_rules="${existing_rules},${rule_uuid}"
    else
      new_rules="${rule_uuid}"
    fi
    count="$(awk -F',' '{print NF}' <<< "${new_rules}")"
    kwriteconfig6 --file "${kwin_rc}" --group General --key rules "${new_rules}"
    kwriteconfig6 --file "${kwin_rc}" --group General --key count "${count}"
  fi

  if command -v qdbus6 >/dev/null 2>&1; then
    qdbus6 org.kde.KWin /KWin reconfigure >/dev/null 2>&1 || true
  elif command -v qdbus >/dev/null 2>&1; then
    qdbus org.kde.KWin /KWin reconfigure >/dev/null 2>&1 || true
  fi
  ok "Applied KDE Plasma KWin popover rule '${rule_uuid}' (${pos_note}) and reloaded KWin"
}

install_linux_desktop_integration() {
  local bin_path="$1"
  local launch_cmd="${bin_path}"
  if [[ -x "/usr/bin/voxloop-launch" ]]; then
    launch_cmd="/usr/bin/voxloop-launch"
  elif command -v voxloop-launch >/dev/null 2>&1; then
    launch_cmd="$(command -v voxloop-launch)"
  fi

  mkdir -p "${DESKTOP_DIR}" "${ICON_DIR}"

  local icon_name="${APP_ID}"
  if [[ -n "${LOCAL_REPO_ROOT}" && -f "${LOCAL_REPO_ROOT}/crates/desktop/src-tauri/icons/128x128.png" ]]; then
    cp "${LOCAL_REPO_ROOT}/crates/desktop/src-tauri/icons/128x128.png" "${ICON_DIR}/${APP_ID}.png"
  elif [[ -f "/usr/share/icons/hicolor/128x128/apps/voxloop-desktop.png" ]]; then
    cp "/usr/share/icons/hicolor/128x128/apps/voxloop-desktop.png" "${ICON_DIR}/${APP_ID}.png"
  else
    icon_name="voxloop-desktop"
  fi

  local desktop_file="${DESKTOP_DIR}/${APP_ID}.desktop"
  cat > "${desktop_file}" <<EOF
[Desktop Entry]
Type=Application
Name=VoxLoop
Comment=VoxLoop system tray companion for coding agents
Exec=${launch_cmd}
Icon=${icon_name}
Terminal=false
Categories=Utility;Audio;
StartupNotify=false
StartupWMClass=voxloop-desktop
Actions=Toggle;

[Desktop Action Toggle]
Name=Toggle VoxLoop
Exec=${launch_cmd} --toggle
EOF
  chmod 0644 "${desktop_file}"
  ok "Installed desktop entry: ${desktop_file}"

  if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "${DESKTOP_DIR}" >/dev/null 2>&1 || true
  fi

  if [[ "${ENABLE_AUTOSTART}" == "true" ]]; then
    mkdir -p "${AUTOSTART_DIR}"
    cat > "${AUTOSTART_DIR}/${APP_ID}.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=VoxLoop
Comment=VoxLoop system tray companion for coding agents
Exec=${launch_cmd}
Icon=${icon_name}
Terminal=false
X-GNOME-Autostart-enabled=true
StartupNotify=false
EOF
    chmod 0644 "${AUTOSTART_DIR}/${APP_ID}.desktop"
    ok "Enabled autostart entry: ${AUTOSTART_DIR}/${APP_ID}.desktop"
  fi

  # Auto-detect KDE Plasma (Wayland or X11) and apply bottom-right popover rule only on KDE
  local de_lower
  de_lower="$(printf '%s' "${XDG_CURRENT_DESKTOP:-${DESKTOP_SESSION:-}}" | tr '[:upper:]' '[:lower:]')"
  if [[ "${de_lower}" == *kde* || "${de_lower}" == *plasma* ]]; then
    apply_kde_kwin_rule
  fi

  # Check Wayland evdev input group membership for bare-key Hold-to-Talk
  if id -nG "${USER}" 2>/dev/null | tr ' ' '\n' | grep -qx "input"; then
    ok "User '${USER}' is already in the 'input' group (evdev Push-to-Talk ready)"
  else
    local usermod_ok=false
    if command -v sudo >/dev/null 2>&1; then
      if sudo -n true 2>/dev/null; then
        log "Adding '${USER}' to the 'input' group for Wayland evdev Hold-to-Talk..."
        sudo -n usermod -aG input "${USER}" && usermod_ok=true || true
      elif [[ -r /dev/tty && -w /dev/tty ]]; then
        log "Adding '${USER}' to the 'input' group for Wayland evdev Hold-to-Talk..."
        sudo usermod -aG input "${USER}" </dev/tty && usermod_ok=true || true
      fi
    fi
    if [[ "${usermod_ok}" == "true" ]]; then
      ok "Added '${USER}' to 'input' group."
      log "  Zero-reboot start:   sg input -c \"${bin_path} >/dev/null 2>&1 &\""
      log "  Or log out/in once. (Tip: 'xdg-desktop-portal' in Settings works immediately without logout!)"
    else
      warn "User '${USER}' is not in the 'input' group (needed for default Wayland evdev Push-to-Talk)."
      warn "  Run: sudo usermod -aG input ${USER}"
      warn "  Zero-reboot start: sg input -c \"${bin_path} >/dev/null 2>&1 &\""
      warn "  Or switch to 'xdg-desktop-portal' in VoxLoop Settings (works immediately without logout)."
    fi
  fi
}

install_desktop_linux() {
  fetch_release_metadata

  local installed_bin=""
  if command -v dpkg >/dev/null 2>&1 && [[ "${ARCH}" == "x86_64" ]]; then
    local deb_file
    deb_file="$(download_asset "_amd64\.deb$" "VoxLoop Linux .deb" || true)"
    if [[ -n "${deb_file}" ]]; then
      log "Installing ${deb_file}..."
      if command -v apt-get >/dev/null 2>&1; then
        sudo apt-get install -y "${deb_file}"
      else
        sudo dpkg -i "${deb_file}" || sudo apt-get -f install -y
      fi
      if [[ -x "/usr/bin/voxloop-launch" ]]; then
        installed_bin="/usr/bin/voxloop-launch"
      else
        installed_bin="$(command -v voxloop-launch || command -v voxloop-desktop || echo "/usr/bin/voxloop-desktop")"
      fi
      ok "Installed VoxLoop desktop package (${installed_bin})"
    fi
  fi

  if [[ -z "${installed_bin}" && "${ARCH}" == "x86_64" ]] && { command -v dnf >/dev/null 2>&1 || command -v zypper >/dev/null 2>&1 || command -v rpm >/dev/null 2>&1; }; then
    local rpm_file
    rpm_file="$(download_asset "\.x86_64\.rpm$|\.rpm$" "VoxLoop Linux .rpm" || true)"
    if [[ -n "${rpm_file}" ]]; then
      log "Installing ${rpm_file}..."
      if command -v dnf >/dev/null 2>&1; then
        sudo dnf install -y "${rpm_file}"
      elif command -v zypper >/dev/null 2>&1; then
        sudo zypper --non-interactive install --allow-unsigned-rpm "${rpm_file}"
      else
        sudo rpm -Uvh "${rpm_file}"
      fi
      if [[ -x "/usr/bin/voxloop-launch" ]]; then
        installed_bin="/usr/bin/voxloop-launch"
      else
        installed_bin="$(command -v voxloop-launch || command -v voxloop-desktop || echo "/usr/bin/voxloop-desktop")"
      fi
      ok "Installed VoxLoop desktop package (${installed_bin})"
    fi
  fi

  if [[ -z "${installed_bin}" ]]; then
    ensure_bin_dir
    local appimage
    appimage="$(download_asset "_amd64\.AppImage$|\.AppImage$" "VoxLoop Linux AppImage" || true)"
    if [[ -z "${appimage}" ]]; then
      die "No Linux desktop package (.deb, .rpm, or .AppImage) found in release ${RELEASE_TAG}."
    fi
    install -m 0755 "${appimage}" "${BIN_DIR}/voxloop-desktop"
    installed_bin="${BIN_DIR}/voxloop-desktop"
    ok "Installed VoxLoop AppImage: ${installed_bin}"
  fi

  install_linux_desktop_integration "${installed_bin}"
}

install_desktop_macos() {
  fetch_release_metadata

  local dmg_pattern
  if [[ "${ARCH}" == "arm64" ]]; then
    dmg_pattern="aarch64\.dmg$|arm64\.dmg$"
  else
    dmg_pattern="x64\.dmg$|x86_64\.dmg$"
  fi

  local dmg_file
  dmg_file="$(download_asset "${dmg_pattern}" "VoxLoop macOS .dmg" || true)"
  if [[ -z "${dmg_file}" ]]; then
    die "No macOS .dmg found for ${ARCH} in release ${RELEASE_TAG}."
  fi

  local mount_dir="${TMP_DIR}/dmg-mount"
  mkdir -p "${mount_dir}"
  log "Mounting ${dmg_file}..."
  hdiutil attach "${dmg_file}" -mountpoint "${mount_dir}" -nobrowse -quiet

  local app_bundle
  app_bundle="$(find "${mount_dir}" -maxdepth 2 -name "*.app" | head -n 1 || true)"
  if [[ -z "${app_bundle}" ]]; then
    hdiutil detach "${mount_dir}" -quiet || true
    die "No .app bundle found inside ${dmg_file}"
  fi

  local app_name
  app_name="$(basename "${app_bundle}")"
  rm -rf "/Applications/${app_name}"
  cp -R "${app_bundle}" "/Applications/${app_name}"
  hdiutil detach "${mount_dir}" -quiet || true
  ok "Installed /Applications/${app_name}"
}

generate_token() {
  if command -v openssl >/dev/null 2>&1; then
    openssl rand -hex 24
  else
    LC_ALL=C tr -dc 'a-f0-9' </dev/urandom | head -c 48
    printf '\n'
  fi
}

install_server() {
  fetch_release_metadata
  ensure_bin_dir

  local archive
  archive="$(download_asset "/voxloop-server-${OS}-${ARCH}\.tar\.gz$" "voxloop-server" || true)"
  if [[ -z "${archive}" ]]; then
    die "No prebuilt voxloop-server binary found for ${OS}-${ARCH} in release ${RELEASE_TAG}."
  fi

  local extract_dir="${TMP_DIR}/server-extract"
  mkdir -p "${extract_dir}"
  tar -xzf "${archive}" -C "${extract_dir}"

  local srv_bin
  srv_bin="$(find "${extract_dir}" -type f -name "voxloop-server" | head -n 1 || true)"
  [[ -n "${srv_bin}" ]] || die "voxloop-server binary not found inside ${archive}"

  install -m 0755 "${srv_bin}" "${BIN_DIR}/voxloop-server"
  ok "Installed voxloop-server: ${BIN_DIR}/voxloop-server"

  # Install bundled web/dist PWA assets if included in the archive
  local web_src=""
  if [[ -d "${extract_dir}/web/dist" ]]; then
    web_src="${extract_dir}/web/dist"
  else
    web_src="$(find "${extract_dir}" -type d -name "dist" | head -n 1 || true)"
  fi
  mkdir -p "${DATA_DIR}/web"
  if [[ -n "${web_src}" && -f "${web_src}/index.html" ]]; then
    rm -rf "${DATA_DIR}/web/dist"
    cp -R "${web_src}" "${DATA_DIR}/web/dist"
    ok "Installed embedded Svelte 5 PWA assets: ${DATA_DIR}/web/dist"
  fi

  if ! command -v ffmpeg >/dev/null 2>&1; then
    warn "ffmpeg is not installed (required for transcribing voice replies)."
    if [[ "${OS}" == "linux" ]]; then
      warn "  Install with: sudo apt-get install -y ffmpeg   (or your distro's package manager)"
    else
      warn "  Install with: brew install ffmpeg"
    fi
  fi

  mkdir -p "${CONFIG_DIR}"
  chmod 0700 "${CONFIG_DIR}"

  local env_file="${CONFIG_DIR}/server.env"
  local effective_token=""
  if [[ -f "${env_file}" ]]; then
    ok "Keeping existing server environment file: ${env_file}"
    effective_token="$(grep -E '^VOXLOOP_TOKEN=' "${env_file}" | head -n 1 | cut -d'=' -f2- || true)"
  else
    effective_token="${TOKEN:-$(generate_token)}"
    umask 077
    cat > "${env_file}" <<EOF
# VoxLoop server configuration (permissions 0600)
VOXLOOP_BIND=127.0.0.1:8787
VOXLOOP_DATA_DIR=${DATA_DIR}
VOXLOOP_WEB_DIR=${DATA_DIR}/web/dist
VOXLOOP_TOKEN=${effective_token}
TTS_PROVIDER=local_kokoro
TTS_INTRO_VOICE=bf_emma
TTS_LEAD_IN_MS=500
# Optional Stage-2 LLM smart dispatch router (OpenAI-compatible):
# DISPATCH_LLM_URL=http://127.0.0.1:11434/v1
# DISPATCH_LLM_MODEL=qwen2.5:3b
EOF
    chmod 0600 "${env_file}"
    ok "Generated bearer token & server config: ${env_file} (0600)"
  fi

  if [[ "${SKIP_MODELS}" == "true" ]]; then
    log "Skipping model download (--skip-models). Download them before starting with:"
    log "  ${BIN_DIR}/voxloop-server download-models --models all --data-dir \"${DATA_DIR}\""
  else
    log "Downloading local Parakeet TDT 0.6B v3 STT + Kokoro-82M TTS ONNX models (~700 MB)..."
    "${BIN_DIR}/voxloop-server" download-models --models all --data-dir "${DATA_DIR}"
    ok "Local speech models ready in ${DATA_DIR}/models"
  fi

  if [[ "${OS}" == "linux" ]] && command -v systemctl >/dev/null 2>&1; then
    local systemd_dir="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
    mkdir -p "${systemd_dir}"
    cat > "${systemd_dir}/voxloop.service" <<EOF
[Unit]
Description=VoxLoop server (local STT/TTS + SSE + Web Push)
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
EnvironmentFile=${env_file}
ExecStart=${BIN_DIR}/voxloop-server serve
Restart=on-failure
RestartSec=3

[Install]
WantedBy=default.target
EOF
    chmod 0644 "${systemd_dir}/voxloop.service"
    if systemctl --user daemon-reload >/dev/null 2>&1; then
      systemctl --user enable --now voxloop.service
      ok "Installed and started user service: voxloop.service"
    else
      ok "Wrote systemd user unit: ${systemd_dir}/voxloop.service"
      warn "Could not reach user systemd bus (start manually with: systemctl --user enable --now voxloop.service)"
    fi
  else
    log "Start the server manually with:"
    log "  set -a && source \"${env_file}\" && set +a && ${BIN_DIR}/voxloop-server serve"
  fi

  # Auto-configure local voxloop when installing server + CLI without an external URL
  if [[ "${INSTALL_CLI}" == "true" && -z "${SERVER_URL}" && -x "${BIN_DIR}/voxloop" ]]; then
    local local_args=(config set --server "http://127.0.0.1:8787")
    if [[ -n "${effective_token}" ]]; then
      local_args+=(--token "${effective_token}")
    fi
    "${BIN_DIR}/voxloop" "${local_args[@]}"
    ok "Configured local voxloop -> http://127.0.0.1:8787"
  fi
}

# Execute selected roles
if [[ "${INSTALL_CLI}" == "true" ]]; then
  install_cli
fi

if [[ "${INSTALL_DESKTOP}" == "true" ]]; then
  if [[ "${OS}" == "linux" ]]; then
    install_desktop_linux
  else
    install_desktop_macos
  fi
fi

if [[ "${INSTALL_SERVER}" == "true" ]]; then
  install_server
fi

# Seed config.json with SERVER_URL if --server URL was passed without --cli
if [[ -n "${SERVER_URL}" && "${INSTALL_CLI}" == "false" ]]; then
  mkdir -p "${CONFIG_DIR}"
  chmod 0700 "${CONFIG_DIR}"
  if [[ ! -f "${CONFIG_DIR}/config.json" ]]; then
    umask 077
    if [[ -n "${TOKEN}" ]]; then
      printf '{\n  "server_url": "%s",\n  "token": "%s"\n}\n' "${SERVER_URL}" "${TOKEN}" > "${CONFIG_DIR}/config.json"
    else
      printf '{\n  "server_url": "%s"\n}\n' "${SERVER_URL}" > "${CONFIG_DIR}/config.json"
    fi
    chmod 0600 "${CONFIG_DIR}/config.json"
    ok "Saved server URL to ${CONFIG_DIR}/config.json"
  fi
fi

echo
ok "VoxLoop installation complete!"

if [[ ":${PATH}:" != *":${BIN_DIR}:"* ]]; then
  echo
  warn "${BIN_DIR} is not currently in your PATH. Add it to your shell profile:"
  echo "  export PATH=\"${BIN_DIR}:\$PATH\""
fi

if [[ "${INSTALL_SERVER}" == "true" ]]; then
  echo
  log "Expose over HTTPS (required for Android PWA & Web Push), e.g. with Tailscale:"
  echo "  tailscale serve --bg http://127.0.0.1:8787"
  echo "  Check logs: journalctl --user -u voxloop.service -f"
fi

if [[ "${INSTALL_DESKTOP}" == "true" ]]; then
  echo
  if [[ -n "${SERVER_URL}" ]]; then
    log "Open VoxLoop -> Settings -> Server URL and enter: ${SERVER_URL}"
  else
    log "Launch VoxLoop from your app menu (or run 'voxloop-desktop') and set your Server URL in Settings."
  fi
fi
