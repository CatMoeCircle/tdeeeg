//! 钱包 / Stars / Gram 收入设置扩展状态。
//!
//! 本文件由对应设置页子模块独占维护：页面需要的新选项状态都加在这里，
//! 不要改 `src/settings/mod.rs`（那边只挂一个字段）。
//!
//! 钱包页的收款 / 转账 / 详情 / 助记词用弹窗承载，展开状态仍放在本结构里；
//! Stars 页的充值 / 提现弹窗状态也在这里。
//! 余额 / 流水仍以 `Settings.wallet`（WalletSettings）为准，这里只补页面新增的
//! mock 列表（收藏品、充值档位、收入流水）与页面状态。

use crate::settings::Transaction;

// ── 列表项类型（mock 数据，页面里可增删）────────────────────

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct StarPlan {
    pub stars: u32,
    pub price: String,
    pub additional: bool,
    pub currency: String,
    pub amount: i64,
}

/// 收藏品 / NFT 磁贴（钱包页「收藏品与礼物」网格）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Collectible {
    pub name: String,
    pub subtitle: String,
}

// ── 扩展状态 ────────────────────────────────────────────────

/// 钱包 / Stars / Gram 收入设置扩展状态。
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct WalletExtra {
    /// mock 列表是否已灌入（`Default` 派生给空 Vec，页面首帧调用 `ensure_seeded`）。
    seeded: bool,

    // ── 钱包：页内展开状态（dialog / 下拉菜单）──
    /// 右上「更多」菜单展开（仅界面状态，不持久化）。
    #[serde(skip)]
    pub more_open: bool,
    /// 助记词流程（仅界面状态，不持久化）。
    #[serde(skip)]
    pub phrase_step: u8,
    #[serde(skip)]
    pub phrase_password: String,
    #[serde(skip)]
    pub phrase_copied: bool,
    /// 复制助记词前的二次风险确认（仅界面状态）。
    #[serde(skip)]
    pub phrase_copy_confirm: bool,
    /// 助记词写入剪贴板后的自动清空截止时间（仅界面状态）。
    #[serde(skip)]
    pub phrase_copy_deadline: Option<std::time::Instant>,
    /// TDLib getTonWalletSecretPhrase 返回的词条（敏感，不持久化）。
    #[serde(skip)]
    pub phrase_words: Vec<String>,
    #[serde(skip)]
    pub address_copied: bool,
    /// 收款面板（仅界面状态，不持久化）。
    #[serde(skip)]
    pub receive_open: bool,
    /// 转账行内表单（仅界面状态，不持久化）。
    #[serde(skip)]
    pub send_open: bool,
    /// 转账收款人方式：0 用户名 / 1 TON 地址。
    #[serde(skip)]
    pub send_mode: usize,
    #[serde(skip)]
    pub send_username: String,
    #[serde(skip)]
    pub send_address: String,
    #[serde(skip)]
    pub send_amount: String,
    #[serde(skip)]
    pub send_comment: String,
    /// 用户名模式解析出来的收款人 user id（0 = 还没解析出来；仅界面状态）。
    ///
    /// 解析是异步两步（searchPublicChat → getUserTonWalletAddresses），回包由
    /// src/app/settings_tdlib.rs 写入，页面只读；因此必须跨帧留在设置里。
    #[serde(skip)]
    pub send_resolved_user_id: i64,
    /// 解析出来的收款钱包地址（空 = 没有；仅界面状态）。
    #[serde(skip)]
    pub send_resolved_address: String,
    /// 解析请求在飞（弹窗里显示「正在解析…」，避免重复点击，仅界面状态）。
    #[serde(skip)]
    pub send_resolving: bool,
    /// 弹窗内的中文说明（解析失败原因 / 已解析成功 / 转账失败可重试原因，仅界面状态）。
    ///
    /// 为什么不用 toast 承载：这些原因要贴着收款人输入框展示，并且要在用户改用户名
    /// 或重试前一直可见（V3 的「结果」那一档）；toast 会自己消失。
    #[serde(skip)]
    pub send_note: Option<String>,
    /// 展开详情的那条流水（仅界面状态，不持久化）。
    #[serde(skip)]
    pub tx_detail: Option<usize>,
    /// 流水已加载条数（仅界面状态，不持久化）。
    #[serde(skip)]
    pub tx_visible: usize,

    // ── 钱包：数据（mock）──
    pub ton_address: String,
    /// 云端备份是否开启。
    pub backup_enabled: bool,
    /// 今日剩余免手续费转账笔数。
    pub gasless_left: u32,
    pub collectibles: Vec<Collectible>,

    // ── Stars ──
    /// 充值面板（仅界面状态，不持久化）。
    #[serde(skip)]
    pub stars_topup_open: bool,
    /// 充值档位显示全部（仅界面状态，不持久化）。
    #[serde(skip)]
    pub stars_show_all: bool,
    /// 当前选中的充值档位（仅界面状态）。
    #[serde(skip)]
    pub stars_selected_plan: Option<usize>,
    /// 提现面板（仅界面状态，不持久化）。
    #[serde(skip)]
    pub stars_withdraw_open: bool,
    #[serde(skip)]
    pub stars_withdraw_amount: String,
    #[serde(skip)]
    pub stars_withdraw_password: String,
    /// 单次最少 / 最多提现（0 表示不显示提示）。
    pub stars_withdraw_min: u32,
    pub stars_withdraw_max: u32,
    /// 流水筛选：0 全部 / 1 收入 / 2 支出。
    pub stars_tx_filter: usize,
    /// 打开详情弹窗的那笔 Stars 交易 id（空 = 没开；仅界面状态）。
    #[serde(skip)]
    pub stars_detail_id: String,
    /// 「更新于 …」文案。
    pub stars_updated: String,
    pub stars_plans: Vec<StarPlan>,
    /// 充值档位已经从 getStarRevenueStatus / 充值选项拉回来过（区分「加载中」与「真的没有」）。
    pub stars_plans_loaded: bool,
    /// 交易记录已经从 TDLib 拉回来过（区分「加载中」与「暂无交易」）。
    pub wallet_txs_loaded: bool,

    // ── Gram 收入 ──
    /// 提现说明面板（仅界面状态，不持久化）。
    #[serde(skip)]
    pub revenue_withdraw_open: bool,
    /// withdrawal_enabled（状态点绿 / 灰）。
    pub revenue_enabled: bool,
    /// 1 Gram ≈ ? 美元（美元估值）。
    pub revenue_usd_rate: f32,
    /// 累计收入（mock 文案）。
    pub revenue_total: String,
    /// 收入流水（全部 / 进账 / 出账）。
    pub revenue_txs: Vec<Transaction>,
    pub revenue_tx_filter: usize,
}

impl WalletExtra {
    /// 首帧把 mock 列表灌进来（`Default` 必须可派生，Vec 只能在这里填）。
    pub fn ensure_seeded(&mut self) {
        // 真实数据由 App::project_wallet / project_stars / project_revenue 从 TDLib 写入。
        // 这里只保留旧调用点，不再灌入 mock。
        self.seeded = true;
    }
}
