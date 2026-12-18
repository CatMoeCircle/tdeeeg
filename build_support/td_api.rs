//! 构建期 TDLib 类型层。
//!
//! 1. 解析 assets/td_api.tl 并自检；
//! 2. 生成 src/tdlib/api/td_api.d.rs —— 声明层（等价于 TDLib 的 .d.ts）：
//!    每个类一个枚举（serde tag = "@type"）、每个函数一个请求结构体 + 构造函数，
//!    参数名/类型全部来自 schema，写错在编译期报错；
//! 3. 扫 src 里仍保留的 "@type": "…" 字面量，不在 schema 里就让构建失败。
//!
//! 声明层只负责出站序列化：不生成 unknown 变体、没有 Default 兜底，也不做 typed
//! 入站反序列化。版本一致性由构建期字面量审查 + 启动期 TD_SCHEMA_VERSION 校验保证。
//!
//! 生成物由 build.rs 校验与 assets/td_api.tl 同步；手改会被构建拒绝。
//! 重新生成：cargo run --bin gen-td-api。

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

/// assets/td_api.tl 对应的 TDLib 版本（换 schema 时一起改）。
pub const SCHEMA_VERSION: &str = "1.8.70";

const SCALARS: &[&str] = &[
    "int32", "int53", "int64", "double", "Bool", "bool", "string", "bytes",
];

/// Rust 关键字（生成时用 r# 写法），TD 里实际只出现 type。
const RAW_KEYWORDS: &[&str] = &[
    "type", "ref", "match", "move", "box", "fn", "loop", "struct", "impl", "in", "as", "where",
    "dyn", "async", "await", "const", "static", "let", "if", "else", "while", "for", "trait",
    "enum", "mod", "pub", "mut", "unsafe", "extern", "break", "continue", "return", "yield",
    "true", "false", "use", "self", "Self", "super", "crate",
];

/// 一个字段。
#[derive(Debug, Clone)]
pub struct Field {
    pub name: String,
    pub ty: String,
    pub doc: Option<String>,
}

/// 一条构造器或函数。
#[derive(Debug, Clone)]
pub struct Def {
    pub name: String,
    pub fields: Vec<Field>,
    /// ---functions--- 之后的是函数（能 send 出去），之前的是类型（只能当值）。
    pub is_function: bool,
    /// 函数的返回类型；构造器所属的类。
    pub result: String,
    pub doc: Option<String>,
}

/// 解析后的整张 schema。
#[derive(Debug, Default)]
pub struct Schema {
    /// 按名字排序（运行期表要能二分查找）
    pub defs: Vec<Def>,
    /// 有成员构造器的类（抽象类）
    pub classes: BTreeSet<String>,
    /// 类名 → 说明
    pub class_docs: BTreeMap<String, String>,
    /// 类名 → 成员构造器名（按 schema 出现顺序）
    pub class_members: BTreeMap<String, Vec<String>>,
    /// 构造器名 → 所属类
    pub ctor_class: BTreeMap<String, String>,
    /// 所有出现过的类型名（标量 + 类 + 构造器）
    pub type_names: BTreeSet<String>,
}

fn is_scalar(ty: &str) -> bool {
    SCALARS.contains(&ty)
}

fn is_raw_keyword(name: &str) -> bool {
    RAW_KEYWORDS.contains(&name)
}

/// 字段名转 Rust 标识符（关键字写成 r#type）。
fn rust_ident(name: &str) -> String {
    if is_raw_keyword(name) {
        format!("r#{name}")
    } else {
        name.to_owned()
    }
}

/// 函数名 / 构造器名 → snake_case。
fn snake_case(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::with_capacity(chars.len() + 4);
    for (index, ch) in chars.iter().enumerate() {
        if ch.is_uppercase() {
            let previous = index.checked_sub(1).map(|i| chars[i]);
            let lower_or_digit = previous.is_some_and(|c| c.is_lowercase() || c.is_ascii_digit());
            let previous_upper = previous.is_some_and(|c| c.is_uppercase());
            let next_lower = chars.get(index + 1).is_some_and(|c| c.is_lowercase());
            if index > 0 && (lower_or_digit || (previous_upper && next_lower)) {
                out.push('_');
            }
            for lower in ch.to_lowercase() {
                out.push(lower);
            }
        } else {
            out.push(*ch);
        }
    }
    out
}

