//! TDLib 的 TL 类型层。
//!
//! ## 声明层（唯一路径）
//!
//! assets/td_api.tl 由 build_support/td_api.rs 生成 [td_api]（td_api.d.rs，
//! 等价于 TDLib 的 .d.ts）：每个类一个 serde 枚举、每个函数一个请求结构体 + 构造函数，
//! 字段名、类型、可空性全部来自 schema，**写错在编译期报错**。
//!
//! - 出站：业务代码用 typed 构造函数拼请求，收敛成 TdRequest（见 [request]）；
//! - 入站：update / 响应就是 serde_json::Value，由 src/store/ 按需取值，
//!   这一层不做运行期解析，也不做形状校验。
//!
//! ## 为什么需要这一层
//!
//! 客户端和 TDLib 说话只靠 JSON（td_json_client_send）：字段名写错、枚举构造器改名、
//! 成员类型对不上，编译期一点提示都没有，只有运行时 TDLib 回 400: Unknown class，
//! 而且往往要登录真账号才暴露。本项目就踩过：getStarTransactions 的 direction
//! 写成了不存在的 starTransactionDirectionIncoming（正确是 transactionDirectionIncoming）。
//!
//! ## 两道构建期闸门
//!
//! 运行期没有 schema 校验、也没有「纠正笔误」的兜底；正确性只在构建期与启动期保证：
//!
//! | 时机 | 机制 | 表现 |
//! |------|------|------|
//! | 构建期（build.rs） | 解析 assets/td_api.tl 生成 [td_api]，并校验生成层与 schema 同步 | 不同步时**构建失败** |
//! | 构建期（build.rs） | 扫 src 里所有 @type 字面量 | 字面量不在 td_api.tl 里时**构建失败**，报出文件、行号和最接近的正确名字 |
//!
//! ## 版本一致性
//!
//! 声明层跟随 assets/td_api.tl 在构建期固定；客户端与运行期 TDLib 库是否同一版本由
//! 启动期 getOption("version") 校验（见启动流程），不在请求路径上做运行期修补。

pub mod request;

/// TDLib JSON API 的声明层（等价于 .d.ts）：
/// 每个类一个枚举、每个函数一个请求结构体 + 构造函数。
#[path = "td_api.d.rs"]
pub mod td_api;

pub use request::TdRequest;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn typed_request_serializes_type_tag_and_omits_none() {
        let request = TdRequest::from(td_api::set_authentication_phone_number(
            "+10000000000".to_owned(),
        ));
        assert_eq!(
            request.value()["@type"],
            json!("setAuthenticationPhoneNumber")
        );
        assert_eq!(request.value()["phone_number"], json!("+10000000000"));
        // 可空字段没设置时不写进 JSON（TDLib 按默认/null 处理）。
        assert!(request.value().get("settings").is_none());
    }
}
