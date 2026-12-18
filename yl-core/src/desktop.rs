//! `.desktop` 条目解析与目录扫描。
//!
//! 启动器（`yl-panel`）与设置窗口（`yl-settings`）都要列出已安装应用，因此
//! 解析与扫描放在这里共用一份实现，避免两处对 `Exec` 占位符的处理渐渐分叉。
//!
//! 只支持应用管理真正需要的字段，不追求完整的 Desktop Entry 规范：
//! `[Desktop Entry]` 段、`Name`、`Comment`、`Exec`、`Icon`、`Terminal`、
//! `NoDisplay`、`Hidden`、`Categories`、`Keywords`。本地化键（`Name[zh_CN]`）
//! 只取无语言标记的那一份，避免为了 `LANG` 匹配再引入一层逻辑。

use std::path::{Path, PathBuf};

/// 一个可启动的应用。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppEntry {
    pub name: String,
    pub comment: String,
    pub exec: String,
    pub icon: String,
    pub terminal: bool,
    pub keywords: Vec<String>,
    /// 来源文件，用于去重时判断优先级。
    pub source: PathBuf,
}

impl AppEntry {
    /// 参与模糊匹配的全部文本。
    pub fn haystack(&self) -> String {
        let mut out = self.name.clone();
        if !self.comment.is_empty() {
            out.push(' ');
            out.push_str(&self.comment);
        }
        for keyword in &self.keywords {
            out.push(' ');
            out.push_str(keyword);
        }
        out
    }

    /// 去掉 `%f` / `%U` 之类占位符后的命令行参数。
    pub fn command(&self) -> Vec<String> {
        exec_fields(&self.exec)
    }

    /// 条目是否位于用户数据目录。
    ///
    /// 只有这类条目能靠删文件卸载；系统目录里的条目由发行版包管理器维护，
    /// 删掉文件只会让菜单少一项而程序还装着。
    pub fn removable(&self) -> bool {
        self.source
            .starts_with(crate::paths::data_home().join("applications"))
    }
}

/// 解析一份 `.desktop` 内容；缺少 `Name` 或 `Exec` 时返回 `None`。
pub fn parse(text: &str, source: &Path) -> Option<AppEntry> {
    let mut in_entry = false;
    let mut name = String::new();
    let mut comment = String::new();
    let mut exec = String::new();
    let mut icon = String::new();
    let mut terminal = false;
    let mut skip = false;
    let mut keywords: Vec<String> = Vec::new();

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = unescape(value.trim());
        // 带语言标记的键跳过，只用无标记的那一份
        if key.contains('[') {
            continue;
        }
        match key {
            "Name" => name = value,
            "Comment" => comment = value,
            "Exec" => exec = value,
            "Icon" => icon = value,
            "Keywords" => {
                keywords = value
                    .split(';')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .map(str::to_string)
                    .collect()
            }
            "Terminal" => terminal = value.eq_ignore_ascii_case("true"),
            "NoDisplay" | "Hidden" => skip = value.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }

    if skip || name.is_empty() || exec.is_empty() {
        return None;
    }
    Some(AppEntry {
        name,
        comment,
        exec,
        icon,
        terminal,
        keywords,
        source: source.to_path_buf(),
    })
}

