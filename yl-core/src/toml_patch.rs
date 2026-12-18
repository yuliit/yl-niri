//! 在保留注释与段落顺序的前提下改写 `config.toml` 的单个键。
//!
//! 为什么不用 `toml_edit`：本项目坚持零第三方依赖，而这里只需要「改一个标量
//! 键」这一种操作，手写行扫描足够且行为完全可控。真正的难点不是解析 TOML，
//! 而是**不破坏用户手写的内容**——注释、空行、段落顺序、缩进都必须原样保留，
//! 否则 `yl-settings` 每保存一次就会把配置文件重排一遍，用户会立刻失去信任。
//!
//! 适用范围：本项目的 `config.toml` 全部是扁平段落（`[wallpaper]`、`[cursor]`、
//! `[power]`…），没有多行字符串、没有内联表，所以行扫描不会误判。若将来引入
//! 多行字符串，必须先扩展本模块而不是绕过它。

/// 把字符串值写入 `[section]` 的 `key`。
///
/// 段落与键都不存在时自动创建；段落存在但键不存在时插到段落第一行之后，
/// 这样新键仍然留在自己的段落里，不会被追加到文件末尾造成语义漂移。
pub fn set_str(text: &str, section: &str, key: &str, value: &str) -> String {
    set_raw(text, section, key, &quote(value))
}

/// 把布尔值写入 `[section]` 的 `key`。
pub fn set_bool(text: &str, section: &str, key: &str, value: bool) -> String {
    set_raw(text, section, key, if value { "true" } else { "false" })
}

/// 把整数写入 `[section]` 的 `key`。
pub fn set_int(text: &str, section: &str, key: &str, value: i64) -> String {
    set_raw(text, section, key, &value.to_string())
}

/// 把浮点数写入 `[section]` 的 `key`。
///
/// 非有限值（NaN / 无穷）会被拒绝并退回 `0`：TOML 不接受 `nan` 之外的写法，
/// 而写进去会让下次启动直接解析失败。
pub fn set_float(text: &str, section: &str, key: &str, value: f64) -> String {
    let rendered = if value.is_finite() {
        format!("{value}")
    } else {
        "0".to_string()
    };
    set_raw(text, section, key, &rendered)
}

