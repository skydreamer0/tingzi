//! Tidies recognised speech: drops hesitation sounds, repairs punctuation and removes stutters.
//!
//! The rules are deliberately narrow. Anything that could be a real word in some sentence is left alone;
//! this is not a rewrite, and the user can turn it off.

fn chinese(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}')
}

/// Text in an embedded word/number (e.g. café, β blocker, 5 µg).
/// Han characters delimit an embedded word even when there is no space.
pub(crate) fn word_character(c: char) -> bool {
    !chinese(c) && (c.is_alphanumeric() || matches!(c, '\u{0300}'..='\u{036f}'))
}

/// Retain spaces in an embedded Latin clause without carrying them across a Han boundary.
fn after_word(out: &[char]) -> bool {
    out.iter()
        .rev()
        .copied()
        .find(|c| !matches!(c, ',' | '.' | '!' | '?' | ';' | ':'))
        .is_some_and(word_character)
}

/// Punctuation that ends a clause; the next characters start a new one.
fn breaks(c: char) -> bool {
    matches!(c, '，' | '。' | '！' | '？' | '；' | '、' | '：' | '…')
}

/// Sounds people make while thinking. Each is dropped only at the start of a clause,
/// where it cannot be a sentence-final particle such as the 啊 in 好啊.
const HESITATIONS: [char; 7] = ['嗯', '呃', '欸', '啊', '喔', '噢', '唔'];
/// Characters a speaker often repeats when stumbling, and which are not doubled in ordinary words.
const STUMBLES: [char; 10] = ['我', '你', '他', '她', '它', '這', '那', '就', '要', '會'];
/// Two-character connectives that get said twice in a row.
const DOUBLED: [&str; 4] = ["然後", "就是", "那個", "這個"];

/// Recognisers without punctuation separate clauses with spaces, and some emit half-width marks.
fn repair_punctuation(text: &str) -> Vec<char> {
    let source: Vec<char> = text.trim().chars().collect();
    let mut out: Vec<char> = Vec::with_capacity(source.len());
    let mut at = 0;
    while at < source.len() {
        let c = source[at];
        let before = out.last().copied();
        if c.is_whitespace() {
            let next = source[at..].iter().copied().find(|c| !c.is_whitespace());
            match (before, next) {
                (Some(left), Some(right)) if chinese(left) && chinese(right) => out.push('，'),
                (_, Some(right)) if word_character(right) && after_word(&out) => out.push(' '),
                _ => {}
            }
            while at < source.len() && source[at].is_whitespace() {
                at += 1;
            }
            continue;
        }
        let wide = match c {
            ',' => '，',
            '?' => '？',
            '!' => '！',
            ';' => '；',
            ':' => '：',
            '.' => {
                let next = source.get(at + 1).copied();
                let token = |c| chinese(c) || word_character(c);
                // A directly joined dot may be a decimal, version or domain separator,
                // including wiki.台灣.tw. Only a real boundary makes a Chinese full stop.
                let joined = at > 0 && token(source[at - 1]) && next.is_some_and(token);
                if joined || next.is_some_and(word_character) { '.' } else { '。' }
            }
            _ => c,
        };
        // An ASCII mark after an acronym or unit still belongs to a Chinese clause if
        // the next nonspace character is Han. Leave v3.1, 1,234 and "foo, bar" intact.
        let chinese_context = || {
            before.is_some_and(chinese)
                || (before.is_some_and(word_character)
                    && source[at + 1..].iter().copied().find(|c| !c.is_whitespace()).is_some_and(chinese))
        };
        out.push(if wide != c && chinese_context() { wide } else { c });
        at += 1;
    }
    out
}

fn drop_hesitations(chars: &[char]) -> Vec<char> {
    let mut out = Vec::with_capacity(chars.len());
    let mut clause_start = true;
    let mut at = 0;
    while at < chars.len() {
        if clause_start && HESITATIONS.contains(&chars[at]) {
            // The sound, however long it is drawn out, and the pause mark after it.
            while at < chars.len() && (HESITATIONS.contains(&chars[at]) || matches!(chars[at], '，' | '、' | '…' | '～')) {
                at += 1;
            }
            continue;
        }
        clause_start = breaks(chars[at]);
        out.push(chars[at]);
        at += 1;
    }
    out
}

fn drop_stutters(chars: &[char]) -> Vec<char> {
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    for &c in chars {
        let repeated_stumble = STUMBLES.contains(&c) && out.last() == Some(&c);
        // Two clause marks in a row are left behind when a hesitation between them is removed.
        let doubled_mark = breaks(c) && out.last().is_some_and(|last| breaks(*last));
        if repeated_stumble {
            continue;
        }
        if doubled_mark {
            // The stronger mark wins: a comma gives way to whatever follows it.
            if matches!(out.last(), Some('，' | '、')) {
                *out.last_mut().unwrap() = c;
            }
            continue;
        }
        out.push(c);
        for pair in DOUBLED {
            let pair: Vec<char> = pair.chars().collect();
            let length = out.len();
            if length >= 4 && out[length - 4..length - 2] == pair[..] && out[length - 2..] == pair[..] {
                out.truncate(length - 2);
            }
        }
    }
    out
}

