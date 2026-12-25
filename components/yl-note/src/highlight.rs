//! 极简语法着色：按行扫描，不维护跨行状态。
//!
//! 这不是完整的词法分析器：多行字符串、嵌套注释、宏展开都不处理。对一个
//! 自带编辑器来说，行内着色已经能覆盖 95% 的阅读需求，而实现成本低到可以
//! 一眼看完——出问题时也容易判断是哪一行逻辑。

use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    Rust,
    Toml,
    Shell,
    Python,
    Markdown,
    Plain,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Token {
    Plain,
    Keyword,
    Str,
    Comment,
    Number,
    Literal,
}

/// 着色区间，下标是**字符**位置，与缓冲的列号一致。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub token: Token,
}

/// 按扩展名判断语言。
pub fn language_for(path: Option<&Path>) -> Language {
    let Some(ext) = path
        .and_then(|path| path.extension())
        .and_then(|ext| ext.to_str())
    else {
        return Language::Plain;
    };
    match ext.to_ascii_lowercase().as_str() {
        "rs" => Language::Rust,
        "toml" => Language::Toml,
        "sh" | "bash" | "zsh" => Language::Shell,
        "py" => Language::Python,
        "md" | "markdown" => Language::Markdown,
        _ => Language::Plain,
    }
}

impl Language {
    pub const ALL: [Self; 6] = [
        Self::Rust,
        Self::Toml,
        Self::Shell,
        Self::Python,
        Self::Markdown,
        Self::Plain,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Language::Rust => "Rust",
            Language::Toml => "TOML",
            Language::Shell => "Shell",
            Language::Python => "Python",
            Language::Markdown => "Markdown",
            Language::Plain => "纯文本",
        }
    }

    fn line_comment(self) -> &'static str {
        match self {
            Language::Rust => "//",
            Language::Toml | Language::Shell | Language::Python => "#",
            _ => "",
        }
    }

    fn keywords(self) -> &'static [&'static str] {
        match self {
            Language::Rust => &[
                "as", "async", "await", "break", "const", "continue", "crate",
                "dyn", "else", "enum", "extern", "fn", "for", "if", "impl",
                "in", "let", "loop", "match", "mod", "move", "mut", "pub",
                "ref", "return", "self", "Self", "static", "struct", "super",
                "trait", "type", "unsafe", "use", "where", "while",
            ],
            Language::Shell => &[
                "if", "then", "else", "elif", "fi", "for", "while", "do",
                "done", "case", "esac", "function", "in", "local", "export",
                "return", "exit", "set",
            ],
            Language::Python => &[
                "and", "as", "assert", "async", "await", "break", "class",
                "continue", "def", "del", "elif", "else", "except", "finally",
                "for", "from", "global", "if", "import", "in", "is", "lambda",
                "nonlocal", "not", "or", "pass", "raise", "return", "try",
                "while", "with", "yield",
            ],
            _ => &[],
        }
    }

    fn literals(self) -> &'static [&'static str] {
        match self {
            Language::Rust => &["true", "false", "None", "Some", "Ok", "Err"],
            Language::Toml => &["true", "false"],
            Language::Python => &["True", "False", "None"],
            Language::Shell => &["true", "false"],
            _ => &[],
        }
    }
}

/// 扫描一行，返回覆盖整行的连续区间。
pub fn spans(line: &str, language: Language) -> Vec<Span> {
    if line.is_empty() {
        return Vec::new();
    }
    if language == Language::Markdown {
        return markdown_spans(line);
    }

    let chars: Vec<char> = line.chars().collect();
    let mut spans: Vec<Span> = Vec::new();
    let mut index = 0;
    let mut plain_start = 0;
    let comment = language.line_comment();

    while index < chars.len() {
        let ch = chars[index];

        if !comment.is_empty() && ch == comment.chars().next().unwrap_or('#') {
            let rest: String = chars[index..].iter().collect();
            if rest.starts_with(comment) {
                push_plain(&mut spans, plain_start, index);
                spans.push(Span {
                    start: index,
                    end: chars.len(),
                    token: Token::Comment,
                });
                return spans;
            }
        }

        if is_quote(ch) {
            let end = scan_string(&chars, index, ch);
            push_plain(&mut spans, plain_start, index);
            spans.push(Span {
                start: index,
                end,
                token: Token::Str,
            });
            index = end;
            plain_start = index;
            continue;
        }

        if is_word_start(ch) {
            let mut end = index + 1;
            while end < chars.len() && is_word_char(chars[end]) {
                end += 1;
            }
            let word: String = chars[index..end].iter().collect();
            let token = if language.keywords().contains(&word.as_str()) {
                Some(Token::Keyword)
            } else if language.literals().contains(&word.as_str()) {
                Some(Token::Literal)
            } else {
                None
            };
            if let Some(token) = token {
                push_plain(&mut spans, plain_start, index);
                spans.push(Span {
                    start: index,
                    end,
                    token,
                });
                plain_start = end;
            }
            index = end;
            continue;
        }

        if ch.is_ascii_digit() {
            let mut end = index + 1;
            while end < chars.len()
                && (chars[end].is_ascii_digit() || chars[end] == '_')
            {
                end += 1;
            }
            push_plain(&mut spans, plain_start, index);
            spans.push(Span {
                start: index,
                end,
                token: Token::Number,
            });
            plain_start = end;
            index = end;
            continue;
        }

        index += 1;
    }

    push_plain(&mut spans, plain_start, chars.len());
    spans
}

