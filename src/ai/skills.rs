//! 技能 Markdown：扫描数据目录 `<data>/skills`，解析 frontmatter 的 name / description。
//!
//! 约定（与常见 Agent 技能格式一致，不引入额外依赖）：
//! - 根目录下的每个 `*.md` 是一个技能；
//! - 子目录里放 `SKILL.md` 作为一个技能，其余 `.md` 视为技能附件，不单独列出；
//! - frontmatter 用 `---` 包住，支持 `name` / `description` 两个字段（含简单多行块）；
//! - 没有 frontmatter 时，名字取文件名或目录名，说明取正文第一行。
//!
//! 这里只做纯文件解析，不依赖 App / TDLib / UI；引擎通过 `load_skill` 按需读全文，
//! 系统提示里只列名字与说明，避免把技能正文全部塞进每一轮上下文。

use std::path::{Path, PathBuf};

/// 扫描结果里的一条技能（设置页展示 / 引擎提示用）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillInfo {
    pub name: String,
    pub description: String,
    pub path: String,
}

/// 发起一轮时传给引擎的已启用技能。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillConfig {
    pub name: String,
    pub description: String,
    pub path: String,
}

impl SkillInfo {
    pub fn config(&self) -> SkillConfig {
        SkillConfig {
            name: self.name.clone(),
            description: self.description.clone(),
            path: self.path.clone(),
        }
    }
}

/// 把用户选中的 Markdown 文件导入技能目录的结果。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImportOutcome {
    pub imported: usize,
    pub skipped: usize,
}

/// 单个技能正文读取上限：防止误放巨大的 Markdown 把上下文撑爆。
const MAX_SKILL_BYTES: u64 = 1024 * 1024;

/// 文件名是否以 `.md` 结尾（大小写不敏感）。
pub fn is_markdown_file_name(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("md"))
        .unwrap_or(false)
}

/// 导入用户通过平台文件选择器选中的 Markdown 文件。
///
/// 目标文件名用技能自己的名字（frontmatter `name`；没有时用文件名 / `SKILL.md` 的父目录名），
/// 避免多个 `SKILL.md` 在技能目录里互相覆盖。同名技能视为更新，直接覆盖目标文件。
pub fn import_files(paths: &[PathBuf], dest_dir: &Path) -> Result<ImportOutcome, String> {
    std::fs::create_dir_all(dest_dir).map_err(|e| format!("创建技能目录失败：{e}"))?;
    let mut outcome = ImportOutcome::default();
    for path in paths {
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            outcome.skipped += 1;
            continue;
        };
        if !is_markdown_file_name(file_name) {
            outcome.skipped += 1;
            continue;
        }
        let meta = match std::fs::metadata(path) {
            Ok(meta) => meta,
            Err(_) => {
                outcome.skipped += 1;
                continue;
            }
        };
        if !meta.is_file() || meta.len() > MAX_SKILL_BYTES {
            outcome.skipped += 1;
            continue;
        }
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(_) => {
                outcome.skipped += 1;
                continue;
            }
        };
        let Ok(text) = std::str::from_utf8(&bytes) else {
            outcome.skipped += 1;
            continue;
        };
        if text.trim().is_empty() {
            outcome.skipped += 1;
            continue;
        }
        let fallback = skill_fallback_name(path, file_name);
        let parsed = parse_markdown(text, &fallback);
        let stem = sanitize_file_stem(&parsed.name);
        let dest = dest_dir.join(format!("{stem}.md"));
        let tmp = dest_dir.join(format!(".{stem}.{}.tmp", std::process::id()));
        if std::fs::write(&tmp, &bytes).is_err() {
            let _ = std::fs::remove_file(&tmp);
            outcome.skipped += 1;
            continue;
        }
        if std::fs::rename(&tmp, &dest).is_err() {
            // Windows 的 rename 不能覆盖已存在文件：先删旧文件再试一次。
            let _ = std::fs::remove_file(&dest);
            if std::fs::rename(&tmp, &dest).is_err() {
                let _ = std::fs::remove_file(&tmp);
                outcome.skipped += 1;
                continue;
            }
        }
        outcome.imported += 1;
    }
    Ok(outcome)
}

