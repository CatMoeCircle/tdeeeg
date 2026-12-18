//! TDLib 请求封装：把 typed 构造函数生成的请求收敛成 [TdRequest]。
//!
//! FFI 层（tdlib::TdLib）只认识 JSON 字符串。业务代码用 crate::tdlib::api::td_api
//! 里的构造函数拼请求：参数名、类型由 assets/td_api.tl 生成，写错在编译期报错，
//! 发出去之前不做运行期 schema 校验。
//!
//! 请求最终都会被序列化成 [TdRequest]，由 src/tdlib/queue.rs 补 @extra 后交给 tdjson。

use serde::Serialize;
use serde_json::Value;

/// 一条待发送的 TDLib 请求。
pub struct TdRequest {
    name: String,
    value: Value,
}

impl TdRequest {
    /// typed 请求：由 td_api 的构造函数生成，序列化即可。
    ///
    /// 序列化理论上只在 double 是 NaN/Infinity 时失败（TDLib 的坐标、音量都不会），
    /// 真失败时保留空对象让 TDLib 回错误，而不是让整个客户端 panic。
    pub fn from_serializable(name: &'static str, function: &impl Serialize) -> Self {
        let value = match serde_json::to_value(function) {
            Ok(value) => value,
            Err(error) => {
                eprintln!("[tdlib] 序列化请求 {name} 失败：{error}");
                Value::Null
            }
        };
        Self {
            name: name.to_owned(),
            value,
        }
    }

    /// 从已有 JSON 值构造（转发已解析的请求、测试等场景）。
    pub fn from_value(value: Value) -> Self {
        let name = value
            .get("@type")
            .and_then(Value::as_str)
            .unwrap_or("?")
            .to_owned();
        Self { name, value }
    }

    /// @type，日志、诊断用。
    pub fn name(&self) -> &str {
        &self.name
    }

    /// 请求体（队列在这里补 @extra）。
    pub fn value(&self) -> &Value {
        &self.value
    }

    pub fn value_mut(&mut self) -> &mut Value {
        &mut self.value
    }

    pub fn into_value(self) -> Value {
        self.value
    }

    /// 手动附加 @extra（直接 send、不走请求队列时用来匹配响应）。
    pub fn with_extra(mut self, extra: impl Into<String>) -> Self {
        if let Value::Object(map) = self.value_mut() {
            map.insert("@extra".to_owned(), Value::String(extra.into()));
        }
        self
    }
}

impl std::fmt::Debug for TdRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TdRequest")
            .field("name", &self.name)
            .field("value", &self.value)
            .finish()
    }
}

impl From<Value> for TdRequest {
    fn from(value: Value) -> Self {
        Self::from_value(value)
    }
}
