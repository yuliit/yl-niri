//! 提示符：powerlevel10k 风格的两行色块链。
//!
//! 终端本身不产生提示符——提示符是 shell 打印的字节，终端只负责画像素。
//! 所以这里走「终端生成 rc 脚本、启动 shell 时注入」的路子：用户不需要装
//! 任何东西，也不需要改自己的 `.bashrc`，脚本会先 source 用户的 `.bashrc`
//! 再覆盖 `PS1`，行为与手写配置完全一致。
//!
//! 观感照 powerlevel10k 的 slanted（斜切）样式：第一行是首尾相接的彩色
//! 背景块，每个块都是「左右两条 `/` 斜边」的平行四边形；第二行是状态色的
//! `❯`，上一条命令失败时第一行尾部还会多出一块粉红的退出码块。
//!
//! 斜边由三张字形拼出来，取法与 p10k 的 wizard 一致：行首是 U+E0BA（填
//! 右下），块间与行尾是 U+E0BC（填左上），两者沿同一条 `/` 斜线互为补集。
//! 单看每张字形只是半格三角形，前景色取上一段背景色、背景色取下一段背景
//! 色，相邻两格拼起来才成为「上一块斜着切进下一块」。同一块内部的子项
//! （比如路径的各个层级）不切色，用 U+2571 细斜线分开，p10k 也是如此。
//!
//! 分隔符不取字体字形，而是由终端按单元格几何现画（见 `paint.rs` 的
//! `draw_powerline`）。字体里的这几张字形是按字体自己的行高设计的，落到
//! 本终端的小单元格上会上下戳出色块、左右压到邻居的字；现画则无论什么
//! 字体、什么字号，斜线都正好铺满一格，块与块严丝合缝。所以不装 Nerd
//! Font 也能得到干净的斜边。
//!
//! 性能上刻意只用 bash 内建：拆路径靠参数展开，缩写靠循环，git 分支直接
//! `read` 读 `.git/HEAD`，全程零 `fork`/`exec`。Oh My Posh 每个提示符要起
//! 若干子进程，这里一次都不起，开销在微秒级。

use std::path::PathBuf;

/// 关掉花哨提示符的环境变量；设成 `0` 即退回 shell 原生提示符。
pub const OPT_OUT: &str = "YL_TERM_PROMPT";

