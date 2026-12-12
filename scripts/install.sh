#!/usr/bin/env bash
# yl-niri 一键安装（Arch Linux）。
#
# 用法：
#   ./scripts/install.sh              # 装依赖 + 构建 + 装二进制 + 初始化配置
#   ./scripts/install.sh --no-deps    # 跳过 pacman（依赖已齐时）
#   ./scripts/install.sh --no-build   # 跳过 cargo build（复用已有产物）
#
# 幂等：重复执行只更新二进制与派生配置，不会覆盖用户改过的 config.toml。

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_DIR="${YL_BIN_DIR:-$HOME/.local/bin}"
CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}"
YL_DIR="$CONFIG_HOME/yl-niri"
NIRI_CONFIG="$CONFIG_HOME/niri/config.kdl"
BINARIES=(yl yld yl-bar yl-notify yl-panel yl-term yl-lock yl-files yl-settings yl-note yl-pic yl-music yl-video yl-record)

# 运行时依赖。分两类：pacman 装的图形/系统组件，以及代码里直接调用的命令行工具
# （wl-clipboard 供剪贴板、wireplumber 提供 wpctl、playerctl 供媒体键）。
# gcc / pkgconf 是构建期依赖：wayland-backend 会用 cc 编一小段 C 胶水代码。
PKGS=(
    niri
    wayland
    wayland-protocols
    xorg-xwayland
    pipewire
    pipewire-pulse
    wireplumber
    networkmanager
    wl-clipboard
    playerctl
    polkit-gnome
    gnome-keyring
    xdg-desktop-portal
    xdg-desktop-portal-gtk
    inter-font
    ttf-jetbrains-mono-nerd
    noto-fonts
    noto-fonts-cjk
    ffmpeg
    wf-recorder
    gcc
    pkgconf
)

DO_DEPS=1
DO_BUILD=1
for arg in "$@"; do
    case "$arg" in
        --no-deps) DO_DEPS=0 ;;
        --no-build) DO_BUILD=0 ;;
        -h | --help)
            sed -n '2,9p' "${BASH_SOURCE[0]}" | sed 's/^# *//'
            exit 0
            ;;
        *)
            echo "未知参数：$arg" >&2
            exit 2
            ;;
    esac
done

log() { printf '\033[1;34m==>\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m[!]\033[0m %s\n' "$*"; }
die() {
    printf '\033[1;31m[x]\033[0m %s\n' "$*" >&2
    exit 1
}

# ── 1. 前置检查 ────────────────────────────────────────────────────────────

[[ "$(uname -s)" == "Linux" ]] || die "只能在 Linux 上安装（当前 $(uname -s)）"

# 装到 $HOME 下，用 root 跑会把配置和二进制落到 /root，之后普通用户找不到。
[[ $EUID -ne 0 ]] || die "请不要用 root 运行；用普通用户执行，脚本会在需要时调 sudo"

if [[ "$DO_DEPS" -eq 1 ]]; then
    command -v pacman >/dev/null || die "未找到 pacman，本脚本只支持 Arch Linux"
    if ! grep -q '^ID=arch' /etc/os-release 2>/dev/null; then
        warn "/etc/os-release 显示不是 Arch，继续可能失败"
    fi
    command -v sudo >/dev/null || die "缺少 sudo"
fi

# ── 2. 系统依赖 ────────────────────────────────────────────────────────────

