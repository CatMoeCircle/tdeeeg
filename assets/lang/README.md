# assets/lang

- `unigram-en.json`：由 `scripts/fetch-langpack.py` 从 TDLib（`localization_target=unigram`，
  不需要登录）拉取的英文语言包，作为 App 的本地英文兜底。
- 语言包列表和其余语言缓存写在 `<data_dir>/langpack/`（开发环境是
  `run-data/langpack/`），由同一个脚本更新；App 只读本地文件，不向 TDLib 请求语言。
- `zh-to-key.json`：拉 zh-hans 时由同一个脚本生成的中文原文 -> 语言包 key 反查表，
  供 `src/i18n.rs::tr_own` 把页面里的自有中文标签映射到当前语言。
- 更新：`python scripts/fetch-langpack.py`（默认 en + zh-hans）或 `--all`。
- key 使用语言包的命名（`Language` / `Search` / `TranslateMessages` 等），
  不要使用 `lng_*` 形式的旧键。
- **找 key 的规则**：先在语言包里查对应界面的 `{CustomResource X}` / `Strings.X`，
  用同一个 key；`zh-to-key.json` 只用于已有中文文案兜底，不能拿来猜新 key。
