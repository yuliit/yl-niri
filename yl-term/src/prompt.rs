//! 提示符：`用户名@主机名` + 一行带层级分隔的彩色路径。
//!
//! 终端本身不产生提示符——提示符是 shell 打印的字节，终端只负责画像素。
//! 所以这里走「终端生成 rc 脚本、启动 shell 时注入」的路子：用户不需要装
//! 任何东西，也不需要改自己的 `.bashrc`，脚本会先 source 用户的 `.bashrc`
//! 再覆盖 `PS1`，行为与手写配置完全一致。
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
          *) return 1 ;;
        esac
        return 0
      fi
      [[ $d == / ]] && return 1
      d=${d%/*}
      [[ -z $d ]] && d=/
    done
    return 1
  }

  # 每层目录之间用 › 隔开；太长时从中间开始缩写，保证一行放得下。
  _yl_prompt() {
    local st=$?
    local home=$HOME path=$PWD shown root rest
    local -a parts disp
    local n i k len budget=40
    local o='\[' c='\]'
    local dim='\e[38;5;247m' sep='\e[38;5;242m' cur='\e[1;38;5;45m'
    local gitc='\e[38;5;141m' okc='\e[38;5;42m' badc='\e[38;5;203m'
    local out='' br='' mark who wc head

    [[ -n $YL_PROMPT_WIDTH ]] && budget=$YL_PROMPT_WIDTH

    # 开头照 bash 原生 PS1 的 `\u@\h` 显示「用户名@主机名」：用户看惯了这一
    # 行，少了它就分不清当前是哪个账号、哪台机器。用户名与主机名都取 bash
    # 自带的变量，依旧零 fork；主机名去掉 `.domain` 后缀，免得白占宽度。
    who=${USER:-$LOGNAME}
    if [[ -n $who && -n $HOSTNAME ]]; then
      who="${who}@${HOSTNAME%%.*}"
    fi
    wc=$dim
    (( EUID == 0 )) && wc=$badc
    # 用户名占掉的宽度从路径预算里扣掉，整行才仍然一屏放得下。
    if [[ -n $who ]]; then
      budget=$(( budget - ${#who} - 1 ))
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
      len=0
      for (( i=0; i<n; i++ )); do
        len=$(( len + ${#disp[i]} ))
        (( i > 0 )) && len=$(( len + 3 ))
      done
      (( len <= budget )) && break
    done

    for (( i=0; i<n; i++ )); do
      (( i > 0 )) && out+="${o}${sep}${c} › "
      if (( i == n - 1 )); then
        out+="${o}${cur}${c}${disp[i]}"
      else
        out+="${o}${dim}${c}${disp[i]}"
      fi
    done

    if _yl_branch; then
      br="${o}${sep}${c} │ ${o}${gitc}${c}${REPLY}"
    fi

    mark="${o}${okc}${c}"
    (( st != 0 )) && mark="${o}${badc}${c}"
    head=''
    [[ -n $who ]] && head="${o}${wc}${c}${who} "
    PS1="${head}${out}${br} ${mark}❯ ${o}\e[0m${c}"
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