fn push_plain(spans: &mut Vec<Span>, start: usize, end: usize) {
    if end > start {
        spans.push(Span {
            start,
            end,
            token: Token::Plain,
        });
    }
}

fn is_quote(ch: char) -> bool {
    matches!(ch, '"' | '\'' | '`')
}

/// 从 `start` 的引号开始，返回字符串结束后的下标（含未闭合时夹到行尾）。
fn scan_string(chars: &[char], start: usize, quote: char) -> usize {
    let mut index = start + 1;
    while index < chars.len() {
        if chars[index] == '\\' && quote != '`' {
            index += 2;
            continue;
        }
        if chars[index] == quote {
            return index + 1;
        }
        index += 1;
    }
    chars.len()
}

fn is_word_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_'
}

fn is_word_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

fn markdown_spans(line: &str) -> Vec<Span> {
    let chars: Vec<char> = line.chars().collect();
    let trimmed_start = chars.iter().take_while(|ch| **ch == ' ').count();
    if chars.get(trimmed_start) == Some(&'#') {
        return vec![Span {
            start: 0,
            end: chars.len(),
            token: Token::Keyword,
        }];
    }
    let mut spans = Vec::new();
    let mut plain_start = 0;
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '`' {
            let end = scan_string(&chars, index, '`');
            push_plain(&mut spans, plain_start, index);
            spans.push(Span {
                start: index,
                end,
                token: Token::Str,
            });
            index = end;
            plain_start = end;
            continue;
        }
        index += 1;
    }
    push_plain(&mut spans, plain_start, chars.len());
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(line: &str, language: Language) -> Vec<(Token, String)> {
        let chars: Vec<char> = line.chars().collect();
        spans(line, language)
            .into_iter()
            .map(|span| {
                (
                    span.token,
                    chars[span.start..span.end].iter().collect::<String>(),
                )
            })
            .collect()
    }

    #[test]
    fn language_detection() {
        assert_eq!(language_for(Some(Path::new("a.rs"))), Language::Rust);
        assert_eq!(language_for(Some(Path::new("a.TOML"))), Language::Toml);
        assert_eq!(language_for(Some(Path::new("a.py"))), Language::Python);
        assert_eq!(language_for(Some(Path::new("a"))), Language::Plain);
        assert_eq!(language_for(None), Language::Plain);
    }

    #[test]
    fn rust_keyword_string_and_comment() {
        let result = tokens("let s = \"hi\"; // note", Language::Rust);
        assert!(result.contains(&(Token::Keyword, "let".to_string())));
        assert!(result.contains(&(Token::Str, "\"hi\"".to_string())));
        assert!(result.contains(&(Token::Comment, "// note".to_string())));
        let covered: usize =
            result.iter().map(|(_, text)| text.chars().count()).sum();
        assert_eq!(covered, "let s = \"hi\"; // note".chars().count());
    }

    #[test]
    fn toml_numbers_and_bools() {
        let result = tokens("height = 38", Language::Toml);
        assert!(result.contains(&(Token::Number, "38".to_string())));
        let result = tokens("enabled = true", Language::Toml);
        assert!(result.contains(&(Token::Literal, "true".to_string())));
    }

    #[test]
    fn hash_inside_string_is_not_comment() {
        let result = tokens("name = \"#tag\"", Language::Toml);
        assert!(result.iter().any(|(token, _)| *token == Token::Str));
        assert!(!result.iter().any(|(token, _)| *token == Token::Comment));
    }

    #[test]
    fn unterminated_string_stops_at_line_end() {
        let result = tokens("x = \"abc", Language::Rust);
        assert!(result.contains(&(Token::Str, "\"abc".to_string())));
    }

    #[test]
    fn markdown_heading_and_code() {
        let result = tokens("## 标题", Language::Markdown);
        assert_eq!(result, vec![(Token::Keyword, "## 标题".to_string())]);
        let result = tokens("用 `yl render` 生成", Language::Markdown);
        assert!(result.contains(&(Token::Str, "`yl render`".to_string())));
    }

    #[test]
    fn spans_cover_every_char() {
        for line in ["", "fn main() {", "a = 'x' # tail", "/// doc"] {
            let covered: usize = spans(line, Language::Rust)
                .iter()
                .map(|span| span.end - span.start)
                .sum();
            assert_eq!(covered, line.chars().count());
        }
    }
}