/// 把 `Exec` 拆成参数表，并丢弃占位符（`%f`、`%U`、`%%` 等）。
pub fn exec_fields(exec: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut chars = exec.chars().peekable();

    while let Some(ch) = chars.next() {
        match ch {
            '"' => quoted = !quoted,
            '\\' if quoted => {
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            ' ' | '\t' if !quoted => {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() {
        out.push(current);
    }

    out.into_iter()
        .filter(|field| {
            // 单个 %X 占位符整段丢掉；夹在参数里的 %% 还原成 %
            !field.starts_with('%') || field == "%%"
        })
        .map(|field| field.replace("%%", "%"))
        .collect()
}

/// 扫描 `applications` 子目录下的全部条目，按名字排序并去重。
///
/// 传入的目录按优先级排列：先出现的目录里的同名条目胜出。
pub fn scan(dirs: &[PathBuf]) -> Vec<AppEntry> {
    let mut entries: Vec<AppEntry> = Vec::new();
    for dir in dirs {
        let folder = dir.join("applications");
        let Ok(read) = std::fs::read_dir(&folder) else {
            continue;
        };
        for item in read.flatten() {
            let path = item.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("desktop")
            {
                continue;
            }
            let Some(text) = std::fs::read_to_string(&path).ok() else {
                continue;
            };
            let Some(entry) = parse(&text, &path) else {
                continue;
            };
            if entries.iter().any(|seen| seen.name == entry.name) {
                continue;
            }
            entries.push(entry);
        }
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    entries
}

/// 按 XDG 约定扫描本机已安装的应用。
///
/// 用户目录排在系统目录之前，因此同名条目以用户自己安装的为准。
pub fn installed() -> Vec<AppEntry> {
    let mut dirs = vec![crate::paths::data_home()];
    dirs.extend(crate::paths::data_dirs());
    scan(&dirs)
}

/// 展开转义序列：`\\`、`\n`、`\t`、`\s`。
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('s') => out.push(' '),
            Some('\\') => out.push('\\'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> &'static str {
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=文件管理器\n\
         Name[zh_CN]=文件\n\
         Comment=浏览本地文件\n\
         Exec=nautilus --new-window %U\n\
         Icon=system-file-manager\n\
         Terminal=false\n\
         Keywords=files;browser;\n"
    }

    #[test]
    fn parses_core_fields() {
        let entry =
            parse(sample(), Path::new("/tmp/a.desktop")).expect("可解析");
        assert_eq!(entry.name, "文件管理器");
        assert_eq!(entry.comment, "浏览本地文件");
        assert!(!entry.terminal);
        assert_eq!(entry.keywords, vec!["files", "browser"]);
    }

    #[test]
    fn localized_keys_are_ignored() {
        let entry =
            parse(sample(), Path::new("/tmp/a.desktop")).expect("可解析");
        assert_eq!(entry.name, "文件管理器");
    }

    #[test]
    fn hidden_and_displayskip_are_dropped() {
        let text = "[Desktop Entry]\nName=隐藏\nExec=foo\nNoDisplay=true\n";
        assert!(parse(text, Path::new("/tmp/b.desktop")).is_none());
        let text = "[Desktop Entry]\nName=隐藏\nExec=foo\nHidden=true\n";
        assert!(parse(text, Path::new("/tmp/c.desktop")).is_none());
    }

    #[test]
    fn missing_exec_is_dropped() {
        let text = "[Desktop Entry]\nName=无命令\n";
        assert!(parse(text, Path::new("/tmp/d.desktop")).is_none());
    }

    #[test]
    fn exec_placeholders_are_stripped() {
        assert_eq!(
            exec_fields("nautilus --new-window %U"),
            vec!["nautilus", "--new-window"]
        );
        assert_eq!(exec_fields("foo %% bar"), vec!["foo", "%", "bar"]);
        assert_eq!(exec_fields("\"a b\" c"), vec!["a b", "c"]);
        assert!(exec_fields("%f").is_empty());
    }

    #[test]
    fn command_matches_exec() {
        let entry =
            parse(sample(), Path::new("/tmp/a.desktop")).expect("可解析");
        assert_eq!(entry.command(), vec!["nautilus", "--new-window"]);
    }

    #[test]
    fn haystack_includes_comment_and_keywords() {
        let entry =
            parse(sample(), Path::new("/tmp/a.desktop")).expect("可解析");
        let hay = entry.haystack();
        assert!(hay.contains("浏览本地文件"));
        assert!(hay.contains("browser"));
    }

    #[test]
    fn escapes_are_expanded() {
        assert_eq!(unescape("a\\\\b"), "a\\b");
        assert_eq!(unescape("a\\nb"), "a\nb");
        assert_eq!(unescape("a\\sb"), "a b");
    }

    #[test]
    fn removable_only_for_user_entries() {
        let user = crate::paths::data_home().join("applications/a.desktop");
        let mut entry = parse(sample(), &user).expect("可解析");
        assert!(entry.removable());
        entry.source =
            Path::new("/usr/share/applications/b.desktop").to_path_buf();
        assert!(!entry.removable());
    }
}
