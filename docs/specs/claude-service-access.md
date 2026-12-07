# Claude 語音：移植完成度與服務接入評估

> 2026-12-04 核對。追蹤 issue：[#98](https://github.com/skydreamer0/tingzi/issues/98)。設計與逐項對照見 [邊講邊出字規格](streaming-asr.md)。

Claudio 移植（B2）分兩件事判定：**程式移植完成度**看聽字的 Rust 程式是否照 Claudio 固定版 [`e89fde0`](https://github.com/ayushkumar1808/claudio/tree/e89fde01647961ce5da0d08d5ac8a9618f8cc11b) 的行為做完；**服務接入可用性**看有沒有官方允許、用既有訂閱、不另購 API 的方式，讓聽字真的把錄音送到 Claude 辨識。前者已完成，後者目前沒有可用入口。兩者互不影響：B2 不阻塞其他辨識引擎的穩定版發行。

## 一、程式移植完成度

核對基準是 0.11.0 整合分支 `codex/118-integration`（`3703f36`）。

| 模組 | 檔案 | 狀態 |
| --- | --- | --- |
| Provider 與登錄閘門 | `recognise/claude.rs` | 完成。`registered()` 回傳 `None`，設定頁顯示「未開放」。 |
| 認證判斷 | `recognise/auth.rs` | 完成。每輪重讀、到期判斷、不自行刷新、重新登入與拒絕的錯誤分類、權杖遮罩與清零。 |
| 網路傳輸 | `recognise/claude_transport.rs`、`claude_wire.rs` | 完成。一輪一連線、背景握手、保活、四種結束方式都升格暫定稿並交付同輪定稿。 |
| 即時稿與定稿 | `claude_live.rs`、`live_diff.rs` | 完成。Windows 記事本、Edge、Word × 英文、微軟注音、聽字注音實機打字全部相符（[#98 紀錄](https://github.com/skydreamer0/tingzi/issues/98#issuecomment-7313012570)）。 |
| 觸發鍵與狀態圖示 | `claudio_trigger.rs`、`claudio_hotkey.rs` | 完成。Windows 實體按鍵實機正確；macOS 待實機。 |

48 項對照完成 43 項。其餘 5 項：

- A1、A6（讀取 Claude 的登入）：屬服務接入，見第二節，不算程式缺項。
- C23、C24 與 C15 的「關於」視窗：以聽字既有功能對應，刻意不移植，差異寫在 [邊講邊出字規格](streaming-asr.md)。

### 真實辨識證據

固定版 `51efdbe` 曾用一段經授權、非敏感的合成繁中音檔完成一輪真實服務辨識：25 次即時更新、停錄後 547 ms 收到同輪定稿，結果與腳本相符（[#98 驗收紀錄](https://github.com/skydreamer0/tingzi/issues/98#issuecomment-7317664679)）。`51efdbe` 是整合分支的祖先 commit，刪除舊分支不會讓它消失。

這份證據只涵蓋 `51efdbe` 當時的程式。之後加上的錄音前緩衝、提早停錄與產品閘門（`43a88b6`、`68c4d21`、`5e6caa8` 等）沒有經過真實服務驗證。

### 產品入口停用後留在原始碼的部分

`5e6caa8` 關閉了登錄，但沒有移除下列程式。它們在產品中沒有呼叫路徑，仍是公開原始碼的一部分：

| 位置 | 內容 |
| --- | --- |
| `sys/win.rs`、`sys/mac.rs` 的 `claude_code_login` | 讀 Claude Code 存在設定目錄的 `.credentials.json` |
| `recognise/auth.rs` 的 `ClaudeCode` | 讀環境變數 `CLAUDE_CODE_OAUTH_TOKEN` 與上述登入檔 |
| `recognise/claude_transport.rs` 的連線標頭 | 以 Claude Code 命令列客戶端的身分（`x-app: cli`、`anthropic-client-platform: claude_code_cli`）連線 |

## 二、服務接入可用性

依據 Claude Code 官方文件（2026-12-04 查閱）：

- [語音聽寫](https://code.claude.com/docs/en/voice-dictation)：只在 Claude Code 命令列與 VS Code 擴充裡、用 Claude 帳號登入時可用，語音只進它自己的提示輸入框。支援的語言清單**沒有中文**；設定不支援的語言時會改用英文。轉錄不計入訂閱用量。
- [憑證使用規範](https://code.claude.com/docs/en/legal-and-compliance#authentication-and-credential-use)：訂閱登入只供 Claude Code 與 Anthropic 自己的應用程式使用；第三方開發者不得在自己的程式提供 Claude 登入、不得以使用者的訂閱憑證轉送請求，也不得收集、儲存或轉介 Claude 的憑證或工作階段權杖。Anthropic 可不經通知執行限制。
- [Agent SDK](https://code.claude.com/docs/en/agent-sdk/overview)：「除非事先核准」，第三方不得提供 Claude 登入；SDK 只收文字，沒有音訊輸入。

| 入口 | 做法 | 官方是否允許第三方 | 風險 | 可用性 |
| --- | --- | --- | --- | --- |
| 1. 讀訂閱登入並以 Claude Code 身分連語音介面 | `51efdbe` 用過的方式 | 不允許，規範明文禁止 | 帳號可能被停權；介面未公開，隨 Claude Code 改版失效 | 技術上可行，但不可用於公開發行的程式 |
| 2. 由聽字驅動未修改的 Claude Code 命令列 `/voice` | 在虛擬終端機開 `claude`、模擬按住觸發鍵、從畫面讀出提示框文字 | 憑證不經過聽字；但把訂閱的語音功能包進聽字提供給使用者，仍可能落入「在自己的程式提供 Claude 登入」 | 灰色地帶；靠解析終端機畫面，非常脆弱；誤觸自動送出會用掉訊息額度 | 不可用：不支援中文 |
| 3. Claude Code 的 VS Code 擴充語音 | 同上，在 VS Code 面板裡 | 同上 | 同上 | 不可用：不支援中文，文字只進 VS Code 面板 |
| 4. Agent SDK 或 `claude -p` 跑使用者自己的 Claude Code | 聽字呼叫已登入的官方程式 | 需 Anthropic 事先核准 | 未核准即違反規範 | 不能辨識語音：只收文字 |
| 5. Claude 桌面版或手機 App 的語音 | 以畫面操作驅動官方 App | 沒有第三方介面 | 脆弱，可能違反使用條款 | 不可用於聽字 |
| 6. 向 Anthropic 申請核准 | 依 SDK 文件「事先核准」的例外與規範頁的聯絡管道詢問 | 這是唯一正式的途徑 | 無 | 未知；即使核准，官方語音目前仍不支援中文 |

**結論：目前沒有官方允許、用既有訂閱、不另購 API 的 Claude 語音入口；官方語音也不支援中文。** 服務接入維持 NOT_RUN，`registered()` 維持 `None`。

## 三、恢復接入的條件

出現下列任一情況時再接上，只需要新增一個認證來源（`auth::Source`）並在 `registered()` 登錄，Provider、傳輸、即時稿與定稿都不用重寫：

1. Anthropic 公開允許第三方應用程式以使用者的 Claude 訂閱使用語音辨識，或核准聽字使用。
2. 官方語音支援中文（`zh` 或 `zh-TW`）。

接上後要重做的驗收：固定非敏感音檔的真實服務辨識（授權、上行、即時稿、同輪定稿），再分開做實體麥克風與跨 App 的實機驗收。
