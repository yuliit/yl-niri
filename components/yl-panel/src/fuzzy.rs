//! 子序列模糊匹配。
//!
//! 规则与常见的启动器一致：查询串的每个字符必须按顺序出现在候选里，
//! 位置越靠前、连续命中越长，得分越高；词首命中额外加分。这样输入
//! `fmg` 能命中 `文件管理器` 的拼音首字母，输入 `man` 能命中 `File Manager`。

/// 一次命中的结果：得分 + 命中位置（供高亮用）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub score: i32,
    pub positions: Vec<usize>,
}

/// 在 `haystack` 中查找 `query`；不匹配时返回 `None`。
///
/// 空查询视为匹配一切，得分为 0。
pub fn fuzzy(query: &str, haystack: &str) -> Option<Match> {
    if query.is_empty() {
        return Some(Match {
            score: 0,
            positions: Vec::new(),
        });
    }

    let needle: Vec<char> =
        query.chars().flat_map(|c| c.to_lowercase()).collect();
    let hay: Vec<char> = haystack.chars().collect();
    let folded: Vec<char> = hay.iter().flat_map(|c| c.to_lowercase()).collect();

    let mut positions = Vec::with_capacity(needle.len());
    let mut hay_index = 0usize;
    let mut score = 0i32;
    let mut last_hit: Option<usize> = None;

    for &want in &needle {
        let mut found = None;
        while hay_index < folded.len() {
            if folded[hay_index] == want {
                found = Some(hay_index);
                hay_index += 1;
                break;
            }
            hay_index += 1;
        }
        let hit = found?;

        score += 10;
        // 首字符落在词首最重要；后续字符即使也在词首，加分要小得多，
        // 否则「m a n」这种每个字符都是词首的松散命中会压过连续命中。
        if is_word_start(&hay, hit) {
            score += match positions.is_empty() {
                true => 25,
                false => 8,
            };
        }
        match last_hit {
            Some(previous) if previous + 1 == hit => score += 15,
            Some(previous) => {
                // 间隔越大扣分越多，但不至于把有效匹配打成负数
                let gap = (hit - previous - 1).min(8) as i32;
                score -= gap * 2;
            }
            None => {
                // 首次命中越靠前越好
                score -= hit.min(8) as i32;
            }
        }
        last_hit = Some(hit);
        positions.push(hit);
    }

    // 命中越短越精确
    let span = positions.last().copied().unwrap_or(0)
        - positions.first().copied().unwrap_or(0);
    score -= (span.min(16)) as i32;

    Some(Match { score, positions })
}

/// 是否位于词首：串首、空格之后、或大写字母之前。
fn is_word_start(hay: &[char], index: usize) -> bool {
    if index == 0 {
        return true;
    }
    let previous = hay[index - 1];
    if previous.is_whitespace()
        || previous == '-'
        || previous == '_'
        || previous == '/'
    {
        return true;
    }
    hay[index].is_uppercase() && previous.is_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_query_matches_everything() {
        let result = fuzzy("", "任意文本").expect("空查询");
        assert_eq!(result.score, 0);
        assert!(result.positions.is_empty());
    }

    #[test]
    fn subsequence_matches_in_order() {
        let result = fuzzy("fm", "File Manager").expect("应命中");
        assert_eq!(result.positions, vec![0, 5]);
    }

    #[test]
    fn out_of_order_does_not_match() {
        assert!(fuzzy("mf", "File Manager").is_none());
    }

    #[test]
    fn missing_char_does_not_match() {
        assert!(fuzzy("xyz", "File Manager").is_none());
    }

    #[test]
    fn word_start_beats_middle() {
        let start = fuzzy("m", "Manager").expect("词首命中");
        let middle = fuzzy("m", "Amber").expect("中间命中");
        assert!(start.score > middle.score);
    }

    #[test]
    fn contiguous_beats_scattered() {
        let tight = fuzzy("man", "Manager").expect("连续命中");
        let loose = fuzzy("man", "m a n").expect("分散命中");
        assert!(tight.score > loose.score);
    }

    #[test]
    fn case_is_ignored() {
        assert!(fuzzy("FILE", "file manager").is_some());
        assert!(fuzzy("file", "FILE MANAGER").is_some());
    }

    #[test]
    fn cjk_matches_directly() {
        let result = fuzzy("文件", "文件管理器").expect("中文命中");
        assert_eq!(result.positions, vec![0, 1]);
    }
}
