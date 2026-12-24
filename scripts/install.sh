#!/usr/bin/env bash
# yl-niri-shell 一键安装（Arch Linux）。
#
# 用法：
#   ./scripts/install.sh              # 装依赖 + 构建 + 装二进制 + 初始化配置
#   ./scripts/install.sh --no-deps    # 跳过 pacman（依赖已齐时）
#   ./scripts/install.sh --no-build   # 跳过 cargo build（复用已有产物）
#   ./scripts/install.sh --takeover-niri-config  # 备份后让 yl-niri-shell 接管 niri 配置
#
# 幂等：重复执行只更新二进制与派生配置，不会覆盖用户改过的 config.toml。

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_DIR="${YL_BIN_DIR:-$HOME/.local/bin}"
CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}"
YL_DIR="$CONFIG_HOME/yl-niri-shell"
NIRI_CONFIG="$CONFIG_HOME/niri/config.kdl"
BINARIES=(yl yld yl-bar yl-dock yl-notify yl-panel yl-term yl-lock yl-files yl-settings yl-monitor yl-note yl-pic yl-music yl-video yl-record)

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
TAKEOVER=0
for arg in "$@"; do
    case "$arg" in
        --no-deps) DO_DEPS=0 ;;
        --no-build) DO_BUILD=0 ;;
        --takeover-niri-config) TAKEOVER=1 ;;
        -h | --help)
            sed -n '2,10p' "${BASH_SOURCE[0]}" | sed 's/^# *//'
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

# niri 的键位与开机自启都用 `sh -lc` 拉起二进制。Arch 上 /bin/sh 指向 bash，
# 以 sh 身份运行的登录 shell 读的是 ~/.profile，不是 ~/.bash_profile——写错文件
# 会让键位静默失效（niri 不报错，按下去毫无反应）。
case ":$PATH:" in
    *":$BIN_DIR:"*) ;;
    *)
        if ! sh -lc "command -v yl" >/dev/null 2>&1; then
            warn "$BIN_DIR 不在登录 shell 的 PATH 里，键位会静默失效；把下面这行写进 ~/.profile"
            warn "  export PATH=\"\$HOME/.local/bin:\$PATH\""
        fi
        ;;
esac

# ── 5. 配置 ────────────────────────────────────────────────────────────────

# `yl init` 只在文件不存在时写默认配置，已存在则保留用户改动并重渲染派生文件。
log "初始化配置"
"$BIN_DIR/yl" init

# niri 主配置末尾引入托管片段。用绝对路径，避免相对路径解析基准不一致。
#
# 不能盲追加：niri 把「同一键位定义两次」当作硬错误，整份配置会加载失败并回落到
# 内置默认配置（也就是 niri 自带的 fuzzel / waybar 那套键位），托管片段等于完全
# 没生效。所以先在临时副本上跑一遍 `niri validate`，通过了才落盘。
mkdir -p "$(dirname "$NIRI_CONFIG")"
include_line="include \"$YL_DIR/generated/niri.kdl\""

# 仓库改名前配置放在 `yl-niri` 下，老用户的 niri 主配置里 include 还指着旧目录。
# niri 遇到 include 指向不存在的文件会整份配置加载失败（等于回落到内置默认键位），
# 所以先把旧路径就地换成新的，后面的 validate 才是在真实可用的配置上做的。
LEGACY_INCLUDE="include \"$CONFIG_HOME/yl-niri/generated/niri.kdl\""
if [[ -f "$NIRI_CONFIG" ]] && grep -qF "$LEGACY_INCLUDE" "$NIRI_CONFIG"; then
    log "把 niri 配置里的旧 include 换成 $YL_DIR"
    tmp="$(mktemp)"
    sed "s|$LEGACY_INCLUDE|$include_line|g" "$NIRI_CONFIG" >"$tmp"
    cat "$tmp" >"$NIRI_CONFIG"
    rm -f "$tmp"
fi

# 原配置单独校验：失败说明它本身就有问题（常见于手工编辑留下的重复键位）。
niri_config_invalid() {
    local config="$1" out
    if out="$(niri validate -c "$config" 2>&1)"; then
        return 1
    fi
    NIRI_ERR="$out"
    return 0
}

# 加上 include 后再校验：失败说明托管片段与现有键位冲突。
niri_include_rejected() {
    local config="$1" tmp out
    tmp="$(mktemp --suffix=.kdl)"
    cp "$config" "$tmp"
    printf '\n%s\n' "$include_line" >>"$tmp"
    if out="$(niri validate -c "$tmp" 2>&1)"; then
        rm -f "$tmp"
        return 1
    fi
    NIRI_ERR="$out"
    rm -f "$tmp"
    return 0
}

backup_niri_config() {
    local backup="$YL_DIR/backup-$(date +%Y%m%d-%H%M%S)"
    mkdir -p "$backup"
    cp "$NIRI_CONFIG" "$backup/config.kdl"
    log "备份原配置到 $backup/config.kdl"
}

write_minimal_niri_config() {
    {
        printf '// 由 yl-niri-shell 的 install.sh 创建；托管段落见下面的 include。\n'
        printf '%s\n' "$include_line"
    } >"$NIRI_CONFIG"
}

append_include() {
    printf '\n// 由 yl-niri-shell 的 install.sh 追加\n%s\n' "$include_line" >>"$NIRI_CONFIG"
}

report_niri_error() {
    printf '%s\n' "$NIRI_ERR" | sed 's/^/    /' | sed -n '1,14p'
}

if [[ ! -f "$NIRI_CONFIG" ]]; then
    log "生成 $NIRI_CONFIG"
    write_minimal_niri_config
elif grep -qF "$include_line" "$NIRI_CONFIG"; then
    log "niri 配置已引入托管片段"
elif [[ "$TAKEOVER" -eq 1 ]]; then
    backup_niri_config
    log "接管 $NIRI_CONFIG（原配置已备份）"
    write_minimal_niri_config
    # 原配置的 binds 段随备份一起移除了，重渲染让片段补上完整桌面键位。
    "$BIN_DIR/yl" render
    if command -v niri >/dev/null && ! niri validate -c "$NIRI_CONFIG" >/dev/null 2>&1; then
        warn "接管后的配置未通过 niri validate，请检查 $YL_DIR/generated/niri.kdl"
    fi
elif ! command -v niri >/dev/null; then
    backup_niri_config
    warn "未找到 niri，无法校验键位冲突，直接追加托管片段"
    append_include
elif niri_config_invalid "$NIRI_CONFIG"; then
    warn "现有 niri 配置本身无法通过校验，niri 会忽略它并回落到内置默认配置："
    report_niri_error
    warn "修好上面的问题后重跑，或让 yl-niri-shell 接管（会先备份原配置）："
    warn "  $0 --takeover-niri-config"
elif niri_include_rejected "$NIRI_CONFIG"; then
    warn "托管片段与现有配置的键位冲突，niri 会拒绝整份配置，因此没有改动它："
    report_niri_error
    warn "yl 的键位默认挂在 Mod+Alt 下，也可以改 $YL_DIR/config.toml 的 [keys] 避开冲突；"
    warn "删掉冲突键位后重跑，或让 yl-niri-shell 接管（会先备份原配置）："
    warn "  $0 --takeover-niri-config"
else
    backup_niri_config
    append_include
    log "已追加托管片段到 $NIRI_CONFIG"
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
  4. 键位默认挂在 Mod+Alt 下（Mod+Alt+D 启动器、Mod+Alt+V 剪贴板、Mod+Alt+Q 快捷设置、
     Mod+Alt+C 日历），可在 config.toml 的 [keys] 里改成任意组合
EOF