/// snake_case → PascalCase。
fn pascal_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for part in name.split('_') {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            for upper in first.to_uppercase() {
                out.push(upper);
            }
            out.push_str(chars.as_str());
        }
    }
    out
}

fn strip_optional(ty: &str) -> (&str, bool) {
    let ty = ty.trim();
    match ty.strip_suffix('?') {
        Some(inner) => (inner.trim(), true),
        None => (ty, false),
    }
}

/// 拆一层 vector；不是 vector 返回 None。
fn vector_inner(ty: &str) -> Option<&str> {
    let ty = ty.trim();
    let inner = ty.strip_prefix("vector<")?.strip_suffix('>')?;
    Some(inner.trim())
}

/// 解析出的 TL 条目：构造器名 / 字段 (名, 类型) / 返回类型。
type ParsedLine = (String, Vec<(String, String)>, String);

/// 解析一条合法 TL 条目；不是条目返回 None。
fn parse_line(line: &str) -> Option<ParsedLine> {
    let line = line.trim();
    if line.is_empty() || line.starts_with("//") {
        return None;
    }
    let line = line.trim_end_matches(';').trim();
    // 内建前奏（double ? = Double; / vector {t:Type} # [ t ] = Vector t;）不是 TL 条目
    if line.contains('{') || line.contains('#') || line.contains('[') {
        return None;
    }
    let (lhs, result) = line.rsplit_once('=')?;
    let tokens: Vec<&str> = lhs.split_whitespace().collect();
    let (name, params) = tokens.split_first()?;
    let mut fields = Vec::new();
    for param in params {
        let (field, ty) = param.split_once(':')?;
        fields.push((field.to_owned(), ty.to_owned()));
    }
    Some(((*name).to_owned(), fields, result.trim().to_owned()))
}

/// 无限拆 vector/optional，取最内层类型名。
fn innermost(ty: &str) -> &str {
    let (inner, _) = strip_optional(ty);
    match vector_inner(inner) {
        Some(vector) => innermost(vector),
        None => inner,
    }
}

/// 字段是否可空。
///
/// TDLib 的 td_api.tl 用文档约定区分指针/null（不写 \`?\` 标记），
/// 官方 JSON 文档口径：对象字段可空时说明里写 may be null / pass null / null if none。
/// 这里按文档判断；标量（int/string/bool/double）在 TDLib JSON 里不会是 null。
fn field_nullable(field: &Field) -> bool {
    let Some(doc) = &field.doc else {
        return false;
    };
    if !doc.to_ascii_lowercase().contains("null") {
        return false;
    }
    let (inner, _) = strip_optional(&field.ty);
    !is_scalar(innermost(inner))
}

