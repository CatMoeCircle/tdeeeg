//! 构建期字段名 lint 报告工具（report-only）。
//!
//! 声明层去掉运行期兜底之后，JSON 字段名写错只能靠构建期发现。这个 bin 复用
//! 生成器（src/bin/gen-td-api.rs）的 schema 解析器：把 assets/td_api.tl 里所有
//! 构造器的字段名收成一张集合，再扫 src/store 与 src/tdlib 里的三种字面量写法：
//!
//! - `.get("key")`
//! - `["key"]`
//! - `.pointer("/a/b")`（每个路径段都当字段名）
//!
//! 空键、`@type` 一类以 @ 开头的键、URL（含 ://）、含空白或 * 的键跳过。
//! 不在字段名集合里的键会打印 `文件:行: 键（最接近：xxx）`，最近名字用 Levenshtein。
//! 默认只报告（exit 0）；带 `--fail` 时发现未知键 exit 1，便于接进 CI。
//!
//! 运行：`cargo run --bin lint-td-keys` / `cargo run --bin lint-td-keys -- --fail`

#[path = "../../build_support/td_api.rs"]
#[expect(
    dead_code,
    reason = "复用生成器的 schema 解析器，本 bin 只用到其中一部分 API"
)]
mod td_api_gen;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// 扫描范围（相对仓库根）。
const SCAN_ROOTS: &[&str] = &["src/store", "src/tdlib"];

/// 生成产物：字段名直接来自 schema，不参与 lint。
const SKIP_FILES: &[&str] = &["src/tdlib/api/td_api.d.rs"];

/// 最近名字的距离阈值（与生成器里的 @type 审查保持一致）。
const NEAREST_LIMIT: usize = 6;

/// 字符串字面量的引号（三种写法都以它开头）。
const QUOTE: char = '"';

/// 带函数名的两种写法各自的起始记号（索引写法在 index_keys 里按 [ 加引号判断）。
const GET_OPENER: &str = ".get(";
const POINTER_OPENER: &str = ".pointer(";

fn main() {
    let fail_on_unknown = std::env::args().skip(1).any(|arg| arg == "--fail");
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let schema_path = manifest.join("assets/td_api.tl");
    let text = match std::fs::read_to_string(&schema_path) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("[lint-td-keys] 读不到 {}：{error}", schema_path.display());
            std::process::exit(1);
        }
    };
    let schema = td_api_gen::Schema::parse(&text);
    if schema.defs.is_empty() {
        eprintln!(
            "[lint-td-keys] {} 里没有解析出任何 TL 定义",
            schema_path.display()
        );
        std::process::exit(1);
    }
    schema.self_check();
    let fields: BTreeSet<&str> = schema
        .defs
        .iter()
        .flat_map(|def| def.fields.iter().map(|field| field.name.as_str()))
        .collect();

    let mut paths: Vec<PathBuf> = Vec::new();
    for &root in SCAN_ROOTS {
        collect_rs(&manifest.join(root), &mut paths);
    }
    paths.sort();
    paths.dedup();

    let mut scanned = 0usize;
    let mut accesses = 0usize;
    let mut problems: Vec<String> = Vec::new();
    for path in &paths {
        let Some(relative) = relative_slash(&manifest, path) else {
            continue;
        };
        if SKIP_FILES.contains(&relative.as_str()) {
            continue;
        }
        // src/tdlib/api/schema.rs 之类可能已经被删掉：读不到就跳过。
        let Ok(source) = std::fs::read_to_string(path) else {
            continue;
        };
        scanned += 1;
        for (index, line) in source.lines().enumerate() {
            for key in line_keys(line) {
                if !usable_key(key) {
                    continue;
                }
                accesses += 1;
                if fields.contains(key) {
                    continue;
                }
                let hint = match nearest(fields.iter().copied(), key) {
                    Some(best) => format!("（最接近：{best}）"),
                    None => String::new(),
                };
                problems.push(format!("{}:{}: {key}{hint}", relative, index + 1));
            }
        }
    }

    for problem in &problems {
        println!("{problem}");
    }
    if problems.is_empty() {
        println!("所有键都在 assets/td_api.tl 的字段名里。");
    }
    println!(
        "扫描 {scanned} 个文件，{accesses} 处键访问，未知 {} 个",
        problems.len()
    );
    if fail_on_unknown && !problems.is_empty() {
        eprintln!("[lint-td-keys] 发现 schema 之外的字段名，按 --fail 退出");
        std::process::exit(1);
    }
}

/// 取一行里三种写法引号内的键；`.pointer` 的路径按 / 拆成段。
fn line_keys(line: &str) -> Vec<&str> {
    let mut keys: Vec<&str> = Vec::new();
    keys.extend(quoted_keys(line, GET_OPENER));
    keys.extend(index_keys(line));
    for path in quoted_keys(line, POINTER_OPENER) {
        keys.extend(path.split('/').filter(|segment| !segment.is_empty()));
    }
    keys
}

/// `opener` 之后必须紧跟字符串字面量；返回每个字面量的内容。
fn quoted_keys<'a>(line: &'a str, opener: &str) -> Vec<&'a str> {
    let mut keys = Vec::new();
    let mut rest = line;
    while let Some(position) = rest.find(opener) {
        let after = &rest[position + opener.len()..];
        // 不是紧跟引号（例如 .get(&name) 这种动态取值）就不是字段名字面量。
        let Some(tail) = after.strip_prefix(QUOTE) else {
            rest = after;
            continue;
        };
        let Some(close) = tail.find(QUOTE) else {
            break;
        };
        keys.push(&tail[..close]);
        rest = &tail[close + 1..];
    }
    keys
}

/// `["key"]`：方括号紧跟字符串字面量。
fn index_keys(line: &str) -> Vec<&str> {
    let mut keys = Vec::new();
    let mut rest = line;
    while let Some(position) = rest.find('[') {
        let after = &rest[position + 1..];
        // 方括号后面不是字符串字面量（例如 arr[0]）就不是字段名。
        let Some(tail) = after.strip_prefix(QUOTE) else {
            rest = after;
            continue;
        };
        let Some(close) = tail.find(QUOTE) else {
            break;
        };
        keys.push(&tail[..close]);
        rest = &tail[close + 1..];
    }
    keys
}

/// 过滤掉显然不是字段名的键：空、@type、URL、含空白或通配符。
fn usable_key(key: &str) -> bool {
    if key.is_empty() || key.starts_with('@') || key.contains("://") {
        return false;
    }
    !key.chars().any(|ch| ch.is_whitespace() || ch == '*')
}

/// 递归收集目录下的 .rs。
fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rs(&path, out);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

/// 相对仓库根的路径，分隔符统一成 /（报告里跨平台可读）。
fn relative_slash(manifest: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(manifest).ok()?;
    Some(relative.to_string_lossy().replace('\\', "/"))
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            cur[j + 1] = (prev[j] + cost).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// 距离阈值内的最近名字（超出阈值当作没有候选）。
fn nearest<'a>(candidates: impl Iterator<Item = &'a str>, target: &str) -> Option<&'a str> {
    candidates
        .map(|candidate| (edit_distance(candidate, target), candidate))
        .min_by_key(|(distance, _)| *distance)
        .filter(|(distance, _)| *distance <= NEAREST_LIMIT)
        .map(|(_, candidate)| candidate)
}