/// 删除 `[section]` 里的 `key`，段落本身保留。
///
/// 返回 `(新文本, 是否真的删掉了)`：调用方据此判断要不要写盘，
/// 避免内容没变却触发一次文件修改时间变化与守护重载。
pub fn remove_key(text: &str, section: &str, key: &str) -> (String, bool) {
    let lines: Vec<&str> = text.lines().collect();
    let Some(header) = find_header(&lines, section) else {
        return (text.to_string(), false);
    };
    let Some(index) = find_key(&lines, header, key) else {
        return (text.to_string(), false);
    };

    let mut out = String::with_capacity(text.len());
    for (i, line) in lines.iter().enumerate() {
        if i == index {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    (out, true)
}

/// 读取 `[section]` 里 `key` 的原始值文本（不含引号、不含注释）。
pub fn get_raw(text: &str, section: &str, key: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let header = find_header(&lines, section)?;
    let index = find_key(&lines, header, key)?;
    let (_, rest) = lines[index].split_once('=')?;
    let value = strip_comment(rest).trim().to_string();
    Some(unquote(&value))
}

/// 在数组表（`[[display.outputs]]`）中按名字定位一个条目，并写入某个键。
///
/// 显示器配置是「一条输出一个表」，不能用标量写回。这里按 `key_field`
/// （通常是 `name`）匹配条目：命中就在该条目内改键，没命中就**在数组表区域
/// 末尾追加一个新条目**，而不是追加到文件末尾——否则新显示器会被写到
/// `[power]` 后面，语义上脱离了 `display` 段。
///
/// 条目不存在时会先写 `key_field` 再写目标键，所以连续调用同一函数即可
/// 逐步补齐一个条目。
pub fn set_in_array_entry(
    text: &str,
    array: &str,
    key_field: &str,
    entry: &str,
    key: &str,
    rendered: &str,
) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let headers = find_array_headers(&lines, array);

    for &header in &headers {
        let end = block_end(&lines, header);
        if raw_in_range(&lines, header + 1, end, key_field).as_deref()
            == Some(entry)
        {
            if let Some(new_lines) =
                assign_in_block(&lines, header + 1, end, key, rendered)
            {
                return join_lines(&new_lines);
            }
            return insert_after(
                &lines,
                header,
                &format!("{key} = {rendered}"),
            );
        }
    }

    let insert_at = headers.last().map(|&header| block_end(&lines, header));
    append_entry(&lines, insert_at, array, key_field, entry, key, rendered)
}

/// 字符串版数组表写入。
pub fn set_str_in_array_entry(
    text: &str,
    array: &str,
    key_field: &str,
    entry: &str,
    key: &str,
    value: &str,
) -> String {
    set_in_array_entry(text, array, key_field, entry, key, &quote(value))
}

/// 布尔版数组表写入。
pub fn set_bool_in_array_entry(
    text: &str,
    array: &str,
    key_field: &str,
    entry: &str,
    key: &str,
    value: bool,
) -> String {
    let rendered = if value { "true" } else { "false" };
    set_in_array_entry(text, array, key_field, entry, key, rendered)
}

/// 整数版数组表写入。
pub fn set_int_in_array_entry(
    text: &str,
    array: &str,
    key_field: &str,
    entry: &str,
    key: &str,
    value: i64,
) -> String {
    set_in_array_entry(text, array, key_field, entry, key, &value.to_string())
}

/// 浮点版数组表写入。
pub fn set_float_in_array_entry(
    text: &str,
    array: &str,
    key_field: &str,
    entry: &str,
    key: &str,
    value: f64,
) -> String {
    let rendered = if value.is_finite() {
        format!("{value}")
    } else {
        "0".to_string()
    };
    set_in_array_entry(text, array, key_field, entry, key, &rendered)
}

/// 找到所有 `[[array]]` 表头行。
fn find_array_headers(lines: &[&str], array: &str) -> Vec<usize> {
    let target = format!("[[{array}]]");
    lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.trim() == target)
        .map(|(index, _)| index)
        .collect()
}

/// 段落（含数组表条目）的结束位置：下一个任意表头，或文件末尾。
fn block_end(lines: &[&str], header: usize) -> usize {
    lines
        .iter()
        .enumerate()
        .skip(header + 1)
        .find(|(_, line)| is_header(line.trim()))
        .map(|(index, _)| index)
        .unwrap_or(lines.len())
}

/// 在 `[start, end)` 范围内读某个键的值（去引号、去注释）。
fn raw_in_range(
    lines: &[&str],
    start: usize,
    end: usize,
    key: &str,
) -> Option<String> {
    for line in lines.iter().take(end).skip(start) {
        let trimmed = line.trim();
        if trimmed.starts_with('#') || trimmed.is_empty() {
            continue;
        }
        if let Some((name, rest)) = trimmed.split_once('=') {
            if name.trim() == key {
                return Some(unquote(strip_comment(rest).trim()));
            }
        }
    }
    None
}

/// 在范围内替换某个键，找不到就返回 `None`。
fn assign_in_block(
    lines: &[&str],
    start: usize,
    end: usize,
    key: &str,
    rendered: &str,
) -> Option<Vec<String>> {
    let index = (start..end).find(|&i| {
        let trimmed = lines[i].trim();
        !trimmed.starts_with('#')
            && trimmed
                .split_once('=')
                .map(|(name, _)| name.trim() == key)
                .unwrap_or(false)
    })?;

    let mut out: Vec<String> =
        lines.iter().map(|line| line.to_string()).collect();
    let indent = leading_whitespace(lines[index]).to_string();
    let mut line = format!("{indent}{key} = {rendered}");
    if let Some(comment) = trailing_comment(lines[index]) {
        line.push(' ');
        line.push_str(comment);
    }
    out[index] = line;
    Some(out)
}

fn insert_after(lines: &[&str], index: usize, new_line: &str) -> String {
    let mut out = String::with_capacity(new_line.len() + 8);
    for (i, line) in lines.iter().enumerate() {
        out.push_str(line);
        out.push('\n');
        if i == index {
            out.push_str(new_line);
            out.push('\n');
        }
    }
    out
}

