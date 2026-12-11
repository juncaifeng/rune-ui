//! 密码生成：随机密码、口令短语、强度估算。
//!
//! 与 UI 解耦的纯函数，方便 Tauri / Rune / 浏览器扩展复用。
//! 随机性来自 `OsRng`（系统 CSPRNG），不使用 `thread_rng` 的伪随机状态。

use rand::rngs::OsRng;
use rand::seq::SliceRandom;

/// 常用符号集。刻意避开反引号、引号这类在 shell / CSV 里容易出问题的字符。
pub const SYMBOLS: &str = "!@#$%^&*()-_=+[]{};:,.?/";

/// 容易与相邻字符混淆的字符（`Il1`、`O0`、`o`）。
const AMBIGUOUS: &str = "Il1O0o";

/// 随机密码选项。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PasswordOptions {
    pub length: usize,
    pub lowercase: bool,
    pub uppercase: bool,
    pub digits: bool,
    pub symbols: bool,
    /// 去掉 `Il1O0o`，方便人工抄写。
    pub avoid_ambiguous: bool,
}

impl Default for PasswordOptions {
    fn default() -> Self {
        Self {
            length: 20,
            lowercase: true,
            uppercase: true,
            digits: true,
            symbols: true,
            avoid_ambiguous: true,
        }
    }
}

impl PasswordOptions {
    /// 当前选项下单个字符的取值空间大小。
    pub fn alphabet_len(&self) -> usize {
        self.classes().iter().map(|c| c.len()).sum()
    }

    /// 至少选中的字符类（每个类都是一个字节集合）。
    fn classes(&self) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        let mut add = |chars: &str, on: bool| {
            if !on {
                return;
            }
            let mut set: Vec<u8> = chars
                .bytes()
                .filter(|b| !self.avoid_ambiguous || !AMBIGUOUS.as_bytes().contains(b))
                .collect();
            set.dedup();
            if !set.is_empty() {
                out.push(set);
            }
        };
        add("abcdefghijklmnopqrstuvwxyz", self.lowercase);
        add("ABCDEFGHIJKLMNOPQRSTUVWXYZ", self.uppercase);
        add("0123456789", self.digits);
        add(SYMBOLS, self.symbols);
        if out.is_empty() {
            // 全部取消勾选时退回小写字母，保证生成结果永远可用。
            out.push(b"abcdefghijklmnopqrstuvwxyz".to_vec());
        }
        out
    }
}

/// 生成随机密码：每个选中的字符类至少出现一次，再随机填充并打乱顺序。
pub fn generate_password(opts: &PasswordOptions) -> String {
    let classes = opts.classes();
    let len = opts.length.clamp(4, 128).max(classes.len());
    let mut out: Vec<u8> = Vec::with_capacity(len);
    for class in &classes {
        if let Some(b) = class.choose(&mut OsRng) {
            out.push(*b);
        }
    }
    let all: Vec<u8> = classes.iter().flatten().copied().collect();
    while out.len() < len {
        if let Some(b) = all.choose(&mut OsRng) {
            out.push(*b);
        } else {
            break;
        }
    }
    out.shuffle(&mut OsRng);
    String::from_utf8(out).unwrap_or_default()
}

/// 生成口令短语：词表用 BIP39 英文 2048 词，`words` 限制在 3..=12。
pub fn generate_passphrase(words: usize, separator: char, capitalize: bool) -> String {
    let words = words.clamp(3, 12);
    let list = bip39::Language::English.word_list();
    let mut picked: Vec<String> = (0..words)
        .filter_map(|_| list.choose(&mut OsRng).map(|w| w.to_string()))
        .collect();
    if capitalize {
        for word in &mut picked {
            let mut chars = word.chars();
            if let Some(first) = chars.next() {
                *word = first.to_uppercase().collect::<String>() + chars.as_str();
            }
        }
    }
    picked.join(&separator.to_string())
}

/// 随机密码的熵（bit）：`长度 × log2(字符空间)`。
pub fn password_entropy_bits(opts: &PasswordOptions) -> f64 {
    let pool = opts.alphabet_len();
    if pool == 0 {
        return 0.0;
    }
    opts.length.clamp(4, 128) as f64 * (pool as f64).log2()
}

