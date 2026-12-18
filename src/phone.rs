//! 登录页手机号格式化（纯显示逻辑，不参与 TDLib 请求）。
//!
//! 用 awesome-phonenumber（libphonenumber-js）的 `getAsYouType`：输入区号 +
//! 号码时实时补空格，并从号码反推国家。Rust 侧复用 libphonenumber 的官方移植
//! `phonenumber`（whisperfish/rust-phonenumber）自带的号码元数据：完整号码直接走
//! `parse` + 国际格式（能处理国内前缀），没输完时按同一份 `numberFormat` 模板逐组
//! 补空格，这样不用自己维护国家分组表，也能区分 +1/+7 这类共享区号。

use phonenumber::metadata::{Format, Metadata, DATABASE};
use phonenumber::{parse, Mode};

/// 去掉所有非数字字符（`+`、空格、连字符、括号都丢弃）。
pub fn digits_only(text: &str) -> String {
    text.chars().filter(char::is_ascii_digit).collect()
}

/// 取国际区号：返回 (区号, 占用的数字位数)，按最短有效前缀匹配。
fn calling_code(digits: &str) -> Option<(u16, usize)> {
    for len in 1..=digits.len().min(3) {
        let Ok(code) = digits[..len].parse::<u16>() else {
            continue;
        };
        if DATABASE.by_code(&code).is_some() {
            return Some((code, len));
        }
    }
    None
}

/// 根据号码选择该区号下的地区元数据（+1/+7 等共享区号按 leading_digits 区分）。
fn meta_for(code: u16, national: &str) -> Option<&'static Metadata> {
    let metas = DATABASE.by_code(&code)?;
    let mut best: Option<(&Metadata, usize)> = None;
    for meta in &metas {
        if let Some(regex) = meta.leading_digits() {
            if let Some(found) = regex.find(national) {
                if found.start() == 0 && best.map(|(_, len)| found.end() > len).unwrap_or(true) {
                    best = Some((meta, found.end()));
                }
            }
        }
    }
    best.map(|(meta, _)| meta)
        .or_else(|| {
            metas
                .iter()
                .copied()
                .find(|meta| meta.is_main_country_for_code())
        })
        .or_else(|| metas.first().copied())
}

/// leading_digits 的具体度：命中的最长前缀；没有 leading_digits 返回 0，不匹配返回 None。
fn leading_specificity(format: &Format, national: &str) -> Option<usize> {
    if format.leading_digits().is_empty() {
        return Some(0);
    }
    let mut best = 0;
    let mut matched = false;
    for regex in format.leading_digits() {
        if let Some(found) = regex.find(national) {
            if found.start() == 0 {
                matched = true;
                best = best.max(found.end());
            }
        }
    }
    if matched {
        Some(best)
    } else {
        None
    }
}

/// 解析 `(\d{3})(\d{4})(\d{4})` 这类格式模板里的分组长度（最小、最大）。
fn group_widths(pattern: &str) -> Option<Vec<(usize, usize)>> {
    let bytes = pattern.as_bytes();
    let mut widths = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'(' {
            return None;
        }
        i += 1;
        if i + 1 >= bytes.len() || bytes[i] != b'\\' || bytes[i + 1] != b'd' {
            return None;
        }
        i += 2;
        let (min, max);
        if i < bytes.len() && bytes[i] == b'{' {
            i += 1;
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            min = pattern[start..i].parse().ok()?;
            let mut upper = min;
            if i < bytes.len() && bytes[i] == b',' {
                i += 1;
                let upper_start = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                upper = pattern[upper_start..i].parse().ok()?;
            }
            if i >= bytes.len() || bytes[i] != b'}' {
                return None;
            }
            i += 1;
            max = upper;
        } else {
            min = 1;
            max = 1;
        }
        if i >= bytes.len() || bytes[i] != b')' {
            return None;
        }
        i += 1;
        widths.push((min, max));
    }
    if widths.is_empty() {
        None
    } else {
        Some(widths)
    }
}

enum Piece {
    Literal(String),
    Group(usize),
}

/// 把 `$1 $2 $3` 拆成字面量与分组引用。
fn template_pieces(format: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut literal = String::new();
    let mut chars = format.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '$' {
            let mut number = String::new();
            while let Some(next) = chars.peek() {
                if next.is_ascii_digit() {
                    number.push(*next);
                    chars.next();
                } else {
                    break;
                }
            }
            if !number.is_empty() {
                if !literal.is_empty() {
                    pieces.push(Piece::Literal(std::mem::take(&mut literal)));
                }
                if let Ok(group) = number.parse() {
                    pieces.push(Piece::Group(group));
                }
                continue;
            }
        }
        literal.push(ch);
    }
    if !literal.is_empty() {
        pieces.push(Piece::Literal(literal));
    }
    pieces
}