fn join_lines(lines: &[String]) -> String {
    let mut out = String::new();
    for line in lines {
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// 在数组表区域末尾追加一个新条目。
///
/// `insert_at` 为 `None` 表示文件里还没有这个数组表，此时追加到末尾。
/// 空行处理：插入点前后若已有空行就不再补，避免连续多个空行；紧跟下一个
/// 段落头时补一个空行，保证 `[power]` 之类不会黏在新条目后面。
fn append_entry(
    lines: &[&str],
    insert_at: Option<usize>,
    array: &str,
    key_field: &str,
    entry: &str,
    key: &str,
    rendered: &str,
) -> String {
    let mut block: Vec<String> = vec![format!("[[{array}]]")];
    block.push(format!("{key_field} = {}", quote(entry)));
    if key != key_field {
        block.push(format!("{key} = {rendered}"));
    }

    let mut out = String::with_capacity(rendered.len() + array.len() + 32);
    match insert_at {
        Some(at) => {
            let need_leading_blank = at > 0 && !lines[at - 1].trim().is_empty();
            let need_trailing_blank =
                at < lines.len() && is_header(lines[at].trim());
            for (i, line) in lines.iter().enumerate() {
                if i == at {
                    if need_leading_blank {
                        out.push('\n');
                    }
                    for extra in &block {
                        out.push_str(extra);
                        out.push('\n');
                    }
                    if need_trailing_blank {
                        out.push('\n');
                    }
                }
                out.push_str(line);
                out.push('\n');
            }
            if at >= lines.len() {
                if need_leading_blank {
                    out.push('\n');
                }
                for extra in &block {
                    out.push_str(extra);
                    out.push('\n');
                }
            }
            out
        }
        None => {
            out.push_str(&join_lines(
                &lines
                    .iter()
                    .map(|line| line.to_string())
                    .collect::<Vec<_>>(),
            ));
            if !out.is_empty() {
                out.push('\n');
            }
            for extra in &block {
                out.push_str(extra);
                out.push('\n');
            }
            out
        }
    }
}

/// 通用写入：`rendered` 已经是合法的 TOML 字面量。
fn set_raw(text: &str, section: &str, key: &str, rendered: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let assignment = format!("{key} = {rendered}");

    match find_header(&lines, section) {
        Some(header) => match find_key(&lines, header, key) {
            Some(index) => {
                let mut out = String::with_capacity(text.len() + 8);
                for (i, line) in lines.iter().enumerate() {
                    if i == index {
                        let indent = leading_whitespace(line);
                        out.push_str(indent);
                        out.push_str(&assignment);
                        if let Some(comment) = trailing_comment(line) {
                            out.push(' ');
                            out.push_str(comment);
                        }
                    } else {
                        out.push_str(line);
                    }
                    out.push('\n');
                }
                out
            }
            None => {
                let mut out =
                    String::with_capacity(text.len() + assignment.len() + 8);
                for (i, line) in lines.iter().enumerate() {
                    out.push_str(line);
                    out.push('\n');
                    if i == header {
                        out.push_str(&assignment);
                        out.push('\n');
                    }
                }
                out
            }
        },
        None => {
            let mut out = String::with_capacity(
                text.len() + assignment.len() + section.len() + 8,
            );
            out.push_str(text);
            if !out.ends_with('\n') && !out.is_empty() {
                out.push('\n');
            }
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&format!("[{section}]\n{assignment}\n"));
            out
        }
    }
}

/// 找到 `[section]` 这一行。
///
/// 只认精确匹配：`[wallpaper]` 不能命中 `[wallpaper.extra]`，否则给壁纸写键
/// 会误改到子表里。`[[section]]` 数组表也不算命中，数组元素由专门逻辑处理。
fn find_header(lines: &[&str], section: &str) -> Option<usize> {
    let target = format!("[{section}]");
    lines.iter().position(|line| line.trim() == target)
}

/// 在 `[header, 下一个段落头)` 范围内找 `key = ...` 的行。
fn find_key(lines: &[&str], header: usize, key: &str) -> Option<usize> {
    for (index, line) in lines.iter().enumerate().skip(header + 1) {
        let trimmed = line.trim();
        if is_header(trimmed) {
            return None;
        }
        if trimmed.starts_with('#') || trimmed.is_empty() {
            continue;
        }
        if let Some((name, _)) = trimmed.split_once('=') {
            if name.trim() == key {
                return Some(index);
            }
        }
    }
    None
}

fn is_header(trimmed: &str) -> bool {
    trimmed.starts_with('[') && trimmed.ends_with(']')
}

fn leading_whitespace(line: &str) -> &str {
    let end = line.len() - line.trim_start().len();
    &line[..end]
}

/// 取出值后面的 `# 注释`，保留它以维持用户的排版。
fn trailing_comment(line: &str) -> Option<&str> {
    let (_, rest) = line.split_once('=')?;
    let mut in_string = false;
    let mut escaped = false;
    for (offset, ch) in rest.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_string => escaped = true,
            '"' => in_string = !in_string,
            '#' if !in_string => {
                let comment = rest[offset..].trim();
                if comment.is_empty() {
                    return None;
                }
                return Some(comment);
            }
            _ => {}
        }
    }
    None
}

