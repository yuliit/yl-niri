//! 界面文案的多语言解析。
//!
//! 中文（简体）是源文，其余语言按源文查表；进程内只有一种当前语言，由配置里的
//! `settings.language` 在启动与重载时灌入。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

mod catalog;

/// 界面语言。
///
/// 配置里写 [`Lang::code`] 给出的标识；中文（简体）是源文语言，其余语言
/// 缺词时回落到中文源文。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    /// 中文（简体），源文语言。
    #[default]
    Zh,
    /// 中文（繁体）。
    #[serde(rename = "zh-hant", alias = "zh-tw", alias = "zh-hk")]
    ZhHant,
    En,
    Ja,
    Ko,
}

impl Lang {
    /// 全部可选语言，顺序即设置里下拉菜单的顺序。
    pub const ALL: [Lang; 5] =
        [Lang::Zh, Lang::ZhHant, Lang::En, Lang::Ja, Lang::Ko];

    /// 配置里用的稳定标识。
    pub fn code(self) -> &'static str {
        match self {
            Lang::Zh => "zh",
            Lang::ZhHant => "zh-hant",
            Lang::En => "en",
            Lang::Ja => "ja",
            Lang::Ko => "ko",
        }
    }

    /// 解析 [`Lang::code`] 的返回值；未知标识返回 `None`。
    pub fn from_code(code: &str) -> Option<Lang> {
        Lang::ALL.into_iter().find(|lang| lang.code() == code)
    }

    /// 语言自称。切换菜单里原样显示，不随当前语言翻译。
    pub fn native(self) -> &'static str {
        match self {
            Lang::Zh => "中文（简体）",
            Lang::ZhHant => "中文（繁體）",
            Lang::En => "English",
            Lang::Ja => "日本語",
            Lang::Ko => "한국어",
        }
    }

    fn index(self) -> usize {
        match self {
            Lang::Zh => 0,
            Lang::ZhHant => 1,
            Lang::En => 2,
            Lang::Ja => 3,
            Lang::Ko => 4,
        }
    }

    fn from_index(index: u8) -> Lang {
        Lang::ALL.get(index as usize).copied().unwrap_or(Lang::Zh)
    }
}

/// 进程当前语言。渲染进程各自持有一份，只由启动与重载写入。
static CURRENT: AtomicU8 = AtomicU8::new(0);

/// 当前语言。
pub fn lang() -> Lang {
    Lang::from_index(CURRENT.load(Ordering::Relaxed))
}

/// 切换当前语言。
pub fn set_lang(lang: Lang) {
    CURRENT.store(lang.index() as u8, Ordering::Relaxed);
}

/// 按源文取当前语言的文案。
///
/// 源文即中文原文，也是查表键；表里没有的源文原样返回，因此未翻译的界面
/// 仍能正常显示中文。
pub fn tr(source: &'static str) -> &'static str {
    match lang() {
        Lang::Zh => source,
        other => table().get(source).map_or(source, |entry| entry.at(other)),
    }
}

/// 源文在五种语言下的文案，搜索命中与文案自检用。
pub fn variants(source: &'static str) -> [&'static str; 5] {
    table()
        .get(source)
        .map_or([source; 5], |entry| entry.variants())
}

fn table() -> &'static HashMap<&'static str, catalog::Entry> {
    static TABLE: OnceLock<HashMap<&'static str, catalog::Entry>> =
        OnceLock::new();
    TABLE.get_or_init(|| {
        catalog::ENTRIES
            .iter()
            .map(|entry| (entry.zh, *entry))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 表里每条源文都能在五种语言下取到非空文案。
    #[test]
    fn every_entry_is_complete() {
        for entry in catalog::ENTRIES {
            for text in entry.variants() {
                assert!(!text.is_empty(), "{} 有空文案", entry.zh);
            }
        }
    }

    /// 源文不重复：重复键会让后一条静默覆盖前一条。
    #[test]
    fn sources_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for entry in catalog::ENTRIES {
            assert!(seen.insert(entry.zh), "{} 重复", entry.zh);
        }
    }

    /// 标识与语言一一对应。
    #[test]
    fn codes_round_trip() {
        for lang in Lang::ALL {
            assert_eq!(Lang::from_code(lang.code()), Some(lang));
        }
        assert_eq!(Lang::from_code("fr"), None);
    }

    /// 未收录的源文回落到中文原文。
    #[test]
    fn unknown_source_falls_back() {
        assert_eq!(tr("未收录的文案"), "未收录的文案");
        assert_eq!(variants("未收录的文案"), ["未收录的文案"; 5]);
    }
}
