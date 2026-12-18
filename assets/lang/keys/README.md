# 手写翻译键分片（assets/lang/keys/）

这里按页面区域登记「页面里写的中文原文 → 翻译键」，由 `src/i18n.rs::KEY_SHARDS` 在启动时合并进
`tr_own` / `tr_text` 的查找表。页面代码继续传中文原文，渲染出口自动翻译，不用改调用点。

## 值的两种合法形态

| 值 | 含义 | 例子 |
|---|---|---|
| 语言包 key | TDLib 语言包 key，**必须**存在于 `assets/lang/unigram-en.json` | `"输入名字": "SettingsProfileNamePlaceholder"` |
| `own:<英文>` | 语言包没有对应界面时的自有文案；英文按 Telegram Telegram 英文风格 | `"AI 摘要长度": "own:AI summary length"` |

## 规则（AGENTS §7.2）

1. **先去语言包找同一个界面**：界面资源键（`{CustomResource X}`）优先，
   其次 ViewModel 与设置页代码里的 `Strings.X`。禁止按中文猜 key，禁止借用别的界面的 key。
2. 语言包确实没有（AI 助手、Mini App、Gram 提现等自有功能）才用 `own:`。
3. 模板串（`{}` / `{name}` / `{0}`）保持与源码相同的占位符；语言包 key 的英文占位符风格不一致时
   不要用 key，改用 `own:`。
4. 不是给用户看的文案（内部日志、panic、demo 样例、shader/解码错误）不要登记。

## 校验

```bash
python scripts/check-i18n-keys.py            # 全部
python scripts/check-i18n-keys.py --area message
cargo test --lib extra_key_shards_reference_real_unigram_keys
```

脚本与单测都会拒绝「不在语言包英文语言包里的 key」「空 own 英文」「同一中文映射到两个不同值」。