/// 口令短语的熵（bit）：BIP39 词表每个词 11 bit。
pub fn passphrase_entropy_bits(words: usize) -> f64 {
    words.clamp(3, 12) as f64 * 11.0
}

/// 强度标签与一句建议（用于 UI 徽章）。
pub fn strength(bits: f64) -> (&'static str, &'static str) {
    if bits < 28.0 {
        ("很弱", "建议至少 12 位并混合字符类")
    } else if bits < 45.0 {
        ("弱", "再长一些，或打开符号")
    } else if bits < 64.0 {
        ("中等", "日常可用；重要账号建议 80 bit 以上")
    } else if bits < 80.0 {
        ("强", "适合大多数账号")
    } else {
        ("很强", "适合主密码 / 高价值账号")
    }
}

/// 供 UI 显示的熵描述。
pub fn entropy_label(bits: f64) -> String {
    let (label, _) = strength(bits);
    format!("{label} · {:.0} bit", bits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_has_exact_length() {
        let opts = PasswordOptions {
            length: 31,
            ..PasswordOptions::default()
        };
        assert_eq!(generate_password(&opts).chars().count(), 31);
    }

    #[test]
    fn password_contains_every_enabled_class() {
        let opts = PasswordOptions {
            length: 64,
            ..PasswordOptions::default()
        };
        let pw = generate_password(&opts);
        assert!(pw.chars().any(|c| c.is_ascii_lowercase()));
        assert!(pw.chars().any(|c| c.is_ascii_uppercase()));
        assert!(pw.chars().any(|c| c.is_ascii_digit()));
        assert!(pw.chars().any(|c| SYMBOLS.contains(c)));
    }

    #[test]
    fn disabled_classes_are_absent() {
        let opts = PasswordOptions {
            length: 48,
            digits: false,
            symbols: false,
            ..PasswordOptions::default()
        };
        let pw = generate_password(&opts);
        assert!(!pw.chars().any(|c| c.is_ascii_digit()));
        assert!(!pw.chars().any(|c| SYMBOLS.contains(c)));
    }

    #[test]
    fn ambiguous_characters_can_be_excluded() {
        let opts = PasswordOptions {
            length: 80,
            symbols: false,
            avoid_ambiguous: true,
            ..PasswordOptions::default()
        };
        let pw = generate_password(&opts);
        assert!(!pw.chars().any(|c| AMBIGUOUS.contains(c)), "{pw}");
    }

    #[test]
    fn length_is_clamped_and_never_below_class_count() {
        let opts = PasswordOptions {
            length: 1,
            ..PasswordOptions::default()
        };
        let pw = generate_password(&opts);
        assert!(pw.chars().count() >= 4);
    }

    #[test]
    fn entropy_grows_with_length_and_pool() {
        let short = PasswordOptions {
            length: 12,
            ..PasswordOptions::default()
        };
        let long = PasswordOptions {
            length: 24,
            ..PasswordOptions::default()
        };
        assert!(password_entropy_bits(&long) > password_entropy_bits(&short));
        let plain = PasswordOptions {
            length: 20,
            symbols: false,
            digits: false,
            uppercase: false,
            ..PasswordOptions::default()
        };
        let rich = PasswordOptions {
            length: 20,
            ..PasswordOptions::default()
        };
        assert!(password_entropy_bits(&rich) > password_entropy_bits(&plain));
    }

    #[test]
    fn passphrase_has_requested_word_count_and_separator() {
        let phrase = generate_passphrase(6, '-', false);
        assert_eq!(phrase.split('-').count(), 6);
        assert!(phrase.split('-').all(|w| !w.is_empty()));
    }

    #[test]
    fn passphrase_capitalization() {
        let phrase = generate_passphrase(4, ' ', true);
        for word in phrase.split(' ') {
            let first = word.chars().next().unwrap();
            assert!(first.is_uppercase(), "{phrase}");
        }
    }

    #[test]
    fn passphrase_entropy_uses_eleven_bits_per_word() {
        assert!((passphrase_entropy_bits(6) - 66.0).abs() < f64::EPSILON);
    }

    #[test]
    fn strength_labels_are_monotonic() {
        assert_eq!(strength(20.0).0, "很弱");
        assert_eq!(strength(50.0).0, "中等");
        assert_eq!(strength(70.0).0, "强");
        assert_eq!(strength(100.0).0, "很强");
    }
}