/// 去掉值后面的注释，用于读回。
fn strip_comment(rest: &str) -> &str {
    let mut in_string = false;
    let mut escaped = false;
    for (offset, ch) in rest.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_string => escaped = true,
            '"' => in_string = !in_string,
            '#' if !in_string => return &rest[..offset],
            _ => {}
        }
    }
    rest
}

/// 给字符串加双引号并转义。
fn quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn unquote(value: &str) -> String {
    let trimmed = value.trim();
    let inner = trimmed
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(trimmed);
    inner
        .replace("\\\\", "\\")
        .replace("\\\"", "\"")
        .replace("\\n", "\n")
        .replace("\\r", "\r")
        .replace("\\t", "\t")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
version = 1

# 壁纸相关
[wallpaper]
backend = \"yl\"
path = \"~/old.png\" # 默认壁纸
transition = \"fade\"

[cursor]
size = 24
";

    #[test]
    fn replaces_existing_value_and_keeps_comment() {
        let patched = set_str(SAMPLE, "wallpaper", "path", "/new/a.png");
        assert!(patched.contains(r#"path = "/new/a.png" # 默认壁纸"#));
        assert!(!patched.contains("~/old.png"));
        assert!(patched.contains("[cursor]"), "其他段落必须原样保留");
        assert!(patched.contains("# 壁纸相关"), "段落上方注释必须保留");
    }

    #[test]
    fn replaced_result_still_parses() {
        let patched = set_str(SAMPLE, "wallpaper", "path", "/new/a.png");
        let config = crate::Config::from_toml_str(&patched).unwrap();
        assert_eq!(config.wallpaper.path, "/new/a.png");
        assert_eq!(config.cursor.size, 24);
    }

    #[test]
    fn inserts_key_right_after_header() {
        let text = "version = 1\n\n[wallpaper]\nbackend = \"yl\"\n";
        let patched = set_str(text, "wallpaper", "path", "/x.png");
        let config = crate::Config::from_toml_str(&patched).unwrap();
        assert_eq!(config.wallpaper.path, "/x.png");
        let lines: Vec<&str> = patched.lines().collect();
        let header = lines
            .iter()
            .position(|l| l.trim() == "[wallpaper]")
            .unwrap();
        assert_eq!(lines[header + 1].trim(), "path = \"/x.png\"");
    }

    #[test]
    fn appends_section_when_absent() {
        let patched = set_str("version = 1\n", "cursor", "theme", "Adwaita");
        let config = crate::Config::from_toml_str(&patched).unwrap();
        assert_eq!(config.cursor.theme, "Adwaita");
        assert!(patched.ends_with("[cursor]\ntheme = \"Adwaita\"\n"));
    }

    #[test]
    fn empty_text_gets_a_section_without_leading_blank() {
        let patched = set_str("", "power", "profile", "auto");
        assert_eq!(patched, "[power]\nprofile = \"auto\"\n");
    }

    #[test]
    fn does_not_touch_sub_tables_with_same_prefix() {
        let text = "[display]\ndefault_scale = 1.0\n\n[display.extra]\npath = \"keep\"\n";
        let patched = set_float(text, "display", "default_scale", 1.5);
        assert!(patched.contains(r#"path = "keep""#), "子表不能被误改");
        assert!(
            patched.contains("default_scale = 1.5"),
            "实际输出：{patched:?}"
        );
    }

    #[test]
    fn bool_and_int_and_float_roundtrip() {
        let text = "[bar]\nheight = 38\n";
        let patched = set_bool(text, "bar", "enabled", false);
        let patched = set_int(&patched, "bar", "height", 42);
        let patched = set_float(&patched, "bar", "opacity", 0.85);
        assert!(patched.contains("enabled = false"));
        assert!(patched.contains("height = 42"));
        assert!(patched.contains("opacity = 0.85"));
    }

    #[test]
    fn non_finite_float_falls_back_to_zero() {
        let patched =
            set_float("[bar]\nopacity = 1.0\n", "bar", "opacity", f64::NAN);
        assert!(patched.contains("opacity = 0"));
    }

    #[test]
    fn keeps_indentation_of_original_line() {
        let text = "[wallpaper]\n    path = \"a\"\n";
        let patched = set_str(text, "wallpaper", "path", "b");
        assert!(patched.contains("    path = \"b\""));
    }

    #[test]
    fn hash_inside_string_is_not_a_comment() {
        let text = "[wallpaper]\npath = \"a#b.png\"\n";
        let patched = set_str(text, "wallpaper", "path", "c.png");
        assert!(patched.contains(r#"path = "c.png""#));
        assert_eq!(
            get_raw(text, "wallpaper", "path").as_deref(),
            Some("a#b.png")
        );
    }

    #[test]
    fn remove_key_keeps_section() {
        let (patched, removed) = remove_key(SAMPLE, "wallpaper", "path");
        assert!(removed);
        assert!(!patched.contains("~/old.png"));
        assert!(patched.contains("[wallpaper]"));
        assert!(patched.contains(r#"backend = "yl""#));
        let config = crate::Config::from_toml_str(&patched).unwrap();
        assert_eq!(
            config.wallpaper.path,
            crate::config::Wallpaper::default().path
        );
    }

    #[test]
    fn remove_missing_key_is_a_noop() {
        let (patched, removed) = remove_key(SAMPLE, "wallpaper", "nope");
        assert!(!removed);
        assert_eq!(patched, SAMPLE);
        let (patched, removed) = remove_key(SAMPLE, "nope", "path");
        assert!(!removed);
        assert_eq!(patched, SAMPLE);
    }

    #[test]
    fn get_raw_reads_value_without_quotes_or_comment() {
        assert_eq!(
            get_raw(SAMPLE, "wallpaper", "path").as_deref(),
            Some("~/old.png")
        );
        assert_eq!(get_raw(SAMPLE, "cursor", "size").as_deref(), Some("24"));
        assert_eq!(get_raw(SAMPLE, "cursor", "missing"), None);
    }

    #[test]
    fn quoted_values_are_escaped() {
        let patched = set_str("", "cursor", "theme", "a\"b\\c");
        assert!(patched.contains(r#"theme = "a\"b\\c""#));
        assert_eq!(
            get_raw(&patched, "cursor", "theme").as_deref(),
            Some("a\"b\\c")
        );
    }

    #[test]
    fn repeated_writes_are_stable() {
        let once = set_str(SAMPLE, "wallpaper", "path", "/x.png");
        let twice = set_str(&once, "wallpaper", "path", "/x.png");
        assert_eq!(once, twice, "重复写入同一值不应改变文件内容");
    }

    const DISPLAY_SAMPLE: &str = "\
version = 1

[display]
default_scale = 1.0

[[display.outputs]]
name = \"DP-1\"
mode = \"2560x1440@165.000\"
scale = 1.0

[[display.outputs]]
name = \"HDMI-A-1\"
mode = \"1920x1080@60.000\"

[power]
profile = \"auto\"
";

    #[test]
    fn array_entry_updates_matching_entry_only() {
        let patched = set_str_in_array_entry(
            DISPLAY_SAMPLE,
            "display.outputs",
            "name",
            "HDMI-A-1",
            "mode",
            "2560x1440@144.000",
        );
        let config = crate::Config::from_toml_str(&patched).unwrap();
        let dp1 = config
            .display
            .outputs
            .iter()
            .find(|o| o.name == "DP-1")
            .unwrap();
        assert_eq!(dp1.mode, "2560x1440@165.000", "DP-1 不能被误改");
        let hdmi = config
            .display
            .outputs
            .iter()
            .find(|o| o.name == "HDMI-A-1")
            .unwrap();
        assert_eq!(hdmi.mode, "2560x1440@144.000");
    }

    #[test]
    fn array_entry_inserts_key_into_existing_entry() {
        let patched = set_bool_in_array_entry(
            DISPLAY_SAMPLE,
            "display.outputs",
            "name",
            "HDMI-A-1",
            "enabled",
            false,
        );
        let config = crate::Config::from_toml_str(&patched).unwrap();
        let hdmi = config
            .display
            .outputs
            .iter()
            .find(|o| o.name == "HDMI-A-1")
            .unwrap();
        assert!(!hdmi.enabled);
        let dp1 = config
            .display
            .outputs
            .iter()
            .find(|o| o.name == "DP-1")
            .unwrap();
        assert!(dp1.enabled, "另一个条目必须保持默认");
    }

    #[test]
    fn array_entry_appends_new_entry_inside_display_section() {
        let patched = set_str_in_array_entry(
            DISPLAY_SAMPLE,
            "display.outputs",
            "name",
            "eDP-1",
            "mode",
            "2256x1504@60.003",
        );
        let config = crate::Config::from_toml_str(&patched).unwrap();
        assert_eq!(config.display.outputs.len(), 3);
        assert_eq!(
            config.power.profile,
            crate::config::PowerProfile::Auto,
            "[power] 仍要能解析"
        );
        let lines: Vec<&str> = patched.lines().collect();
        let power_index =
            lines.iter().position(|l| l.trim() == "[power]").unwrap();
        let edp_index = lines.iter().position(|l| l.contains("eDP-1")).unwrap();
        assert!(
            edp_index < power_index,
            "新条目必须落在 display 段内，而不是文件末尾"
        );
    }

    #[test]
    fn array_entry_creates_table_when_absent() {
        let patched = set_str_in_array_entry(
            "version = 1\n",
            "display.outputs",
            "name",
            "DP-1",
            "mode",
            "3840x2160@60.000",
        );
        let config = crate::Config::from_toml_str(&patched).unwrap();
        assert_eq!(config.display.outputs.len(), 1);
        assert_eq!(config.display.outputs[0].name, "DP-1");
        assert_eq!(config.display.outputs[0].mode, "3840x2160@60.000");
    }

    #[test]
    fn array_entry_float_and_int_roundtrip() {
        let patched = set_float_in_array_entry(
            DISPLAY_SAMPLE,
            "display.outputs",
            "name",
            "DP-1",
            "scale",
            1.5,
        );
        let patched = set_int_in_array_entry(
            &patched,
            "display.outputs",
            "name",
            "DP-1",
            "x",
            1920,
        );
        let config = crate::Config::from_toml_str(&patched).unwrap();
        let dp1 = config
            .display
            .outputs
            .iter()
            .find(|o| o.name == "DP-1")
            .unwrap();
        assert_eq!(dp1.scale, 1.5);
        assert_eq!(dp1.x, Some(1920));
    }

    #[test]
    fn array_entry_write_is_idempotent() {
        let once = set_str_in_array_entry(
            DISPLAY_SAMPLE,
            "display.outputs",
            "name",
            "DP-1",
            "mode",
            "1920x1080@60.000",
        );
        let twice = set_str_in_array_entry(
            &once,
            "display.outputs",
            "name",
            "DP-1",
            "mode",
            "1920x1080@60.000",
        );
        assert_eq!(once, twice);
    }
}