/// Returns the tidied text. Text with no Chinese in it is returned as it came.
pub fn tidy(text: &str) -> String {
    if !text.chars().any(chinese) {
        return text.trim().to_string();
    }
    let mut chars = drop_stutters(&drop_hesitations(&repair_punctuation(text)));
    while chars.first().is_some_and(|first| breaks(*first)) {
        chars.remove(0);
    }
    // A sentence of several clauses gets its full stop; a short phrase, such as a name or a search, does not.
    let clauses = chars.iter().any(|c| matches!(c, '，' | '；'));
    if clauses && chars.last().is_some_and(|last| chinese(*last) || word_character(*last)) {
        chars.push('。');
    }
    chars.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hesitation_sounds_at_the_start_of_a_clause_go() {
        assert_eq!(tidy("嗯，我想問一下，呃，明天開會嗎？"), "我想問一下，明天開會嗎？");
        assert_eq!(tidy("欸欸那個報告好了"), "那個報告好了");
        // Particles at the end of a clause are part of the sentence.
        assert_eq!(tidy("好啊，那就這樣喔。"), "好啊，那就這樣喔。");
    }

    #[test]
    fn stumbles_and_doubled_connectives_collapse() {
        assert_eq!(tidy("我我我覺得然後然後就是就是可以"), "我覺得然後就是可以");
        // Ordinary doubled words stay.
        assert_eq!(tidy("謝謝你，慢慢來，哈哈哈"), "謝謝你，慢慢來，哈哈哈。");
    }

    #[test]
    fn spaces_and_half_width_marks_become_chinese_punctuation() {
        assert_eq!(tidy("今天下午三點開會 請先準備報告"), "今天下午三點開會，請先準備報告。");
        assert_eq!(tidy("好的,沒問題!"), "好的，沒問題！");
        assert_eq!(tidy("版本是 3.5，用 GitHub Actions 跑"), "版本是3.5，用GitHub Actions跑。");
    }

    #[test]
    fn accented_words_and_medication_units_keep_word_spaces() {
        assert_eq!(tidy("請註記 café au lait 並開 β blocker"), "請註記café au lait並開β blocker");
        assert_eq!(tidy("調整劑量 5 µg, spaced 6 h apart"), "調整劑量5 µg, spaced 6 h apart");
        assert_eq!(tidy("註記 cafe\u{301} au lait"), "註記cafe\u{301} au lait");
    }

    #[test]
    fn punctuation_at_a_chinese_clause_after_a_latin_term() {
        assert_eq!(tidy("先做 ECG, 再記錄血壓."), "先做ECG，再記錄血壓。");
        assert_eq!(tidy("可先用 FDA. 接著確認"), "可先用FDA。接著確認");
        assert_eq!(tidy("使用 v3.0.1, beta build"), "使用v3.0.1, beta build");
        assert_eq!(tidy("資料庫 example.com:443，1,234.5"), "資料庫example.com:443，1,234.5。");
    }

    #[test]
    fn embedded_dots_keep_ascii_unicode_domains_and_versions() {
        for (heard, expected) in [
            ("請開啟 docs.example.com 查詢", "請開啟docs.example.com查詢"),
            ("請開啟 wiki.台灣.tw 查詢", "請開啟wiki.台灣.tw查詢"),
            ("請開啟 café.台灣.tw 查詢", "請開啟café.台灣.tw查詢"),
            ("請開啟 https://例子.台灣", "請開啟https://例子.台灣"),
            ("請使用 1.25 mg 與 v3.0.1", "請使用1.25 mg與v3.0.1"),
        ] {
            assert_eq!(tidy(heard), expected);
        }
    }

    #[test]
    fn dots_at_clause_boundaries_still_widen() {
        assert_eq!(tidy("可先用 FDA. 接著確認"), "可先用FDA。接著確認");
        assert_eq!(tidy("先看設定. 再繼續."), "先看設定。再繼續。");
        assert_eq!(tidy("先看設定 .再繼續"), "先看設定。再繼續");
    }

    #[test]
    fn short_phrases_and_other_languages_are_left_alone() {
        assert_eq!(tidy(" 李曉明 "), "李曉明");
        assert_eq!(tidy("Hello, world."), "Hello, world.");
        assert_eq!(tidy("嗯"), "");
        assert_eq!(tidy(""), "");
    }
}
