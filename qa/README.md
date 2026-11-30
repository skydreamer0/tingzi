# 聽字的日常驗收
這個入口只負責開發驗收，不是新的常駐服務。Windows 上不必先切到微軟注音。

```sh
python qa/tingzi.py doctor
python qa/tingzi.py run --offline
python qa/tingzi.py status
python qa/tingzi.py report
```

使用 Python 3（標準函式庫即可），Rust 工作需要 Rust；Windows 注音需要 VS C++ 工具與 Windows SDK。4070 若 PATH 的 `python` 或 `py -3` 指到失效安裝，可用已存在的 `& "$HOME\.local\bin\python3.12.exe" qa/tingzi.py run --offline`，不須重裝或改 PATH。Cargo 的 `--offline` 僅用已快取相依套件；新機要先正常取得鎖檔相依套件。

| 指令 | 實際使用的程式／驗收邊界 |
|---|---|
| `ime`（Windows） | `windows/test_engine.cmd` 編譯自己的 C++ 注音、學習、浮窗 activation 測試及 `windows/bench/sentences.tsv`；對照原有 baseline。不以微軟注音代測。學習資料及固定名稱的暫存測資均在每次建立的暫存目錄。 |
| `tsf`（Windows） | 同時編譯 x86／x64 的正式鍵盤服務原始碼，透過同程序的測試 context 檢查大千、倚天、候選字、全形標點、取消及合成自訂詞「心律」。另驗證 Ctrl 放行、宿主拒絕同步編輯不留下組字、Enter 不重複提交。沒有安裝 TIP、切換輸入法、啟動浮窗或發送桌面按鍵，因此不能取代已註冊 TIP 的跨程序驗收。固定序列在 `qa/tsf_keys.tsv`。 |
| `audio` | 跑 #99 的 `qa/b2-loopback` Rust 測試，驗合成 PCM、多種取樣率、送尾、取消、防重及本機 WebSocket；不開麥克風、不做語音辨識。 |
| `apps`（Windows） | 只接受既有跨程序隱藏 Win32 EDIT 的確切測試項目，實際讀回選取替換與完整定稿，避開使用者目前視窗、熱鍵及剪貼簿。不代表已測記事本、Chrome、VS Code、TSF 或 DPI。 |
| `run` | Windows 依序執行以上四層；macOS/Linux 只跑可攜的音訊層。CI 仍另跑完整桌面 Rust 測試，不重複執行 `apps`。 |
| `fixtures` | 使用本機 **已安裝** Windows WinRT 語音靜默生成原創句子；不安裝語音、不使用麥克風。逐檔記錄寫出器、SHA-256，核對 16 kHz 單聲道 PCM16 波形，再經實際 Rust B2 分包、沖尾與逐樣本比對。某語系缺少即列 BLOCKED，不拿英文語音冒充繁中。 |
| `install` / `rollback` | 只在原有 GitHub-hosted Windows lifecycle jobs 接上 `windows/test_installer.ps1`；必須是未裝聽字的乾淨環境，回退重用 workflow_dispatch 載入的固定版本及 SHA-256。一般 4070 一律 BLOCKED，不傳入 EXE、不改登錄、不覆蓋日用版。 |
| `desktop-preflight`（Windows） | 唯讀檢查 Windows 11 用戶端、互動工作階段、TSF broker、繁中語言與微軟注音是否可見，另記錄虛擬機線索。權限不足的欄位為 `null` 或 `unknown`。即使看起來是 VM，完整桌面驗收仍是 BLOCKED／NOT_RUN，直到另有可回復快照和專用帳號的證據。此命令不開啟桌面程式、不安裝或啟用輸入法。 |
| `status` / `report` | 僅讀 `.build/qa` 中每項最新 JSON，列出 commit、平台、是否為當前乾淨版本、耗時、狀態與忽略數；沒有證據就是 NOT_RUN。收據區分本機與 GitHub-hosted，但不紀錄主機身分；另一台機器的收據不證明這台也通過。傳回碼：實際執行的 suite 通過 0、前提不足 1、測試失敗 2。 |

固定輸入語料見 `qa/speech_cases.json`（繁中、英文、混合、非敏感醫藥詞彙、語速和音量），不使用語音紀錄。要比辨識準確度，必須再由有授權的**指定**引擎辨識相同 WAV，比對該句；生成語音或逐樣本比對都不算辨識。缺虛擬裝置、實體設備或服務時分別列 NOT_RUN。目標應用程式、語言設定、DPI、剪貼簿及 TSF 真實選取測試應用一次性互動桌面，不要在日用桌面送全域按鍵。需要完整回退的 Windows 11 消費者環境須有可還原快照；另存測前後版本、註冊及設定保存證據。Mac 只測語音產品，不存在本產品的 macOS 注音模組。

### 下一階段的實機驗收條件
1. 從 **VM 管理端**確認 Windows 11 用戶端快照可還原；使用專用帳號、空白測試設定和合成檔案。不要以 guest 內的 VM 線索取代管理端確認。
2. 記錄候選版本與前版的 commit、安裝器 SHA-256 和測試工作階段。先跑 `desktop-preflight`，查明語言／TSF broker 未知欄位，再測自己的 Tingzi 註冊、Win+Space、跨 App 提交、焦點切換、安裝與回退。微軟注音只做相容性對照，不作為自家鍵盤的通過條件。
3. 固定 WAV 只有在已取得本機辨識器和相同版本模型後才量測 CER/WER；同一組語料不得以合成器所讀的原文冒認辨識。未執行的瀏覽器前景、實體麥克風、Claude 服務、macOS 實機與回退分別列出。