/// 生成的 bash 脚本。每次启动都会按这份模板覆盖磁盘上的副本。
pub const RC: &str = r#"# yl-term 自动生成：每次启动都会按内置模板覆盖，请勿手改。
# 关掉花哨提示符：启动终端前 export YL_TERM_PROMPT=0
# 路径宽度预算：export YL_PROMPT_WIDTH=40
if [[ $- == *i* ]]; then
  if [[ -f $HOME/.bashrc ]]; then
    . "$HOME/.bashrc"
  fi

  # 从当前目录往上找 .git/HEAD，直接读文件取分支名，不起子进程。
  _yl_branch() {
    local d=$PWD head i=0
    while (( i++ < 40 )); do
      if [[ -f $d/.git/HEAD ]]; then
        IFS= read -r head < "$d/.git/HEAD" || return 1
        case $head in
          'ref: refs/heads/'*) REPLY=${head#ref: refs/heads/} ;;
          *) REPLY=${head:0:7} ;;
        esac
        return 0
      fi
      [[ $d == / ]] && return 1
      d=${d%/*}
      [[ -z $d ]] && d=/
    done
    return 1
  }

  # 一段色块：$1 背景色号、$2 前景色号、$3 文本、$4 是否加粗。
  # 只往数组里记参数，真正拼成转义序列在最后统一做，省得每段重复写一遍。
  _yl_seg() {
    _yl_bg+=("$1")
    _yl_fg+=("$2")
    _yl_tx+=("$3")
    _yl_bd+=("${4:-0}")
  }

  # 两行提示符：第一行是首尾相接的色块链，第二行是状态色的 ❯。
  #
  # 色块之间用 powerline 斜分隔符衔接：分隔符的前景色取上一段的背景色、
  # 背景色取下一段的背景色，画出来就是「上一块斜着切进下一块」的斜切边界。
  # 整条链只用真彩色背景加一个字形，不依赖插件。
  #
  # 所有转义序列都夹在 \[ \] 里，bash 才知道它们不占列宽，行编辑的光标
  # 与换行才不会错位；文本本身才落在可打印区域。
  _yl_prompt() {
    local st=$?
    local home=$HOME path=$PWD shown root rest
    local -a parts disp
    local -a _yl_bg=() _yl_fg=() _yl_tx=() _yl_bd=()
    local n i k len budget=40
    local o='\[' c='\]'
    local reset="${o}\e[0m${c}"
    # 三个字形都用 $'\uXXXX' 现展开，免得源文件里夹着私用区字符。
    #   tail = U+E0BA 填右下，只出现在行首，让第一个色块从 `/` 斜边起头；
    #   sep  = U+E0BC 填左上，用在块间与行尾，与 tail 互为补集；
    #   bar  = U+2571 细斜线，同一块里的子项用它分隔，不切色。
    local tail=$'\ue0ba' sep=$'\ue0bc' bar=$'\u2571'
    # 配色取 Catppuccin Mocha：柔和的紫做路径、青做分支、粉红只留给失败，
    # 身份块用低饱和的灰紫。全部走真彩色（`48;2;`/`38;2;`），色值精确可控，
    # 不用 256 色近似，也就不会出现「蓝绿红」那种饱和原色。
    local c_ctx_bg='69;71;90'    c_ctx_fg='205;214;244'  # surface1 / text
    local c_root_bg='235;160;172' c_root_fg='30;30;46'   # maroon / base
    local c_dir_bg='203;166;247' c_dir_fg='30;30;46'     # mauve / base
    local c_dim_fg='88;91;112'                           # surface2，缩写段
    local c_vcs_bg='148;226;213' c_vcs_fg='30;30;46'     # teal / base
    local c_err_bg='243;139;168' c_err_fg='30;30;46'     # red / base
    # 块内换前景色：正文是深底字，缩写段淡一档，锚点段（首尾两级）最深加粗。
    local fdir="${o}\e[38;2;${c_dir_fg}m${c}"
    local fdim="${o}\e[38;2;${c_dim_fg}m${c}"
    local fanc="${o}\e[38;2;${c_dir_fg}m${c}"
    local bon="${o}\e[1m${c}" boff="${o}\e[22m${c}"
    local out='' who ubg pc dtx
    local icon=$'\ue0a0'

    [[ -n $YL_PROMPT_WIDTH ]] && budget=$YL_PROMPT_WIDTH

    # 开头照 bash 原生 PS1 的 `\u@\h` 显示「用户名@主机名」：用户看惯了这一
    # 行，少了它就分不清当前是哪个账号、哪台机器。用户名与主机名都取 bash
    # 自带的变量，依旧零 fork；主机名去掉 `.domain` 后缀，免得白占宽度。
    who=${USER:-$LOGNAME}
    if [[ -n $who && -n $HOSTNAME ]]; then
      who="${who}@${HOSTNAME%%.*}"
    fi
    ubg=$c_ctx_bg
    local ufg=$c_ctx_fg
    (( EUID == 0 )) && { ubg=$c_root_bg; ufg=$c_root_fg; }
    # 用户名占掉的宽度从路径预算里扣掉，整行才仍然一屏放得下。
    if [[ -n $who ]]; then
      budget=$(( budget - ${#who} - 3 ))
      (( budget < 12 )) && budget=12
    fi

    if [[ $path == "$home" ]]; then
      shown='~'
    elif [[ $path == "$home/"* ]]; then
      shown="~${path:${#home}}"
    else
      shown=$path
    fi

    parts=()
    if [[ $shown == / ]]; then
      parts=(/)
    else
      root='' rest=$shown
      if [[ $rest == /* ]]; then
        root=/
        rest=${rest#/}
      fi
      while [[ -n $rest ]]; do
        if [[ $rest == */* ]]; then
          parts+=("${rest%%/*}")
          rest=${rest#*/}
        else
          parts+=("$rest")
          rest=''
        fi
      done
      if [[ -n $root && ${#parts[@]} -gt 0 ]]; then
        parts[0]="/${parts[0]}"
      fi
    fi
    (( ${#parts[@]} == 0 )) && parts=(/)

    # 太长时从中间开始缩写，保留开头与结尾。宽度按实际占格算：各层级文字，
    # 加上层级之间的细斜线，再加上色块两侧各一个空格；分隔符那一格在色块
    # 外面，不进预算。
    n=${#parts[@]}
    local max_k=$(( n - 3 ))
    (( max_k < 0 )) && max_k=0
    for (( k=0; k<=max_k; k++ )); do
      disp=()
      for (( i=0; i<n; i++ )); do
        if (( i > 0 && i <= k )); then
          disp+=("${parts[i]:0:1}")
        else
          disp+=("${parts[i]}")
        fi
      done
      len=$(( n - 1 + 2 ))
      for (( i=0; i<n; i++ )); do
        len=$(( len + ${#disp[i]} ))
      done
      (( len <= budget )) && break
    done

    if [[ -n $who ]]; then
      _yl_seg "$ubg" "$ufg" "$who" 0
    fi
    # 整条路径是同一个色块，层级之间用细斜线隔开——p10k 的路径段就是这么
    # 排的。首尾两级是 anchor（p10k 里 anchor 不缩写、加粗），中间的缩写段
    # 用更淡的前景。切成一格一色反而看不出「这是一整条路径」。
    dtx=''
    for (( i=0; i<n; i++ )); do
      (( i > 0 )) && dtx+="${fdim}${bar}"
      if (( i == 0 || i == n - 1 )); then
        dtx+="${fanc}${bon}${disp[i]}${boff}${fdir}"
      else
        dtx+="${fdim}${disp[i]}"
      fi
    done
    _yl_seg "$c_dir_bg" "$c_dir_fg" "$dtx" 0
    if _yl_branch; then
      _yl_seg "$c_vcs_bg" "$c_vcs_fg" "${icon} ${REPLY}" 0
    fi
    # 只有失败时才出现：p10k 成功时不画多余的块，失败时红底带退出码。
    (( st != 0 )) && _yl_seg "$c_err_bg" "$c_err_fg" "✘ ${st}" 1

    local m=${#_yl_tx[@]}
    # 行首的 tail 只留前景色、背景用终端默认，色块从这一格斜着起头；之后每
    # 块先画一格分隔符（前景上一块底色、背景本块底色），再铺本块内容。
    out="${o}\e[38;2;${_yl_bg[0]}m\e[49m${c}${tail}"
    for (( i=0; i<m; i++ )); do
      if (( i > 0 )); then
        out+="${o}\e[38;2;${_yl_bg[i-1]}m\e[48;2;${_yl_bg[i]}m${c}${sep}"
      fi
      # 每块开头先取消加粗，免得上一块的加粗漏到下一块。
      out+="${o}\e[22m\e[48;2;${_yl_bg[i]}m\e[38;2;${_yl_fg[i]}m${c}"
      (( _yl_bd[i] )) && out+="${o}\e[1m${c}"
      out+=" ${_yl_tx[i]} "
    done
    # 收尾与行首对称：前景是本块底色、背景回终端默认，斜边同样是一条 `/`。
    out+="${o}\e[38;2;${_yl_bg[m-1]}m\e[49m${c}${sep}${reset}"

    pc='\e[38;2;148;226;213m'
    (( st != 0 )) && pc='\e[38;2;243;139;168m'
    PS1="${out}\n${o}${pc}${c}❯ ${reset}"
  }

  # 保留 /etc/bash.bashrc 等已经注册的 PROMPT_COMMAND（标题上报），并让
  # 我们的钩子排在最前面，这样拿到的才是上一条命令真实的退出码。
  case ${PROMPT_COMMAND@a} in
    *a*) PROMPT_COMMAND=('_yl_prompt' "${PROMPT_COMMAND[@]}") ;;
    *) PROMPT_COMMAND="_yl_prompt${PROMPT_COMMAND:+;$PROMPT_COMMAND}" ;;
  esac
fi
"#;

/// 生成的脚本落盘位置：`$XDG_CONFIG_HOME/yl-niri/shell/bashrc`。
pub fn rc_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .map(|home| PathBuf::from(home).join(".config"))
        })?;
    Some(base.join("yl-niri").join("shell").join("bashrc"))
}

/// 是否启用：默认开，`YL_TERM_PROMPT=0` 关。
pub fn enabled() -> bool {
    std::env::var(OPT_OUT)
        .map(|value| value != "0")
        .unwrap_or(true)
}

/// 只有「bash + 没有任何参数」才注入，带参数的调用（`-c`、`-l` 等）一律
/// 不碰，避免抢走用户显式指定的行为。
fn wants(program: &str, args: &[String]) -> bool {
    if !args.is_empty() {
        return false;
    }
    let name = program.rsplit('/').next().unwrap_or(program);
    name == "bash"
}

/// 把脚本写到磁盘（内容没变就不动），返回落盘路径。
pub fn ensure_rc() -> Option<PathBuf> {
    let path = rc_path()?;
    if std::fs::read_to_string(&path).is_ok_and(|text| text == RC) {
        return Some(path);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).ok()?;
    }
    std::fs::write(&path, RC).ok()?;
    Some(path)
}

/// 给启动命令补上 `--rcfile`。
pub fn decorate(program: &str, args: Vec<String>) -> (String, Vec<String>) {
    let keep = (program.to_string(), args);
    if !enabled() || !wants(&keep.0, &keep.1) {
        return keep;
    }
    let Some(rc) = ensure_rc() else {
        return keep;
    };
    (
        keep.0,
        vec![String::from("--rcfile"), rc.display().to_string()],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_bash_gets_the_rcfile() {
        assert!(wants("/usr/bin/bash", &[]));
        assert!(wants("bash", &[]));
    }

    #[test]
    fn other_shells_and_explicit_arguments_are_left_alone() {
        assert!(!wants("/usr/bin/zsh", &[]));
        assert!(!wants("/usr/bin/fish", &[]));
        assert!(!wants(
            "/bin/bash",
            &[String::from("-c"), String::from("ls")]
        ));
        assert!(!wants("/bin/bash", &[String::from("-l")]));
    }

    #[test]
    fn script_hooks_the_prompt_without_forks() {
        assert!(RC.contains("_yl_prompt"));
        assert!(RC.contains("PROMPT_COMMAND"));
        assert!(!RC.contains("$(git"), "提示符里不能起子进程");
        assert!(!RC.contains("`git"));
    }

    #[test]
    fn script_draws_powerline_segments() {
        assert!(
            RC.contains("$'\\ue0bc'"),
            "块间与行尾要用 `/` 方向的左斜分隔符"
        );
        assert!(RC.contains("$'\\ue0ba'"), "行首要用与之互补的右斜分隔符");
        assert!(
            RC.contains("$'\\u2571'"),
            "同一块里的路径层级要用细斜线隔开"
        );
        assert!(RC.contains("48;2;"), "色块背景要用真彩色");
        assert!(!RC.contains("48;5;"), "不再用 256 色近似，避免饱和原色");
        assert!(RC.contains("✘"), "失败时要标出退出码");
        assert!(RC.contains("❯"), "第二行要有提示符字符");
        assert!(RC.contains("\\n"), "提示符要分成两行");
    }

    #[test]
    fn script_shows_user_and_host_like_bash_ps1() {
        assert!(RC.contains("${USER:-$LOGNAME}"), "提示符要带用户名");
        assert!(RC.contains("${HOSTNAME%%.*}"), "主机名要显示且去掉域名后缀");
        assert!(RC.contains("EUID == 0"), "root 要能看出来");
    }

    #[test]
    fn script_keeps_the_users_own_bashrc() {
        assert!(RC.contains(". \"$HOME/.bashrc\""));
    }

    #[test]
    fn decorate_leaves_non_bash_untouched() {
        let (program, args) = decorate("/usr/bin/zsh", Vec::new());
        assert_eq!(program, "/usr/bin/zsh");
        assert!(args.is_empty());
    }
}