/// 按模板填充数字：分到几组就填几组，后面的分组没数字时丢掉其前缀分隔符
/// （避免未输完时出现 "+86 138 " / "+1 4-" 这类尾随空格或连字符）。
fn fill(format: &str, widths: &[(usize, usize)], digits: &str) -> Option<String> {
    let total_min: usize = widths.iter().map(|(min, _)| *min).sum();
    let total_max: usize = widths.iter().map(|(_, max)| *max).sum();
    if digits.is_empty() || digits.len() > total_max {
        return None;
    }
    let complete = digits.len() >= total_min;
    let mut chunks: Vec<&str> = Vec::new();
    let mut pos = 0;
    for (index, (min, max)) in widths.iter().enumerate() {
        let remaining = digits.len() - pos;
        if remaining == 0 {
            break;
        }
        let later_min: usize = widths[index + 1..].iter().map(|(min, _)| *min).sum();
        let take = if complete {
            remaining
                .saturating_sub(later_min)
                .clamp(*min, *max)
                .min(remaining)
        } else {
            remaining.min(*max)
        };
        if take == 0 {
            break;
        }
        chunks.push(&digits[pos..pos + take]);
        pos += take;
    }

    let mut out = String::new();
    let mut pending = String::new();
    for piece in template_pieces(format) {
        match piece {
            Piece::Literal(text) => pending.push_str(&text),
            Piece::Group(index) => {
                if index == 0 {
                    break;
                }
                match chunks.get(index - 1) {
                    Some(chunk) if !chunk.is_empty() => {
                        out.push_str(&pending);
                        pending.clear();
                        out.push_str(chunk);
                    }
                    _ => break,
                }
            }
        }
    }
    Some(out)
}

/// 没输完（或号码无效）时，按元数据模板就地补分组。
fn format_partial(national: &str, meta: &Metadata) -> String {
    let formats: &[Format] = if meta.international_formats().is_empty() {
        meta.formats()
    } else {
        meta.international_formats()
    };

    // 完整匹配优先；但必须过 leading_digits，否则同长度的其它号段模板会抢先命中。
    for format in formats {
        if leading_specificity(format, national).is_none() {
            continue;
        }
        if format.pattern().is_match(national) {
            if let Some(widths) = group_widths(format.pattern().as_str()) {
                if let Some(formatted) = fill(format.format(), &widths, national) {
                    return formatted;
                }
            }
        }
    }

    // 未输完：选 leading_digits 命中且模板长度够用的最具体格式。
    let mut best: Option<(usize, &Format)> = None;
    for format in formats {
        let Some(widths) = group_widths(format.pattern().as_str()) else {
            continue;
        };
        if national.len() > widths.iter().map(|(_, max)| *max).sum::<usize>() {
            continue;
        }
        if let Some(spec) = leading_specificity(format, national) {
            if best.map(|(len, _)| spec > len).unwrap_or(true) {
                best = Some((spec, format));
            }
        }
    }
    if let Some((_, format)) = best {
        if let Some(widths) = group_widths(format.pattern().as_str()) {
            if let Some(formatted) = fill(format.format(), &widths, national) {
                return formatted;
            }
        }
    }
    national.to_string()
}

/// 纯数字 → 输入框展示文本（带 `+` 和国际分组）。空输入返回空串。
pub fn format_display(digits: &str) -> String {
    let digits = digits_only(digits);
    if digits.is_empty() {
        return String::new();
    }
    let plus = format!("+{digits}");
    if let Ok(number) = parse(None, &plus) {
        if number.is_valid() {
            return number.format().mode(Mode::International).to_string();
        }
    }
    let Some((code, len)) = calling_code(&digits) else {
        return plus;
    };
    let national = &digits[len..];
    if national.is_empty() {
        return format!("+{code}");
    }
    match meta_for(code, national) {
        Some(meta) => format!("+{code} {}", format_partial(national, meta)),
        None => plus,
    }
}

/// 纯数字 → ISO 3166-1 alpha-2（识别不出返回 None）。
pub fn detect_country(digits: &str) -> Option<String> {
    let digits = digits_only(digits);
    if digits.is_empty() {
        return None;
    }
    let plus = format!("+{digits}");
    if let Ok(number) = parse(None, &plus) {
        // 不用 number.metadata()：它只按区号取主国家。这里复用 meta_for 的
        // leading_digits 匹配，+7 这类区号能分到 KZ 等非主地区；+1 的 NANP
        // 元数据没有地区级 leading_digits，仍按主地区 US 兜底。
        let national = number.national().to_string();
        if let Some(meta) = meta_for(number.code().value(), &national) {
            return Some(meta.id().to_owned());
        }
    }
    let (code, len) = calling_code(&digits)?;
    meta_for(code, &digits[len..]).map(|meta| meta.id().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_digits_only() {
        assert_eq!(digits_only("+86 138-0013 8000"), "8613800138000");
        assert_eq!(digits_only("(010) 1234 5678"), "01012345678");
    }

    #[test]
    fn empty_input_is_empty() {
        assert_eq!(format_display(""), "");
        assert_eq!(format_display("  + "), "");
    }

    #[test]
    fn formats_chinese_number_while_typing() {
        assert_eq!(format_display("86"), "+86");
        assert_eq!(format_display("8613"), "+86 13");
        assert_eq!(format_display("861380013"), "+86 138 0013");
        assert_eq!(format_display("861380013800"), "+86 138 0013 800");
        assert_eq!(format_display("8613800138000"), "+86 138 0013 8000");
    }

    #[test]
    fn formats_shared_calling_codes() {
        assert_eq!(format_display("14155552671"), "+1 415-555-2671");
        assert_eq!(format_display("79123456789"), "+7 912 345-67-89");
        assert_eq!(format_display("819012345678"), "+81 90-1234-5678");
    }

    #[test]
    fn detects_country_from_number() {
        assert_eq!(detect_country("8613800138000").as_deref(), Some("CN"));
        assert_eq!(detect_country("14155552671").as_deref(), Some("US"));
        assert_eq!(detect_country("79123456789").as_deref(), Some("RU"));
        assert_eq!(detect_country("819012345678").as_deref(), Some("JP"));
        assert_eq!(detect_country(""), None);
    }
}