if [[ "$DO_DEPS" -eq 1 ]]; then
    log "检查 pacman 依赖"
    # `pacman -T` 只打印缺失的包名，已装的不重复安装。
    missing="$(pacman -T "${PKGS[@]}" 2>/dev/null || true)"
    # 再按同步库过滤一次：个别字体包只在 AUR，`pacman -S` 遇到这种名字会整体失败，
    # 于是先摘出来单独提示，剩下的官方包照常安装。
    install_list=()
    unknown=()
    for pkg in $missing; do
        if pacman -Si "$pkg" >/dev/null 2>&1; then
            install_list+=("$pkg")
        else
            unknown+=("$pkg")
        fi
    done
    if [[ ${#unknown[@]} -gt 0 ]]; then
        warn "以下包不在官方仓库，需要从 AUR 手动安装：${unknown[*]}"
    fi
    if [[ ${#install_list[@]} -gt 0 ]]; then
        sudo pacman -S --needed --noconfirm "${install_list[@]}"
    else
        log "官方仓库依赖已齐"
    fi
fi

# 工具链不放进 PKGS：Arch 的 `rustup` 与 `rust` 包互斥，已经装了哪个就用哪个。
#
# 用 `--profile minimal` 只装 rustc + cargo + 标准库（约 500 MB），不装 clippy、
# rustfmt 与离线文档（default profile 约 1.2 GB）。本项目没有任何 C 源文件，
# wayland-backend 走纯 Rust 后端，因此不需要额外的系统编译器。
if [[ "$DO_BUILD" -eq 1 ]] && ! command -v cargo >/dev/null; then
    if command -v pacman >/dev/null; then
        log "未找到 cargo，安装 rustup"
        sudo pacman -S --needed --noconfirm rustup
        rustup toolchain install stable --profile minimal
        rustup default stable
    else
        die "缺少 cargo；先装 rustup：https://rustup.rs"
    fi
fi

if [[ "$DO_BUILD" -eq 1 ]]; then
    command -v cargo >/dev/null || die "缺少 cargo，无法构建"
fi

# ── 3. 构建 ────────────────────────────────────────────────────────────────

if [[ "$DO_BUILD" -eq 1 ]]; then
    log "构建 workspace（release）"
    cargo build --release --workspace --manifest-path "$ROOT/Cargo.toml"
fi

for name in "${BINARIES[@]}"; do
    [[ -f "$ROOT/target/release/$name" ]] || die "缺少产物 target/release/$name，先执行不带 --no-build 的安装"
done

# ── 4. 安装二进制 ──────────────────────────────────────────────────────────

log "安装二进制到 $BIN_DIR"
mkdir -p "$BIN_DIR"
for name in "${BINARIES[@]}"; do
    install -m 755 "$ROOT/target/release/$name" "$BIN_DIR/$name"
done

case ":$PATH:" in
    *":$BIN_DIR:"*) ;;
    *) warn "$BIN_DIR 不在 PATH 里；把 export PATH=\"\$HOME/.local/bin:\$PATH\" 写进 shell 配置" ;;
esac

# ── 5. 配置 ────────────────────────────────────────────────────────────────

# `yl init` 只在文件不存在时写默认配置，已存在则保留用户改动并重渲染派生文件。
log "初始化配置"
"$BIN_DIR/yl" init

# niri 主配置末尾引入托管片段。用绝对路径，避免相对路径解析基准不一致。
mkdir -p "$(dirname "$NIRI_CONFIG")"
include_line="include \"$YL_DIR/generated/niri.kdl\""
if [[ ! -f "$NIRI_CONFIG" ]]; then
    log "生成 $NIRI_CONFIG"
    {
        printf '// 由 yl-niri 的 install.sh 创建；托管段落见下面的 include。\n'
        printf '%s\n' "$include_line"
    } >"$NIRI_CONFIG"
elif ! grep -qF "$include_line" "$NIRI_CONFIG"; then
    backup="$YL_DIR/backup-$(date +%Y%m%d-%H%M%S)"
    mkdir -p "$backup"
    cp "$NIRI_CONFIG" "$backup/config.kdl"
    log "备份原配置到 $backup/config.kdl"
    printf '\n// 由 yl-niri 的 install.sh 追加\n%s\n' "$include_line" >>"$NIRI_CONFIG"
else
    log "niri 配置已引入托管片段"
fi

# ── 6. 自检 ────────────────────────────────────────────────────────────────

log "自检"
# doctor 的退出码只反映检查项，安装流程不因它中断。
"$BIN_DIR/yl" doctor || true

# yl brightness 直接写 sysfs，没有权限时给出现成的 udev 规则。
backlight=""
for entry in /sys/class/backlight/*/brightness; do
    if [[ -e "$entry" ]]; then
        backlight="$entry"
        break
    fi
done
if [[ -n "$backlight" ]] && [[ ! -w "$backlight" ]]; then
    warn "背光需要写权限（yl brightness 会失败）。执行下面这条后重新登录："
    warn "  echo 'SUBSYSTEM=\"backlight\", ACTION=\"change\", RUN+=\"/bin/chgrp video /sys/class/backlight/%k/brightness\", RUN+=\"/bin/chmod g+w /sys/class/backlight/%k/brightness\"' | sudo tee /etc/udev/rules.d/99-yl-backlight.rules"
fi

cat <<EOF

安装完成。下一步：
  1. 注销当前会话，在显示管理器里选择 niri（或直接 tty 执行 niri-session）
  2. 进入桌面后 yld / yl-bar / yl-notify 会由 niri 的 spawn-at-startup 拉起
  3. 改配置：编辑 $YL_DIR/config.toml，然后执行 yl render --reload
EOF