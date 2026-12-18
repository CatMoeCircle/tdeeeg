//! 由 assets/td_api.tl 重新生成 src/tdlib/api/td_api.d.rs（TDLib 声明层）。
//!
//! 声明层是生成物：build.rs 会校验它与 assets/td_api.tl 同步，手改会被构建拒绝。
//! 换 TDLib 版本或更新 schema 后运行：
//!
//!     cargo run --bin gen-td-api

#[path = "../../build_support/td_api.rs"]
#[expect(
    dead_code,
    reason = "生成器与 build.rs 共用 td_api 解析器，本 bin 只用到其中一部分 API"
)]
mod td_api_gen;

fn main() {
    let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let schema_path = manifest.join("assets/td_api.tl");
    let text = std::fs::read_to_string(&schema_path)
        .unwrap_or_else(|error| panic!("读不到 {}：{error}", schema_path.display()));
    let schema = td_api_gen::Schema::parse(&text);
    assert!(
        !schema.defs.is_empty(),
        "{} 里没有解析出任何 TL 定义",
        schema_path.display()
    );
    schema.self_check();
    let generated = schema.typed_module_rs();
    let typed_path = manifest.join("src/tdlib/api/td_api.d.rs");
    if let Some(parent) = typed_path.parent() {
        if let Err(error) = std::fs::create_dir_all(parent) {
            eprintln!("[gen-td-api] 创建 {} 失败: {error}", parent.display());
            std::process::exit(1);
        }
    }
    // 生成器是独立 bin：写盘失败打印原因并退出非零，不 panic（H12）。
    if let Err(error) = std::fs::write(&typed_path, &generated) {
        eprintln!("[gen-td-api] 写 {} 失败: {error}", typed_path.display());
        std::process::exit(1);
    }
    println!(
        "已生成 {}：TDLib {}，{} 字节",
        typed_path.display(),
        td_api_gen::SCHEMA_VERSION,
        generated.len()
    );
}