/// 合并空白，文档压成一行。
fn collapse_ws(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 从 from 起找下一个文档标记（ @description / @字段名），返回空格位置。
fn next_marker(text: &str, from: usize, field_names: &[String]) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut index = from;
    while index < bytes.len() {
        if bytes[index] == b' ' && index + 2 < bytes.len() && text[index + 1..].starts_with('@') {
            let word_start = index + 2;
            let word_len = text[word_start..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .map(char::len_utf8)
                .sum::<usize>();
            let word = &text[word_start..word_start + word_len];
            if word == "description" || field_names.iter().any(|name| name == word) {
                return Some(index);
            }
        }
        index += 1;
    }
    None
}

/// 抽掉块里的 @class Name …（类说明），返回 (类名, 说明)。
fn take_class_doc(text: &mut String, field_names: &[String]) -> Option<(String, String)> {
    let class_pos = text.find("@class ")?;
    let name_start = class_pos + "@class ".len();
    let name_len = text[name_start..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .count();
    if name_len == 0 {
        return None;
    }
    let name = text[name_start..name_start + name_len].to_owned();
    let rest = &text[name_start + name_len..];
    let trimmed = rest.trim_start();
    let rest_start = text.len() - trimmed.len();
    let doc_start = match trimmed.strip_prefix("@description") {
        Some(_) => rest_start + "@description".len(),
        None => rest_start,
    };
    let end = next_marker(text, doc_start, field_names).unwrap_or(text.len());
    let doc = collapse_ws(&text[doc_start..end]);
    let tail = text[end..].to_owned();
    text.truncate(class_pos);
    text.push_str(&tail);
    *text = collapse_ws(text);
    if doc.is_empty() {
        None
    } else {
        Some((name, doc))
    }
}

/// 把文档文本拆成（构造器说明，逐字段说明）。
fn split_doc(text: &str, field_names: &[String]) -> (Option<String>, Vec<Option<String>>) {
    let mut markers: Vec<(usize, usize, usize)> = Vec::new(); // (字段下标, 空格位置, 说明起点)
    for (field_index, name) in field_names.iter().enumerate() {
        let needle = format!(" @{name}");
        let mut from = 0usize;
        while let Some(relative) = text[from..].find(&needle) {
            let position = from + relative;
            let after = position + needle.len();
            let boundary_ok = text[after..]
                .chars()
                .next()
                .map(|c| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(true);
            if boundary_ok {
                markers.push((field_index, position, after));
                break;
            }
            from = after;
        }
    }
    markers.sort_by_key(|marker| marker.1);
    let description_start = text
        .find("@description")
        .map(|pos| pos + "@description".len());
    let markers_start = markers.first().map(|marker| marker.1).unwrap_or(text.len());
    let doc = match description_start {
        Some(start) if start < markers_start => {
            let doc = collapse_ws(&text[start..markers_start]);
            if doc.is_empty() {
                None
            } else {
                Some(doc)
            }
        }
        _ => None,
    };
    let mut field_docs: Vec<Option<String>> = vec![None; field_names.len()];
    for (index, (field_index, _space, start)) in markers.iter().enumerate() {
        let end = markers
            .get(index + 1)
            .map(|next| next.1)
            .unwrap_or(text.len());
        let doc = collapse_ws(&text[*start..end]);
        if !doc.is_empty() {
            field_docs[*field_index] = Some(doc);
        }
    }
    (doc, field_docs)
}

/// 抽出的文档：类级 (文档, key) / 函数级文档 / 每个字段的文档。
type ExtractedDocs = (
    Option<(String, String)>,
    Option<String>,
    Vec<Option<String>>,
);

/// 从紧挨着定义的注释块里抽文档。
fn extract_docs(pending: &[String], field_names: &[String]) -> ExtractedDocs {
    let mut text = collapse_ws(&pending.join(" "));
    let class = take_class_doc(&mut text, field_names);
    let (doc, field_docs) = split_doc(&text, field_names);
    (class, doc, field_docs)
}

impl Schema {
    /// 解析 td_api.tl。只有 ---functions--- 这一个分区标记：
    /// 它之前的一切都是类型段（TDLib 不写 ---types---）。
    pub fn parse(text: &str) -> Self {
        let marker = "---functions---";
        let (types_part, functions_part) = match text.find(marker) {
            Some(index) => (&text[..index], &text[index + marker.len()..]),
            None => (text, ""),
        };
        let mut schema = Schema::default();
        for (part, is_function) in [(types_part, false), (functions_part, true)] {
            let mut pending: Vec<String> = Vec::new();
            for line in part.lines() {
                let trimmed = line.trim();
                if let Some(comment) = trimmed.strip_prefix("//") {
                    let comment = comment.trim();
                    if !comment.is_empty() {
                        pending.push(comment.to_owned());
                    }
                    continue;
                }
                if trimmed.is_empty() {
                    continue;
                }
                let Some((name, raw_fields, result)) = parse_line(trimmed) else {
                    pending.clear();
                    continue;
                };
                let field_names: Vec<String> =
                    raw_fields.iter().map(|(field, _)| field.clone()).collect();
                let (class, doc, field_docs) = extract_docs(&pending, &field_names);
                if let Some((class_name, class_doc)) = class {
                    schema.class_docs.insert(class_name, class_doc);
                }
                pending.clear();
                let fields = raw_fields
                    .into_iter()
                    .zip(field_docs)
                    .map(|((field, ty), doc)| Field {
                        name: field,
                        ty,
                        doc,
                    })
                    .collect();
                schema.defs.push(Def {
                    name,
                    fields,
                    is_function,
                    result,
                    doc,
                });
            }
        }
        schema
            .defs
            .sort_by(|left, right| left.name.cmp(&right.name));
        for def in &schema.defs {
            schema.type_names.insert(def.name.clone());
            if !def.is_function {
                schema.classes.insert(def.result.clone());
                schema
                    .class_members
                    .entry(def.result.clone())
                    .or_default()
                    .push(def.name.clone());
                schema
                    .ctor_class
                    .insert(def.name.clone(), def.result.clone());
            }
        }
        for scalar in SCALARS {
            schema.type_names.insert((*scalar).to_owned());
        }
        for class in &schema.classes {
            schema.type_names.insert(class.clone());
        }
        schema
    }

    /// 按名字查一条定义（defs 按名字排序）。
    pub fn find(&self, name: &str) -> Option<&Def> {
        self.defs
            .binary_search_by_key(&name, |def| def.name.as_str())
            .ok()
            .map(|index| &self.defs[index])
    }

    /// 自检：schema 本身有问题（重名、认不出的类型、不能生成的名字）直接构建失败。
    pub fn self_check(&self) {
        let mut problems: Vec<String> = Vec::new();
        let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
        for def in &self.defs {
            if seen.insert(def.name.as_str(), 1).is_some() {
                problems.push(format!("重复定义：{}", def.name));
            }
            let mut fields: BTreeSet<&str> = BTreeSet::new();
            for field in &def.fields {
                if !fields.insert(field.name.as_str()) {
                    problems.push(format!("{} 的字段 {} 重复", def.name, field.name));
                }
                let base = innermost(&field.ty);
                if !is_scalar(base)
                    && !self.classes.contains(base)
                    && !self.ctor_class.contains_key(base)
                {
                    problems.push(format!(
                        "{} 的字段 {} 类型 {} 不在 td_api.tl 里",
                        def.name, field.name, field.ty
                    ));
                }
            }
            let result = def.result.trim();
            if !is_scalar(result)
                && !result.starts_with("Vector")
                && !self.classes.contains(result)
                && !self.ctor_class.contains_key(result)
            {
                problems.push(format!(
                    "{} 的结果类型 {} 不在 td_api.tl 里",
                    def.name, result
                ));
            }
        }
        // 类名与函数生成的请求类型名不能撞车（同一个模块里平铺）
        let mut rust_names: BTreeMap<String, String> = BTreeMap::new();
        for class in &self.classes {
            if let Some(previous) = rust_names.insert(class.clone(), class.clone()) {
                problems.push(format!("类 {previous} 与 {class} 重名"));
            }
        }
        for def in self.defs.iter().filter(|def| def.is_function) {
            let struct_name = pascal_case(&snake_case(&def.name));
            if let Some(previous) = rust_names.insert(struct_name.clone(), def.name.clone()) {
                problems.push(format!(
                    "函数 {} 生成的类型 {struct_name} 与 {previous} 撞名",
                    def.name
                ));
            }
        }
        if self.ctor_class.contains_key("td_type") || rust_names.contains_key("td_type") {
            problems.push("td_api.tl 里有名为 td_type 的定义，与生成的 @type 字段撞名".to_owned());
        }
        if !problems.is_empty() {
            panic!("assets/td_api.tl 自检失败：\n  {}", problems.join("\n  "));
        }
    }

    /// 字段的 Rust 类型（vector / optional 递归）。
    fn rust_type(&self, ty: &str) -> String {
        let (inner, optional) = strip_optional(ty);
        let base = if let Some(vector) = vector_inner(inner) {
            format!("Vec<{}>", self.rust_type(vector))
        } else if is_scalar(inner) {
            match inner {
                "int32" => "i32".to_owned(),
                "int53" | "int64" => "i64".to_owned(),
                "double" => "f64".to_owned(),
                "Bool" | "bool" => "bool".to_owned(),
                "string" | "bytes" => "String".to_owned(),
                other => panic!("未知标量类型 {other}"),
            }
        } else if self.classes.contains(inner) {
            inner.to_owned()
        } else if let Some(class) = self.ctor_class.get(inner) {
            class.clone()
        } else {
            panic!("未知字段类型 {ty}");
        };
        if optional {
            format!("Option<{base}>")
        } else {
            base
        }
    }

    /// 字段的 Rust 类型（包一层 Box 打破类型递归，可空再包 Option）。
    fn field_rust_type(&self, field: &Field, boxed: bool) -> String {
        let (inner, optional_marker) = strip_optional(&field.ty);
        let mut base = self.rust_type(inner);
        if boxed {
            base = format!("Box<{base}>");
        }
        if optional_marker || field_nullable(field) {
            format!("Option<{base}>")
        } else {
            base
        }
    }

    /// 字段上的 serde 属性：只有可空字段在序列化时跳过 None。
    ///
    /// 声明层只做出站序列化，不生成 default / deserialize_with（那是入站反序列化
    /// 兜底用的）；可空判定与 field_rust_type 保持同一口径。
    fn field_serde_attrs(&self, field: &Field) -> String {
        let (_, optional_marker) = strip_optional(&field.ty);
        if optional_marker || field_nullable(field) {
            "#[serde(skip_serializing_if = \"Option::is_none\")]".to_owned()
        } else {
            String::new()
        }
    }

    /// 直接对象字段构成的类型图里，处于环上的字段需要 Box（否则 Rust 递归类型无限大小）。
    fn recursive_boxed_fields(&self) -> BTreeSet<(String, String)> {
        let mut adjacency: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut edges: Vec<(String, String, String, String)> = Vec::new();
        for def in &self.defs {
            if def.is_function {
                continue;
            }
            let Some(from) = self.ctor_class.get(&def.name) else {
                continue;
            };
            for field in &def.fields {
                let (inner, _) = strip_optional(&field.ty);
                if vector_inner(inner).is_some() {
                    continue; // Vec 自带间接，不会无限大小
                }
                let target = if self.classes.contains(inner) {
                    Some(inner.to_owned())
                } else {
                    self.ctor_class.get(inner).cloned()
                };
                let Some(target) = target else {
                    continue;
                };
                adjacency
                    .entry(from.clone())
                    .or_default()
                    .insert(target.clone());
                edges.push((from.clone(), target, def.name.clone(), field.name.clone()));
            }
        }
        let mut boxed = BTreeSet::new();
        for (from, target, ctor, field) in edges {
            if from == target || reachable(&adjacency, &target, &from) {
                boxed.insert((ctor, field));
            }
        }
        boxed
    }

    fn push_doc(out: &mut String, indent: &str, doc: &Option<String>) {
        if let Some(doc) = doc {
            let doc = doc.replace('\r', " ");
            let _ = writeln!(out, "{indent}/// {doc}");
        }
    }

    /// 生成声明层模块（等价于 td_api.d.ts）。
    pub fn typed_module_rs(&self) -> String {
        let mut out = String::with_capacity(2 << 20);
        out.push_str(
            "// @generated by build_support/td_api.rs from assets/td_api.tl — 不要手改。\n",
        );
        out.push_str("// 重新生成：cargo run --bin gen-td-api\n");
        let _ = writeln!(
            out,
            "//! TDLib JSON API 的类型声明层（等价于 TDLib 的 td_api.d.ts，TDLib {}）。\n//!\n//! - 每个类一个枚举，serde tag = \"@type\"，直接对应 TDLib JSON；\n//! - 每个函数一个 Xxx 请求结构体 + 一个 xxx(...) 构造函数：必填参数是函数入参，\n//!   选填参数用链式 setter；\n//! - 请求统一通过 TdRequest 交给 tdlib FFI 层发送。\n//!\n//! 字段名、参数类型全部来自 assets/td_api.tl，写错在编译期报错。\n//!\n//! 只做出站序列化（Rust → TDLib）：不生成 unknown 变体、没有 Default 兜底，也不做\n//! typed 入站反序列化。",
            SCHEMA_VERSION
        );
        out.push_str("#![allow(unknown_lints, non_camel_case_types, non_snake_case, dead_code)]\n");
        out.push_str("#![allow(rustdoc::broken_intra_doc_links, rustdoc::invalid_html_tags)]\n");
        // 声明层只做出站序列化（Rust → TDLib）；入站 JSON 由运行期按 @type 分派，
        // 不做 typed 反序列化，所以这里不引入 Deserialize / td_json。
        out.push_str("use serde::Serialize;\n");
        out.push_str("use super::request::TdRequest;\n\n");
        let boxed = self.recursive_boxed_fields();
        self.emit_classes(&mut out, &boxed);
        self.emit_functions(&mut out);
        out
    }

    fn emit_classes(&self, out: &mut String, boxed: &BTreeSet<(String, String)>) {
        out.push_str(
            "// ---------- 类：TDLib 所有抽象类型（每个成员构造器一个枚举变体） ----------\n\n",
        );
        for class in &self.classes {
            Self::push_doc(out, "", &self.class_docs.get(class).cloned());
            out.push_str("#[derive(Clone, Debug, Serialize)]\n");
            out.push_str("#[serde(tag = \"@type\")]\n");
            let _ = writeln!(out, "pub enum {class} {{");
            if let Some(members) = self.class_members.get(class) {
                for member in members {
                    let Some(def) = self.find(member) else {
                        continue;
                    };
                    Self::push_doc(out, "    ", &def.doc);
                    if def.fields.is_empty() {
                        let _ = writeln!(out, "    {member},");
                    } else {
                        let _ = writeln!(out, "    {member} {{");
                        for field in &def.fields {
                            Self::push_doc(out, "        ", &field.doc);
                            let attrs = self.field_serde_attrs(field);
                            if !attrs.is_empty() {
                                let _ = writeln!(out, "        {attrs}");
                            }
                            let boxed_field = boxed.contains(&(member.clone(), field.name.clone()));
                            let rust_ty = self.field_rust_type(field, boxed_field);
                            let _ =
                                writeln!(out, "        {}: {rust_ty},", rust_ident(&field.name));
                        }
                        out.push_str("    },\n");
                    }
                }
            }
            out.push_str("}\n\n");
        }
    }

    fn emit_functions(&self, out: &mut String) {
        out.push_str("// ---------- 函数：能 send 出去的 TDLib 方法 ----------\n\n");
        for def in self.defs.iter().filter(|def| def.is_function) {
            let struct_name = pascal_case(&snake_case(&def.name));
            let function_name = snake_case(&def.name);
            Self::push_doc(out, "", &def.doc);
            out.push_str("#[derive(Serialize)]\n");
            let _ = writeln!(out, "pub struct {struct_name} {{");
            out.push_str("    #[serde(rename = \"@type\")]\n");
            out.push_str("    td_type: &'static str,\n");
            for field in &def.fields {
                Self::push_doc(out, "    ", &field.doc);
                let attrs = self.field_serde_attrs(field);
                if !attrs.is_empty() {
                    let _ = writeln!(out, "    {attrs}");
                }
                let rust_ty = self.field_rust_type(field, false);
                let _ = writeln!(out, "    pub {}: {rust_ty},", rust_ident(&field.name));
            }
            out.push_str("}\n\n");

            // 构造函数：必填参数做入参，选填参数留给链式 setter
            let is_required = |field: &&Field| {
                let (_, optional_marker) = strip_optional(&field.ty);
                !optional_marker && !field_nullable(field)
            };
            let required: Vec<&Field> = def.fields.iter().filter(is_required).collect();
            let params = required
                .iter()
                .map(|field| format!("{}: {}", rust_ident(&field.name), self.rust_type(&field.ty)))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(out, "pub fn {function_name}({params}) -> {struct_name} {{");
            let _ = writeln!(out, "    {struct_name} {{");
            let _ = writeln!(out, "        td_type: \"{}\",", def.name);
            for field in &def.fields {
                let name = rust_ident(&field.name);
                if is_required(&field) {
                    let _ = writeln!(out, "        {name},");
                } else {
                    let _ = writeln!(out, "        {name}: None,");
                }
            }
            out.push_str("    }\n}\n\n");

            let optional_fields: Vec<&Field> = def
                .fields
                .iter()
                .filter(|field| !is_required(field))
                .collect();
            let _ = writeln!(out, "impl {struct_name} {{");
            // 直接 send（不走请求队列）时用于匹配响应；队列本身会补 @extra。
            out.push_str(
                "    /// 附加 @extra（直接 send 时用于匹配响应；走请求队列时会覆盖成队列 key）。\n",
            );
            out.push_str("    pub fn with_extra(self, extra: &str) -> TdRequest {\n        TdRequest::from(self).with_extra(extra)\n    }\n");
            if !optional_fields.is_empty() {
                for field in optional_fields {
                    let name = rust_ident(&field.name);
                    let (inner, _) = strip_optional(&field.ty);
                    let value_ty = self.rust_type(inner);
                    let _ = writeln!(
                        out,
                        "    /// 选填参数 {}:{}（不设置时按 TDLib 默认值处理）。",
                        field.name, field.ty
                    );
                    out.push_str("    #[must_use]\n");
                    let _ = writeln!(
                        out,
                        "    pub fn {name}(mut self, value: {value_ty}) -> Self {{\n        self.{name} = Some(value);\n        self\n    }}"
                    );
                }
            }
            out.push_str("}\n\n");

            let _ = writeln!(out, "impl From<{struct_name}> for TdRequest {{");
            let _ = writeln!(
                out,
                "    fn from(function: {struct_name}) -> Self {{\n        TdRequest::from_serializable(\"{}\", &function)\n    }}",
                def.name
            );
            out.push_str("}\n\n");
        }
    }
}

/// 有向图可达性（判断字段是否落在类型环上）。
fn reachable(adjacency: &BTreeMap<String, BTreeSet<String>>, from: &str, to: &str) -> bool {
    let mut stack = vec![from.to_owned()];
    let mut seen: BTreeSet<String> = BTreeSet::new();
    while let Some(node) = stack.pop() {
        if node == to {
            return true;
        }
        if !seen.insert(node.clone()) {
            continue;
        }
        if let Some(next) = adjacency.get(&node) {
            stack.extend(next.iter().cloned());
        }
    }
    false
}

// ---------- 源码里的 @type 字面量审查 ----------

/// 扫一个目录下所有 .rs 里非测试代码的 "@type": "X" 字面量。
fn scan_type_literals(root: &Path, mut visit: impl FnMut(&Path, usize, &str)) {
    let mut files = Vec::new();
    collect_rs(root, &mut files);
    for path in files {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        // 测试模块里的 @type 是故意写错的（用来验证校验器），不参与审查。
        let mut in_tests = false;
        let mut test_depth: i32 = 0;
        for (index, line) in text.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.starts_with("#[cfg(test)]") {
                in_tests = true;
                test_depth = 0;
                continue;
            }
            if in_tests {
                test_depth += line.matches('{').count() as i32;

                test_depth -= line.matches('}').count() as i32;
                if test_depth <= 0 && trimmed.starts_with('}') {
                    in_tests = false;
                }
                continue;
            }
            let mut rest = line;
            while let Some(start) = rest.find("\"@type\"") {
                let after = &rest[start + "\"@type\"".len()..];
                let Some(colon) = after.find(':') else { break };
                let after = &after[colon + 1..];
                let Some(open) = after.find('"') else { break };
                let after = &after[open + 1..];
                let Some(close) = after.find('"') else { break };
                let literal = &after[..close];
                rest = &after[close + 1..];
                // "a" / "x" 这类单字符是测试占位，不是 TDLib 类型
                if literal.chars().count() <= 1 {
                    continue;
                }
                visit(&path, index + 1, literal);
            }
        }
    }
}

/// 扫一个目录下所有 .rs：所有 "@type": "X" 字面量都必须在 schema 里。
/// 返回问题列表（空 = 全部认识）。
pub fn check_type_literals(root: &Path, schema: &Schema) -> Vec<String> {
    let mut problems = Vec::new();
    scan_type_literals(root, |path, line, literal| {
        if schema.type_names.contains(literal) {
            return;
        }
        let hint = nearest(schema.type_names.iter().map(String::as_str), literal);
        let hint = match hint {
            Some(best) => format!("（最接近：{best}）"),
            None => String::new(),
        };
        problems.push(format!(
            "{}:{}: @type = {literal} 不在 td_api.tl 里{hint}",
            path.display(),
            line
        ));
    });
    problems
}

/// 迁移进度：还剩多少处非测试的 "@type" 字面量（按文件计数，降序）。
pub fn count_type_literals(root: &Path) -> Vec<(String, usize)> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    scan_type_literals(root, |path, _line, _literal| {
        *counts
            .entry(
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
            )
            .or_insert(0) += 1;
    });
    let mut counts: Vec<(String, usize)> = counts.into_iter().collect();
    counts.sort_by_key(|entry| std::cmp::Reverse(entry.1));
    counts
}

fn collect_rs(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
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

fn nearest<'a>(candidates: impl Iterator<Item = &'a str>, target: &str) -> Option<&'a str> {
    candidates
        .map(|candidate| (edit_distance(candidate, target), candidate))
        .min_by_key(|(distance, _)| *distance)
        .filter(|(distance, _)| *distance <= 6)
        .map(|(_, candidate)| candidate)
}
