# assets/lang

- `unigram-en.json`：由 `scripts/fetch-langpack.py` 从 TDLib（`localization_target=unigram`，
  不需要登录）拉取的英文语言包，作为 App 的本地英文兜底。结构是 `{ "strings", "plurals" }`：
  `strings` 放普通词条和复数词条的无计数兜底，`plurals` 保留 `zero/one/two/few/many/other` 六形态；
  运行时按当前语言包的 CLDR 复数规则选形（`i18n::tr_plural` / `lookup_plural`）。
- 语言包列表和其余语言缓存写在 `<data_dir>/langpack/`（开发环境是
  `run-data/langpack/`），由同一个脚本更新；App 只读本地文件，不向 TDLib 请求语言。
- `own.json`：所有非 TDLib 官方文案（自有语义 + 原 web 层）的 key → 译文（`en` / `zh-CN` / `zh-TW` / `ru`）。
  代码直接写 `own.*` key（`i18n::tr_owned` / `tr_key_fmt`），不再用中文原文反查，也没有独立的 web 文案表。
  原来的 `web()` 文案已并入 `own.web.*`（`assets/locales/` 目录已删除）。
- 更新：`python scripts/fetch-langpack.py`（默认 en + zh-hans）或 `--all`。
- key 使用语言包的命名（`Language` / `Search` / `TranslateMessages` 等），
  不要使用 `lng_*` 形式的旧键。
- **找 key 的规则**：先在语言包里查对应界面的 `{CustomResource X}` / `Strings.X`，
  用同一个 key；语言包没有对应界面时才登记 `own.*` 语义 key（写入 `own.json`）。
