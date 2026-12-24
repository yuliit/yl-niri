#!/usr/bin/env bash
# yl-niri-shell 卸载。
#
# 用法：
#   ./scripts/uninstall.sh           # 删二进制 + 摘掉 niri 配置里的 include
#   ./scripts/uninstall.sh --purge   # 同时删除 ~/.config/yl-niri-shell

set -euo pipefail

BIN_DIR="${YL_BIN_DIR:-$HOME/.local/bin}"
CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}"
DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
YL_DIR="$CONFIG_HOME/yl-niri-shell"
LEGACY_DIR="$CONFIG_HOME/yl-niri"
NIRI_CONFIG="$CONFIG_HOME/niri/config.kdl"
BINARIES=(yl yld yl-bar yl-dock yl-notify yl-panel yl-term yl-lock yl-files yl-settings yl-monitor yl-note yl-pic yl-music yl-video yl-record)

PURGE=0
for arg in "$@"; do
    case "$arg" in
        --purge) PURGE=1 ;;
        -h | --help)
            sed -n '2,8p' "${BASH_SOURCE[0]}" | sed 's/^# *//'
            exit 0
            ;;
        *)
            echo "未知参数：$arg" >&2
            exit 2
            ;;
    esac
done

log() { printf '\033[1;34m==>\033[0m %s\n' "$*"; }

# 先停掉正在跑的组件，否则删了二进制它们还在内存里活着。
if command -v pkill >/dev/null; then
    for name in yld yl-bar yl-dock yl-notify; do
        pkill -x "$name" 2>/dev/null || true
    done
fi

log "删除二进制"
for name in "${BINARIES[@]}"; do
    rm -f "$BIN_DIR/$name"
done

log "删除启动器条目"
rm -f "$DATA_HOME/applications"/yl-*.desktop

if [[ -f "$NIRI_CONFIG" ]]; then
    # 旧名和新名都摘一遍：升级后没跑过 install.sh 的机器，include 里还是旧路径。
    for dir in "$YL_DIR" "$LEGACY_DIR"; do
        include_line="include \"$dir/generated/niri.kdl\""
        if grep -qF "$include_line" "$NIRI_CONFIG"; then
            log "从 $NIRI_CONFIG 摘掉 include（$dir）"
            tmp="$(mktemp)"
            grep -vF "$include_line" "$NIRI_CONFIG" >"$tmp" || true
            cat "$tmp" >"$NIRI_CONFIG"
            rm -f "$tmp"
        fi
    done
fi

if [[ "$PURGE" -eq 1 ]]; then
    # 改名前的老目录一起清掉，否则卸载完还留着一份没人认领的配置。
    for dir in "$YL_DIR" "$LEGACY_DIR"; do
        if [[ -d "$dir" ]]; then
            log "删除 $dir"
            rm -rf "$dir"
        fi
    done
fi

cat <<EOF

卸载完成。$([[ "$PURGE" -eq 1 ]] && echo "配置已清除。" || echo "配置保留在 $YL_DIR（加 --purge 可一并删除）。")
EOF