fn skill_fallback_name(path: &Path, file_name: &str) -> String {
    let stem = path
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    if stem.eq_ignore_ascii_case("skill") {
        path.parent()
            .and_then(|parent| parent.file_name())
            .and_then(|name| name.to_str())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or(file_name)
            .to_string()
    } else if stem.trim().is_empty() {
        file_name
            .strip_suffix(".md")
            .or_else(|| file_name.strip_suffix(".MD"))
            .unwrap_or(file_name)
            .to_string()
    } else {
        stem.to_string()
    }
}

fn sanitize_file_stem(name: &str) -> String {
    let mut out = String::new();
    for ch in name.trim().chars() {
        if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    let trimmed = out.trim().trim_matches('.').trim();
    let mut out = if trimmed.is_empty() {
        "skill".to_string()
    } else {
        trimmed.chars().take(80).collect()
    };
    let upper = out.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    ) {
        out.insert(0, '_');
    }
    out
}

/// 扫描技能目录（不存在 / 不可读都返回空，不 panic）。
pub fn scan_dir(dir: &Path) -> Vec<SkillInfo> {
    let mut out: Vec<SkillInfo> = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .collect();
    paths.sort();

    for path in paths {
        let fallback = if path.is_dir() {
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_string()
        } else {
            path.file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_string()
        };
        let file = if path.is_dir() {
            match find_skill_md(&path) {
                Some(file) => file,
                None => continue,
            }
        } else {
            let is_markdown = path
                .file_name()
                .and_then(|name| name.to_str())
                .map(is_markdown_file_name)
                .unwrap_or(false);
            if !is_markdown {
                continue;
            }
            path.clone()
        };
        let Some(skill) = parse_skill_file(&file, &fallback) else {
            continue;
        };
        if skill.name.trim().is_empty() {
            continue;
        }
        // 同名只保留先扫描到的一个，避免 load_skill 按名字取到不确定的文件。
        if out.iter().any(|existing| existing.name == skill.name) {
            eprintln!("[skills] 忽略重名技能：{}（{}）", skill.name, skill.path);
            continue;
        }
        out.push(skill);
    }
    out
}

/// 子目录里的 `SKILL.md`（大小写不敏感，只找直接子文件，不递归）。
fn find_skill_md(dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut found: Option<PathBuf> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        let is_file = path.is_file();
        let is_skill_md = path
            .file_name()
            .and_then(|name| name.to_str())
            .map(|name| name.eq_ignore_ascii_case("SKILL.md"))
            .unwrap_or(false);
        if is_file && is_skill_md {
            found = Some(path);
            break;
        }
    }
    found
}

fn parse_skill_file(path: &Path, fallback_name: &str) -> Option<SkillInfo> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > MAX_SKILL_BYTES {
        eprintln!("[skills] 忽略过大的技能文件：{}", path.display());
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    let parsed = parse_markdown(&text, fallback_name);
    Some(SkillInfo {
        name: parsed.name,
        description: parsed.description,
        path: path.to_string_lossy().into_owned(),
    })
}

/// 解析出的技能头与正文。
#[derive(Debug, Clone, Default)]
pub struct ParsedSkill {
    pub name: String,
    pub description: String,
    pub body: String,
}

/// 解析一份技能 Markdown：frontmatter（若有）+ 正文。
pub fn parse_markdown(text: &str, fallback_name: &str) -> ParsedSkill {
    let (fields, body) = split_frontmatter(text);
    let mut name = fields
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("name"))
        .map(|(_, value)| value.trim().to_string())
        .unwrap_or_default();
    let mut description = fields
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("description"))
        .map(|(_, value)| value.trim().to_string())
        .unwrap_or_default();
    if name.is_empty() {
        name = fallback_name.trim().to_string();
    }
    if description.is_empty() {
        description = first_body_line(body);
    }
    ParsedSkill {
        name,
        description: truncate_chars(&description, 240),
        body: body.to_string(),
    }
}

