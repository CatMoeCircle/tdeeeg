//! 登录流程的框架无关状态。

use crate::settings::Settings;

#[derive(Default)]
pub struct LoginSettings {
    pub open: bool,
    /// 防止打开面板的同一次鼠标释放立刻命中遮罩并关闭。
    pub opened_at: Option<std::time::Instant>,
    pub tab: usize,
    pub test_dc: bool,
    /// 添加账户弹窗独立使用，避免污染当前账户的 API 表单。
    pub add_account_test_dc: bool,
    pub custom_api: bool,
    pub api_id: String,
    pub api_hash: String,
    /// 0 跟随系统 / 1 始终系统 / 2 禁用 / 3 手动
    pub proxy_mode: usize,
    pub proxy_kind: usize,
    pub proxy_host: String,
    pub proxy_port: String,
    pub proxy_path: String,
    pub proxy_secret: String,
    pub system_proxy: Option<String>,
    pub proxy_error: Option<String>,
    /// 当前/自定义数据目录
    pub data_path: String,
    pub data_current: String,
    pub data_error: Option<String>,
}

impl LoginSettings {
    /// 开关弹窗；打开时从设置同步一次表单。
    pub fn toggle(&mut self, settings: &Settings) {
        self.open = !self.open;
        self.opened_at = if self.open {
            Some(std::time::Instant::now())
        } else {
            None
        };
        if self.open {
            self.sync(settings);
        }
    }

    /// 把持久化设置同步到表单。
    pub fn sync(&mut self, settings: &Settings) {
        self.test_dc = settings.advanced.test_dc;
        self.api_id = settings.advanced.api_id.clone();
        self.api_hash = settings.advanced.api_hash.clone();
        self.custom_api = self
            .api_id
            .trim()
            .parse::<i64>()
            .map(|v| v > 0 && v != 20_012_972)
            .unwrap_or(false)
            && self.api_hash.trim().len() == 32;
        self.proxy_mode = settings.proxy.effective_mode();
        self.proxy_kind = settings.proxy.kind_index.min(2);
        self.proxy_host = settings.proxy.host.clone();
        self.proxy_port = settings.proxy.port.clone();
        self.proxy_path = settings.proxy.path.clone();
        self.proxy_secret = settings.proxy.secret.clone();
        self.system_proxy = crate::system_proxy::current().map(|p| p.label());
        self.proxy_error = None;
        self.data_current = crate::tdlib::default_data_dir().display().to_string();
        self.data_path = self.data_current.clone();
        self.data_error = None;
    }
}