## 測到誰：輸入法來源與升級診斷
- Windows 的 `windows/engine.h`（Dictionary、Input）處理按鍵、組字、候選及語句選擇；`service.cpp` 透過 Windows TSF 向編輯欄交付。TSF 是系統框架，不是微軟注音引擎。`windows/editor.cpp` 是直接使用自家引擎的開發用注音打字板，不是測試執行器；不隨預設建置或安裝包發行。
- `windows/standalone-data/provenance.json` 固定小麥來源 `1cb01763f09dd72290021b7d880e668c59d02f82`：公開 BPMFBase 轉製、去重及調序的 CIN，以及詞組資料，附 MIT notices。`pairs.txt` 是中文維基詞對統計，另有 CC BY-SA 4.0 聲明。均不等同採用它們的整套輸入引擎。
- 最早 [0.6.0 的 D1](https://github.com/skydreamer0/tingzi/blob/d3b6f73/docs/specs/general-user-experience.md) 確實提及**已自行安裝**的自然輸入法 V12 可選擇交接，且不得散布其程式或詞庫。[0.6.1](https://github.com/skydreamer0/tingzi/commit/e341f1c) 移除選擇與交接，改為只使用內建引擎。這證明歷史角色，不證明現在的演算法來自自然輸入法。
- 已發布 [v0.10.0 的 setup.cpp](https://github.com/skydreamer0/tingzi/blob/916b298aaa21713bf19aa82d37f49dba656dfc8d/windows/setup.cpp) 在 status 對 0x0404 取 **Tingzi** 的 serviceId/profileId，再分別嘗試 COM 啟用。現有 `windows.yml` 只唯讀列出 stock Bopomofo 的 profile 作環境對照，`continue-on-error`，沒有要求切換它。舊版 first install 在取得自身 TSF 設定檔時 E_FAIL，後續 upgrade/rollback 尚未跑，**不代表「缺微軟注音」已是根因，也不能忽略／放行**。微軟注音是跨 IME 相容性樣本，不是引擎基準的測前動作。

## 向哪些小型專案借鏡
只借測試方法，未匯入外部程式、詞庫、模型或錄音。以下是查核時的固定版本；授權不可套用到另外下載的資料或模型。

| 原始專案與實際來源 | 可用的方法／邊界 |
|---|---|
| 小麥：[KeyHandler XCTest](https://github.com/openvanilla/McBopomofo/blob/83bef8397287639eb321f25fe420a95f42303c72/McBopomofoTests/KeyHandlerBopomofoTests.swift)、[Xcode/CMake/CTest CI](https://github.com/openvanilla/McBopomofo/blob/83bef8397287639eb321f25fe420a95f42303c72/.github/workflows/continuous-integration-workflow-xcode-latest.yml)；MIT | 直接驅動處理器、還原 preferences，分開測引擎與 CandidateKit/UI。聽字沿用自己的 engine/learning，而非搬入小麥引擎。 |
| 新酷音：[userphrase 固定鍵序列](https://github.com/chewing/libchewing/blob/3ac468e53d9ad8b09429cbf5fd20e18b7402eb0c/tests/test-userphrase.c)、[keyboard tests](https://github.com/chewing/libchewing/blob/3ac468e53d9ad8b09429cbf5fd20e18b7402eb0c/tests/test-keyboard.c)、[Forgejo CI](https://github.com/chewing/libchewing/blob/3ac468e53d9ad8b09429cbf5fd20e18b7402eb0c/.forgejo/workflows/ci.yml)；LGPL-2.1 | 狀態及按鍵結果直接斷言，不靠前景視窗；隔離持久化詞庫。 |
| Mira：[send/assert cases](https://github.com/rimeinn/mira/blob/2de1926298536d78d803de6d07f3dbb4a1f51a3e/examples/luna_pinyin.test.yaml)、[commit CI](https://github.com/rimeinn/mira/blob/2de1926298536d78d803de6d07f3dbb4a1f51a3e/.github/workflows/commit-ci.yml)；MIT | 以資料表固定按鍵與候選順序；Rime schema 不是聽字介面，不加入 Rime runtime。 |
| transcribe-rs：[固定音檔](https://github.com/cjpais/transcribe-rs/blob/a8cc5a66eba4b1f5d9436802041b785f1126e6d6/tests/whisper.rs)、[缺模型處理](https://github.com/cjpais/transcribe-rs/blob/a8cc5a66eba4b1f5d9436802041b785f1126e6d6/tests/common/mod.rs)、[跨平台 CI](https://github.com/cjpais/transcribe-rs/blob/a8cc5a66eba4b1f5d9436802041b785f1126e6d6/.github/workflows/test.yml)；MIT | 比對固定錄音，模型或音檔缺失時不可當成真辨識成功。聽字另列 BLOCKED/NOT_RUN。 |
| Windows 新酷音：[MSI Build](https://github.com/chewing/windows-chewing-tsf/blob/75ca8a4bd92d3009945339d39e049b1a42b092bd/.github/workflows/msi-build.yml)；GPL-3.0 | CI 用 WiX 產 MSI 與 artifact，並不證明已完成個人裝置的升級／回退。聽字保留自己的 Inno Setup 與實際 lifecycle 驗收。 |

回報沿用 #6，產品里程碑同步 #93；本機合成／loopback、跨程序 Win32 寫入、真實 ASR 與舊版回退分開記錄。