/// 读取技能全文（去掉 frontmatter）；返回给模型的正文。
pub fn load_skill_body(path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("读取技能文件失败：{e}"))?;
    if meta.len() > MAX_SKILL_BYTES {
        return Err("技能文件过大（超过 1 MB）".to_string());
    }
    let text = std::fs::read_to_string(path).map_err(|e| format!("读取技能文件失败：{e}"))?;
    let (_, body) = split_frontmatter(&text);
    let body = body.trim();
    if body.is_empty() {
        return Err("技能文件没有正文".to_string());
    }
    Ok(body.to_string())
}

/// 拆出 frontmatter 的 key/value 表和正文；没有合法 frontmatter 时整篇都是正文。
fn split_frontmatter(text: &str) -> (Vec<(String, String)>, &str) {
    let normalized_start = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Some(after_open) = normalized_start.strip_prefix("---") else {
        return (Vec::new(), text);
    };
    // 开头的 --- 必须独占一行（允许行尾空白）。
    let Some(first_newline) = after_open.find('\n') else {
        return (Vec::new(), text);
    };
    if !after_open[..first_newline].trim().is_empty() {
        return (Vec::new(), text);
    }
    let rest = &after_open[first_newline + 1..];
    let mut offset = 0usize;
    let mut fields: Vec<(String, String)> = Vec::new();
    let mut block_key: Option<String> = None;
    let mut block_lines: Vec<String> = Vec::new();
    let mut closed = false;

    for line in rest.split_inclusive('\n') {
        let raw = line.trim_end_matches(['\r', '\n']);
        if raw.trim() == "---" || raw.trim() == "..." {
            offset += line.len();
            closed = true;
            if let Some(key) = block_key.take() {
                fields.push((key, block_lines.join(" ").trim().to_string()));
            }
            break;
        }
        // 缩进行：属于上一个 `key: |` / `key: >` 块。
        if raw.starts_with(' ') || raw.starts_with('\t') {
            if block_key.is_some() {
                block_lines.push(raw.trim().to_string());
            }
            offset += line.len();
            continue;
        }
        // 新 key 之前，先把上一个块收掉。
        if let Some(key) = block_key.take() {
            fields.push((key, block_lines.join(" ").trim().to_string()));
            block_lines.clear();
        }
        if raw.trim().is_empty() || raw.trim_start().starts_with('#') {
            offset += line.len();
            continue;
        }
        let Some((key, value)) = raw.split_once(':') else {
            offset += line.len();
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        if key.is_empty() {
            offset += line.len();
            continue;
        }
        if matches!(value, "|" | ">" | "|-" | ">-" | "|+" | ">+") {
            block_key = Some(key.to_string());
            block_lines.clear();
        } else {
            fields.push((key.to_string(), unquote(value)));
        }
        offset += line.len();
    }
    if !closed {
        return (Vec::new(), text);
    }
    // 前面逐行累加的 offset 正好是 frontmatter 结束位置。
    let body = rest.get(offset..).unwrap_or("");
    (fields, body)
}

fn unquote(value: &str) -> String {
    let value = value.trim();
    if value.len() >= 2
        && ((value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\'')))
    {
        value[1..value.len() - 1]
            .replace("\\\"", "\"")
            .replace("\\'", "'")
    } else {
        value.to_string()
    }
}

fn first_body_line(body: &str) -> String {
    for line in body.lines() {
        let line = line.trim().trim_start_matches('#').trim();
        if !line.is_empty() {
            return truncate_chars(line, 240);
        }
    }
    String::new()
}

