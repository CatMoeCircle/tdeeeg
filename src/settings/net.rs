//! 网络代理 / 翻译 / 高级（系统）/ 开发者选项的扩展状态。
//!
//! 本文件由对应设置页子模块独占维护：页面需要的新选项状态都加在这里，
//! 不要改 `src/settings/mod.rs`（那边只挂一个字段）。

use super::ProxyEntry;

/// 代理列表条目（getProxies 结构 + 本地新增字段）。
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ProxyRow {
    /// TDLib addedProxy.id（0 = 尚未提交的本地草稿）。
    #[serde(default)]
    pub id: i32,
    /// 服务器地址
    pub server: String,
    /// 0 = SOCKS5，1 = HTTP，2 = MTProto，3 = Web
    pub kind: usize,
    pub port: String,
    /// Web（TDLib 1.8.69）relay 基础路径
    pub path: String,
    /// MTProto / Web 密文
    pub secret: String,
    pub username: String,
    pub password: String,
    pub comment: String,
    /// 服务端是否启用
    pub enabled: bool,
}

impl ProxyRow {
    pub fn kind_label(&self) -> &'static str {
        NetExtra::proxy_types()
            .get(self.kind)
            .copied()
            .unwrap_or("SOCKS5")
    }
}

#[derive(Debug, Clone, Default)]
pub struct DevUpdate {
    pub kind: String,
    pub time: String,
    pub preview: String,
    pub raw: String,
}

/// 网络代理 / 翻译 / 高级（系统）/ 开发者选项扩展状态。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct NetExtra {
    /// 首次进入页面时是否已灌入 mock 列表
    pub seeded: bool,

    // ── 网络和代理 ──
    /// 代理模式：0 跟随系统 / 1 始终系统 / 2 禁用 / 3 代理列表
    pub proxy_mode: usize,
    /// 当前选中的代理（proxies 下标）
    pub selected_proxy: Option<usize>,
    #[serde(skip)]
    pub proxies: Vec<ProxyRow>,
    /// 行内「添加代理」表单是否展开（仅界面状态，不持久化）
    #[serde(skip)]
    pub form_open: bool,
    #[serde(skip)]
    pub form_path: String,
    #[serde(skip)]
    pub form_secret: String,
    #[serde(skip)]
    pub form_comment: String,
    #[serde(skip)]
    pub form_enable: bool,
    // ── 翻译 ──
    /// 不翻译的语言（target_langs 下标）
    pub do_not_translate: Vec<usize>,
    pub show_translate_button: bool,
    /// 单条消息翻译提供方：0 Telegram / 3 AI
    pub provider_message: usize,
    /// 聊天全部翻译提供方
    pub provider_chat: usize,
    /// AI 翻译供应商 / 模型下标
    pub ai_provider: usize,
    pub ai_model: usize,

    // ── 高级（系统）──
    pub custom_api: bool,
    pub background_efficiency: bool,

    // ── 开发者选项（H8：只在 debug 构建存在，release 不编译这些字段与消费点）──
    #[cfg(debug_assertions)]
    pub dev_log_updates: bool,
    /// 右键菜单显示「复制原始 JSON」调试项。
    #[cfg(debug_assertions)]
    pub dev_copy_json: bool,
    /// 给没走到任何语言包的文案画标记 + 右下角汇总面板（见 `i18n::debug`）。
    #[cfg(debug_assertions)]
    pub dev_i18n_marker: bool,
    /// 最近 update 缓存 / 调试输入输出：运行时数据，不持久化
    #[cfg(debug_assertions)]
    #[serde(skip)]
    pub dev_updates: Vec<DevUpdate>,
    #[cfg(debug_assertions)]
    #[serde(skip)]
    pub dev_tdlib_input: String,
    #[cfg(debug_assertions)]
    #[serde(skip)]
    pub dev_tdlib_result: Option<String>,
    #[cfg(debug_assertions)]
    #[serde(skip)]
    pub dev_lang_test: String,
    /// 上次「检查」的真实语言识别/门控结果（本地 TFLite 模型）
    #[cfg(debug_assertions)]
    #[serde(skip)]
    pub dev_lang_result: Option<DevLangResult>,
    #[cfg(debug_assertions)]
    #[serde(skip)]
    pub dev_options: Vec<(String, String)>,
}

impl Default for NetExtra {
    fn default() -> Self {
        Self {
            seeded: false,
            proxy_mode: 0,
            selected_proxy: None,
            proxies: Vec::new(),
            form_open: false,
            form_path: String::new(),
            form_secret: String::new(),
            form_comment: String::new(),
            form_enable: false,
            do_not_translate: Vec::new(),
            // 默认值（settings.translate.showTranslateButton = true）：
            // 右键「翻译」默认可见。留 false 会让全新安装的用户完全找不到翻译入口
            // （旧配置文件缺这个字段时 serde(default) 也走这里，不会变成「丢入口」）。
            show_translate_button: true,
            provider_message: 0,
            provider_chat: 0,
            ai_provider: 0,
            ai_model: 0,
            custom_api: false,
            background_efficiency: false,
            #[cfg(debug_assertions)]
            dev_log_updates: false,
            #[cfg(debug_assertions)]
            dev_copy_json: false,
            #[cfg(debug_assertions)]
            dev_i18n_marker: false,
            #[cfg(debug_assertions)]
            dev_updates: Vec::new(),
            #[cfg(debug_assertions)]
            dev_tdlib_input: String::new(),
            #[cfg(debug_assertions)]
            dev_tdlib_result: None,
            #[cfg(debug_assertions)]
            dev_lang_test: String::new(),
            #[cfg(debug_assertions)]
            dev_lang_result: None,
            #[cfg(debug_assertions)]
            dev_options: Vec::new(),
        }
    }
}

/// 开发者「翻译门控测试」的真实识别结果（Rust 语言识别）。
#[derive(Debug, Clone, Default)]
pub struct DevLangResult {
    pub should_translate: bool,
    /// ok | empty | same_as_target | excluded | undetected
    pub reason: String,
    pub detected_language: String,
    pub confidence: f32,
    pub candidates: Vec<(String, f32)>,
    /// 识别失败时的错误文本
    pub error: String,
}

impl NetExtra {
    pub fn proxy_types() -> &'static [&'static str] {
        &["SOCKS5", "HTTP", "MTProto", "Web"]
    }

    pub fn target_langs() -> &'static [&'static str] {
        &[
            "LanguageName",
            "繁體中文",
            "English",
            "日本語",
            "Русский",
            "Español",
            "Deutsch",
            "Français",
            "한국어",
            "Italiano",
            "Português",
            "العربية",
        ]
    }

    /// 首次进入页面时灌入 mock 列表（代理列表用旧 ProxySettings.proxies 做种子）。
    pub fn seed(&mut self, _legacy: &[ProxyEntry]) {
        // 真实代理列表 / 开发者 options 由 TDLib 写入（project_proxies / project_options）。
        self.seeded = true;
    }
}