fn truncate_chars(text: &str, max: usize) -> String {
    let mut out = String::new();
    for (index, ch) in text.chars().enumerate() {
        if index >= max {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_frontmatter_name_and_description() {
        let text = "---\nname: code-review\ndescription: \"Review pull requests\"\n---\n# Steps\nRead the diff.\n";
        let parsed = parse_markdown(text, "fallback");
        assert_eq!(parsed.name, "code-review");
        assert_eq!(parsed.description, "Review pull requests");
        assert_eq!(parsed.body.trim(), "# Steps\nRead the diff.");
    }

    #[test]
    fn supports_block_description_and_fallbacks() {
        let text = "---\nname: helper\ndescription: >\n  First line\n  second line\n---\nBody";
        let parsed = parse_markdown(text, "fallback");
        assert_eq!(parsed.name, "helper");
        assert_eq!(parsed.description, "First line second line");
        assert_eq!(parsed.body, "Body");

        let plain = "# Title\n\nSome description\nmore";
        let parsed = parse_markdown(plain, "file-name");
        assert_eq!(parsed.name, "file-name");
        assert_eq!(parsed.description, "Title");
        assert_eq!(parsed.body, plain);
    }

    #[test]
    fn ignores_unterminated_frontmatter() {
        let text = "---\nname: broken\n# no closing";
        let parsed = parse_markdown(text, "fallback");
        assert_eq!(parsed.name, "fallback");
        assert_eq!(parsed.body, text);
    }

    #[test]
    fn scans_markdown_files_and_skill_dirs() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-tmp")
            .join(format!(
                "tdeeeg_skill_scan_{}_{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("review")).expect("mkdir");
        std::fs::write(
            root.join("solo.md"),
            "---\nname: solo\ndescription: Single file skill\n---\nbody",
        )
        .expect("write");
        std::fs::write(
            root.join("review").join("SKILL.md"),
            "---\nname: review\ndescription: Review skill\n---\nbody",
        )
        .expect("write");
        std::fs::write(root.join("review").join("extra.md"), "ignored").expect("write");
        let skills = scan_dir(&root);
        let names: Vec<&str> = skills.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["review", "solo"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn imports_markdown_files_by_skill_name() {
        let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-tmp")
            .join(format!(
                "tdeeeg_skill_import_{}_{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("src");
        let dest = base.join("skills");
        std::fs::create_dir_all(src.join("folder")).expect("mkdir src");
        let skill = src.join("folder").join("SKILL.md");
        std::fs::write(
            &skill,
            "---\nname: code-review\ndescription: Review changes\n---\nbody",
        )
        .expect("write skill");
        let text = src.join("notes.txt");
        std::fs::write(&text, "not markdown").expect("write txt");
        let invalid = src.join("bad.md");
        std::fs::write(&invalid, [0xff, 0xfe]).expect("write invalid");

        let outcome = import_files(&[skill.clone(), text, invalid], &dest).expect("import");
        assert_eq!(outcome.imported, 1);
        assert_eq!(outcome.skipped, 2);
        let dest_file = dest.join("code-review.md");
        assert!(dest_file.is_file());
        assert!(std::fs::read_to_string(&dest_file)
            .expect("read dest")
            .contains("Review changes"));
        assert!(scan_dir(&dest)
            .iter()
            .any(|item| item.name == "code-review"));

        // 同名技能再次导入 = 覆盖更新，不产生重复文件。
        std::fs::write(
            &skill,
            "---\nname: code-review\ndescription: Updated\n---\nnew body",
        )
        .expect("update skill");
        let outcome = import_files(&[skill], &dest).expect("re-import");
        assert_eq!(outcome.imported, 1);
        assert_eq!(outcome.skipped, 0);
        assert!(std::fs::read_to_string(&dest_file)
            .expect("read dest")
            .contains("Updated"));
        let _ = std::fs::remove_dir_all(&base);
    }
}
