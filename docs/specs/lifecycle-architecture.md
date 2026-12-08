# 聽字生命週期架構規格

規格 v1，草稿。這份文件把聽字的五個生命週期（輸入法、應用程式、錄音工作階段、資源、安裝與版本）放在同一張責任表上，說清楚每個部分由誰建立、誰管理、誰關閉、出錯時怎麼恢復，以及換版時怎麼交接。目的是讓之後的修正都能對照同一份約定，不再修好一個功能卻弄壞另一個。

本次查核固定在 [PR #119](https://github.com/skydreamer0/tingzi/pull/119) 的 `d027ab5`（含 `b051586` 與已併入的 #121），其上層是產品候選 [PR #111](https://github.com/skydreamer0/tingzi/pull/111) 的 `64fedda`。程式有變動時，先核對下文引用的函式與檔案還在，再沿用結論。

## 與其他文件的關係

這份是總綱，只定義擁有權、狀態與交接規則，不重寫細節。細節以下列文件為準；若和本文衝突，要在同一個 PR 改成一致，不能留兩套說法。

| 主題 | 細節文件 |
| --- | --- |
| 單一錄音輪次的共用行為、各引擎的驗收矩陣、整套工件比對 | [辨識引擎共用行為與整套候選驗收](recognition-engine-parity.md)（規格 v1） |
| 各資源的預算、量測口徑、已確認的修正 | [資源生命週期與開發路線](../development/resource-lifecycle.md) |
| TSF 待命顯示、啟動器就緒回覆、換版限制 | [Windows 啟動及輸入法生命週期](../development/windows-lifecycle.md) |
| 一般引擎與 Claude 保留實作的呼叫圖與狀態類別 | [B2 與既有語音核心](../development/b2-core-alignment.md) |
| 候選工件、CI run 與實機結果 | [0.11 候選：工件與驗收證據](../development/release-evidence-0.11.md) |

## 共同原則

1. **浮窗只是介面。** 浮窗看不看得到，不決定背景程序是否存活。`capsule` 視窗啟動時隱藏、不佔工作列；只有系統匣的「結束」會讓程序結束。輸入法切出時只隱藏待命圖示，不結束程序，也不取消進行中的錄音。
2. **一項資源只有一個擁有者。** 建立它的人負責釋放它；正常結束、取消、出錯與程序結束都走同一條釋放路徑，不另寫一套。
3. **輪次世代是唯一的真相。** `Session.run` 每開始或取消一輪就加一。任何晚到的回呼（音量、暫稿、定稿、錯誤、送字）在 UI 執行緒上執行時再核對一次世代，不符就丟棄。上一輪的文字不得進入下一輪的預覽、歷史或文字欄位。
4. **同一個入口，引擎互斥。** 快捷鍵、浮窗按鈕與右 Alt 都進入同一個 `toggle`，由設定裡選定的引擎決定走哪一條路。Codex、本機、自選 API 與 Claude 共用 `Session`、預覽與交付規則；同一時間只會有一輪。
5. **不加常駐服務，也不加浮窗。** 新功能先用既有的程序、執行緒與視窗。真的需要新的常駐資源時，要在本文的資源表登記擁有者與釋放時機。
6. **換版以可驗證的身分為準。** 判斷「現在跑的是哪一版」用安裝清單、`voice-build.txt` 的雜湊與就緒回覆，不用版號、檔名或某個宿主曾載入的 DLL 推測。

## 一、輸入法生命週期（只有 Windows）

macOS 沒有注音輸入法，`sys::tingzi_profile_at_focus()` 永遠回報否，本節不適用。

| 階段 | 擁有者 | 規則 |
| --- | --- | --- |
| 載入 | 各應用程式的 TSF 宿主程序 | 每個宿主各自載入 32 或 64 位元的 `TingziTextService*.dll`。聽字不從別的程式強制卸載 DLL。 |
| 切入 | `windows/service.cpp` 的 `OnActivated`、`OnSetFocus` | 選到聽字且有鍵盤焦點時呼叫 `trackPresence()`，發佈「這裡是聽字」的本機唯讀狀態；不送視窗文字，不開始錄音。 |
| 叫出浮窗 | 同上，透過 `TingziLauncher.exe` | 浮窗程序在跑時送 `Reveal` 或 `ProfileReady` 訊號；沒在跑時從 `Program Files\Tingzi` 啟動啟動器，不啟動 DLL 旁邊的執行檔（已開的宿主可能還持有上一版 DLL）。系統管理員權限或 AppContainer 宿主不啟動。 |
| 待命顯示 | `layout.rs` 的 `refresh_profile_presence` | 只有「跟隨」模式依輸入法顯示待命圖示。失焦、選到別的輸入法、安全欄位或來源不明時隱藏。 |
| 切出 | `service.cpp` 的 `clearPresence()` | 只撤掉待命狀態。進行中的錄音、完成後的預覽與錯誤由錄音工作階段管理，切換輸入法不即席取消。 |
| 組字收尾 | `service.cpp` 的 `endLater()` | 失焦時結束組字；不把離開的欄位當成新的寫入目標。 |
| 注音狀態列 | `windows/status_bar.h` 的 `StatusBar`，每個宿主執行緒的 `Service` 各一份 | 只在這個執行緒擁有前景視窗、且聽字是目前的鍵盤時建立並顯示（啟用、選回聽字、文件或鍵盤取得焦點、開始組字時檢查）。顯示時通知其他宿主的狀態列關閉；顯示中每 300 毫秒檢查一次，執行緒不在前景就銷毀。失焦、切到別的輸入法、停用與 `Service` 解構時銷毀；程序結束由系統收回。位置存在 `Engine\StatusBarX／Y`，中英與全半形取自目前有焦點的 `Service`，所以畫面上最多一條，狀態與工作列指示一致。 |

**換版交接。** 磁碟與登錄更新後，新開的宿主載入新版 DLL，已開的宿主繼續用舊版，直到該程式重開。驗收時這三件事要分開記錄：磁碟與登錄、新開宿主、已開宿主。

## 二、應用程式生命週期

| 階段 | 擁有者 | 規則 |
| --- | --- | --- |
| 啟動 | `TingziLauncher.exe`（Windows）、`main()` | 啟動器核對登錄、安裝目錄與 `voice-build.txt` 裡的執行檔雜湊後才啟動浮窗。`instance::first()` 取得單一執行個體；第二次啟動只把請求轉交給已在跑的那一份，然後結束。 |
| 就緒 | `instance::listen`、`runtime_identity::after_startup` | 本機訊號接收成功後才回報就緒。回覆只含協定版本、PID、完整來源 SHA、執行檔路徑與安裝或預覽範圍。 |
| 背景待命 | `Session`、系統匣、`layout::keep`、`update::start` | 浮窗隱藏時程序照常在背景，錄音快捷鍵與系統匣可用。 |
| 結束 | 系統匣「結束」→ `app.exit(0)` → `RunEvent::Exit` | 結束前關閉本機辨識子程序（`recognise::close_local_jobs`）。 |
| 被安裝程式停止 | `TingziLauncher.exe --stop-installed` | 只停止核對過映像路徑與使用者的那一個程序。 |
| 重啟 | 安裝程式、輸入法切入、使用者 | 新程序重新取得單一執行個體，不接手舊程序的錄音或預覽。 |

## 三、錄音工作階段生命週期

### 狀態機

理想流程是：待命 → 連線 → 錄音 → 處理 → 定稿 → 送字 → 待命。程式用 `main.rs` 的 `Phase` 列舉表示（G1），合法的轉換集中在 `Phase::may_become`，不合預期的轉換只寫進操作記錄、不中斷流程。對應如下。

| 規格狀態 | 程式中的對應 | 進入時 | 擁有的資源 | 離開時 |
| --- | --- | --- | --- | --- |
| 待命 Idle | `Phase::Idle`，或 `Phase::Sent`（見送字）。兩者由 `Phase::standby` 判斷，不看浮窗形狀 | 啟動、取消、送字完成、使用者收起預覽 | 無本輪資源 | 使用者觸發 `toggle` |
| 連線 Connecting | 不是獨立狀態。一般引擎在麥克風開啟後由背景執行緒 `recognise::warm` 預先連線；Claude 保留實作顯示「錄音中，等待 Claude 連線」 | 錄音開始的同時 | 該引擎自己的連線 | 連線完成或失敗；失敗不中斷收音 |
| 錄音 Recording | `recording`，`capturing = true` | `audio::Recorder` 開啟成功之後，不在之前 | `Session.recorder`（麥克風、期限計時器、本輪選擇）、`streaming`、`live` | 再按一次、放開按住說話鍵、到達最長秒數、麥克風斷線 |
| 處理 Processing | `working`，`working = true` | `toggle` 取出 `Recording`、停止收音、丟棄期限 | 辨識工作（本機子程序或 HTTP 請求） | 取得結果、出錯、取消 |
| 定稿 Finalized | 不是獨立狀態；在辨識執行緒內完成清理、選用的潤稿與校正 | 引擎回報同一輪的最終文字 | 本輪文字 | 交給送字 |
| 送字 Committed | 已送出：`Phase::Sent`，收成 Compact 後隱藏，最後一段文字留給貼上快捷鍵；沒有文字的結束也是 `Sent`。文字待處理：`Phase::Done`，展開編輯區留下預覽 | 原欄位核對通過且本輪尚未送出 | `deliver` 的目標欄位、草稿快捷鍵 Ctrl+Alt+V（只在有文字時註冊） | 插入完成即為 `Sent`；`Done` 在使用者複製後收起、按收起或改設定收起時（`put_away`）變成 `Sent` |
| 出錯 Error | `error`、`retry`（保留錄音可改用本機重試） | 任何一步失敗 | `Session.kept` 和原投遞目標（只有可重試時） | 重試、取消、提示收起或其他操作取代這一輪 |

### 轉換規則

- **錄音狀態在麥克風真的開了才出現。** 等網路不能延後錄音狀態，也不能讓計時停住。這和[辨識引擎共用行為](recognition-engine-parity.md)第一階段的失敗條件一致。
- **取消。** 處理中再按一次，`run` 加一、結束串流與逐句打字、放開送字目標，回到待命並顯示「已取消」。之後到達的結果都因世代不符而丟棄。
- **出錯。** 收音、辨識或送字失敗時顯示原因，本輪的麥克風與子程序照常釋放。線上辨識失敗且本機引擎可用時，錄音和原投遞目標會保留到重試提示收起。取消、從紀錄取回文字、開始匯入 WAV 或開始 Claude 一輪，也會捨棄舊錄音並釋放舊目標。重試或錯誤提示收起時回到待命。
- **狀態只在 UI 執行緒上改。** 背景執行緒（匯入、Ctrl+Alt+V、辨識）要改錄音狀態時一律經 `post_voice_round`，在 UI 執行緒核對世代後才呼叫 `show` 或 `announce`，不直接從背景執行緒改，以免蓋掉同時開始的新一輪。
- **安裝程式看到的忙碌。** `TingziVoiceBusyV1` 跟著 `Phase::active` 走：麥克風開好、狀態變成錄音時才建立，回到非錄音、非處理時撤掉。按下錄音到麥克風開好之間（同一個 UI 執行緒上的同步呼叫）看不到忙碌；這段時間被安裝程式停止，只會中斷開麥克風，不會遺失已錄內容，因此不另外處理。
- **已送字與待處理分開。** `Sent` 是待命，`Done` 不是：輸入法的待命圖示（`profile_idle`）、輸入法切入時的提示（`ProfileReady`）與系統匣提示都用同一個 `standby` 判斷。浮窗頁面兩者都收到 `done`，另以 `waiting`（只有 `Done` 為真）分辨：待處理的文字外框是琥珀色、不顯示完成勾號，已送字的照原本邊線。外框顏色只跟後端狀態走：`recording` 且 `capturing` 才是錄音紅，`working` 是靛色，`retry`、`error` 與 `waiting` 是琥珀色。Ctrl+Alt+V 貼上之後只更新訊息，不改變是否待處理。
- **送字只一次。** 原欄位仍可信、定稿已確認、本輪尚未送出時，才自動送字。曾遭拒寫、逾時或結果不明時保留預覽，不重試、不改送到別的欄位。
- **逐句已送出的文字。** 邊講邊出字時，已打進欄位的句子屬於「已送字」，取消只停止後續句子，不刪除已打的字。這是現行行為（`cancel_streaming`），本規格沿用。

### 擁有權

| 物件 | 擁有者 | 規則 |
| --- | --- | --- |
| `Session` | App，整個程序只有一份 | 持有世代、狀態、預覽與本輪資源的唯一入口。 |
| `Recording` | `Session.recorder` | 停止時整個取出，麥克風、期限與本輪選擇一起移交給辨識。 |
| 本輪選擇 `RoundChoices` | 錄音開始時擷取 | 錄音中改設定或換焦點，不影響本輪的送字規則。 |
| UI 回呼 | `post_voice_round` | 在 UI 執行緒上核對世代後才執行。 |
| 音量 | `recording_meter` | 每輪最多一個待處理的音量回呼，只在收音中送出。 |
| Claude 單輪控制 | `RoundControl`、`Controls`、`Gate` | 產品中未開放；保留實作的分工見 [B2 與既有語音核心](../development/b2-core-alignment.md)。 |

## 四、資源生命週期

| 資源 | 擁有者 | 建立 | 釋放 | 出錯或程序結束時 |
| --- | --- | --- | --- | --- |
| 麥克風 | `audio::Recorder`（在 `Recording` 內） | 錄音開始 | 停止後 `Recorder::finish` | 裝置斷線會觸發停止並保留已錄內容；程序結束由系統收回 |
| 錄音期限 | `Recording.deadline` | 錄音開始 | 停止、取消或丟棄錄音時解除 | 到期時排回 UI，仍核對世代 |
| 逐句辨識請求 | `Session.streaming` | 開啟逐句辨識的那一輪 | `cancel_streaming` 或本輪結束 | 已送出的 HTTP 不能撤回，晚到結果因世代不符丟棄 |
| 逐句打字 | `Session.live` | 自動插入且不潤稿的那一輪 | `cancel_streaming` 或本輪結束 | 離開原視窗就停止打字 |
| 本機辨識子程序 | 該次辨識工作 | 辨識開始 | 正常、逾時、取消時清理；結束時 `close_local_jobs` | Windows 放在結束時一併終止的 Job Object 內 |
| 線上連線池 | 各引擎的 client | 第一次使用該引擎 | 目前不主動回收 | 切換引擎後可能留著閒置連線，尚未量測 |
| 草稿快捷鍵 | `announce` | 狀態為 `Done` 或 `Sent` 且有文字 | 狀態離開這兩者 | 註冊失敗不影響其他功能 |
| 注音狀態列視窗 | 各宿主執行緒的 `Service` | 該執行緒在前景且聽字是目前的鍵盤 | 執行緒離開前景、失焦、切到別的輸入法、停用、關閉狀態列 | 只有前景的一條存在；計時器只在顯示時執行；宿主結束由系統收回 |
| 浮窗 WebView | Tauri，整個程序一份 | 啟動 | 程序結束 | 只隱藏，不重建 |
| 設定視窗 WebView | `panel::open` | 使用者開啟設定 | 關閉時銷毀，並停止麥克風測試 | — |
| 背景執行緒 | `layout::keep`、`update::start`、IPC 接聽、就緒回覆 | 啟動 | 程序結束 | 常駐；「跟隨」模式下 `layout::keep` 每 125 毫秒檢查一次輸入法 |
| 每輪預熱執行緒 | `toggle` | 錄音開始 | 預熱完成後自行結束 | — |

預算與量測口徑（RSS、CPU、Handle、子程序、喚醒次數）沿用[資源生命週期與開發路線](../development/resource-lifecycle.md)。沒有實測數字時不寫成已省下多少資源。

## 五、安裝與版本生命週期（Windows）

| 階段 | 擁有者 | 規則 |
| --- | --- | --- |
| 安裝 | `Tingzi-Setup-<版本>-x64.exe`（Inno Setup） | 核對內含檔案的 SHA-256 後，由 `upgrade.cpp` 建新版目錄、註冊 32／64 位元 TSF、更新捷徑。 |
| 停止舊版 | `--stop-installed` | 只停止核對過的舊版程序；停不了就不換檔。 |
| 換版 | `upgrade.cpp` | 檔案與登錄都成功後才切換；撤回登錄失敗時保留復原目錄，回報錯誤碼 11。 |
| 確認新版 | `--verify-setup-startup`（以原使用者身分） | 安裝前浮窗有在跑時，在登記應用程式清單之前確認新版程序就緒。已知失敗（啟動器 2、3、5、7）自動回退；結果未知（其他代碼）不回退、保留回復資料，結束碼 80。 |
| 混版檢查 | `VerifyTingzi.ps1`、`test_new_tsf_host.ps1` | 安裝前找出新舊混裝的組件；安裝後用新開的 32 與 64 位元宿主確認載入的是新版 DLL。 |
| 自動更新 | `update.rs` | 每天檢查一次；下載後核對 `.sha256`；錄音或辨識中先等，再問使用者要不要安裝。 |
| 回退 | `TingziVersion.exe upgrade --hold`／`confirm`／`revert`；或使用者重新安裝上一版 | 升級暫留交易資料夾，確認後釋放、已知失敗時還原登錄與檔案並重開原浮窗。升級時較舊版本目錄的浮窗程式退役，舊 DLL 叫不起舊浮窗。0.10.0 → 候選暫留再還原、0.10.0 → 候選 → 0.10.0 由 CI 的跨版工作驗證。 |
| 移除 | 移除程式 | 移除程式檔與註冊，保留使用者資料的規則見 Windows 使用手冊。 |

macOS 版目前沒有安裝程式；有新版時設定頁只開啟下載頁。

## 進度核實（2026-12-04）

下表逐項對照先前的進度回報。「CI」指 GitHub Actions 的結果，「實機」指在 Windows 或 Mac 上實際操作。

| 項目 | 先前回報 | 核實結果 | 證據 |
| --- | --- | --- | --- |
| 輸入法切入、切出管理 | 已有實作 | 已實作，CI 驗過邏輯；實機未驗 | `service.cpp` 的 `trackPresence`／`clearPresence`、`layout.rs` 的跟隨模式；`float_activation_test.cpp` 在 Windows CI 執行 |
| 舊錄音隔離、防止誤貼 | 已有實作 | 已實作，CI 驗過邏輯；實機未驗 | 世代檢查 `post_voice_round`；#119 的 `8ec2e2e`、`71fb206`、`f5c8bcf`、`ff516f0`、`b051586` |
| EXE、DLL 版本一致性 | 已有實作 | 已實作，CI 全新安裝流程通過；混裝的日用機尚未重裝驗證 | `68de76e`、`ed18d61`、`36fe2f8`；`runtime_identity.rs`、`voice_launcher.cpp` |
| 錄音計時、音量回饋 | 已有實作 | 已實作，兩平台 CI 跑介面測試；真實麥克風未驗 | `8ec2e2e`、`acc4609`、`1e2b345`；`app/ui/tests/recording.test.cjs` |
| Win+Space 真實切換驗收 | 待完整驗證 | 待實機驗收，CI 做不到 | 需在隔離的 Windows 環境實際切換 |
| 浮窗動畫與狀態同步 | 待完整驗證 | #121 已併入 #119（細線浮窗與淡入淡出）；待實機驗收 | `d4a715e` |
| 長時間資源回收測試 | 待完整驗證 | 尚未開始，沒有量測紀錄 | [資源生命週期](../development/resource-lifecycle.md)第二批的啟動條件尚未滿足 |
| 自動更新與安全回退 | 尚未完整驗收 | 跨版升級與回退在 CI 首次整套通過，但修正 [PR #120](https://github.com/skydreamer0/tingzi/pull/120) 尚未併入；新版確認失敗時不會自動回退；設定頁的自動更新未在實機跑過 | [run 47329775370](https://github.com/skydreamer0/tingzi/actions/runs/47329775370) |

## 缺口與後續工作

以下是對照本規格後找到的缺口，依建議順序排列。每項都另開 PR，不和本規格一起改程式。

| 編號 | 生命週期 | 缺口 | 建議做法 | 驗收方式 |
| --- | --- | --- | --- | --- |
| G1 | 錄音工作階段 | 狀態是字串，合法的轉換沒有集中定義，也沒有測試擋下不合法的轉換 | 把 `Session.state` 改成列舉，加一張轉換表與單元測試；不改使用者看到的行為 | CI 的 `cargo test` |
| G2 | 錄音工作階段 | `done` 同時代表「已送字」與「有文字待處理」，待命判斷要再看浮窗形狀 | 已分成 `Sent` 與 `Done`，`profile_idle` 與 `ProfileReady` 共用 `standby`；Ctrl+Alt+V 的結果改在 UI 執行緒上核對世代後才回報 | CI 單元測試，加實機看浮窗收合 |
| G3 | 應用程式、安裝 | 手動執行安裝程式時，`--stop-installed` 不管有沒有在錄音，直接結束舊程序 | 停止前先問浮窗是否忙碌，忙碌時請使用者等待或確認；自動更新的等待規則已存在，可共用 | Windows CI 的安裝測試，加實機在錄音中安裝 |
| G4 | 應用程式 | 從系統匣結束時，只關本機辨識子程序，沒有先結束進行中的錄音與逐句打字 | 結束前走一次取消，讓錄音、串流與送字目標按原路徑釋放 | CI 單元測試 |
| G5 | 安裝與版本 | 新版程序確認失敗時只回報，不自動回退（[PR #129](https://github.com/skydreamer0/tingzi/pull/129) 已做，[PR #132](https://github.com/skydreamer0/tingzi/pull/132) 補上手動還原的權限檢查、清單版號與殘留資料夾；驗收進度見「完成狀態」） | 依 [Windows 啟動及輸入法生命週期](../development/windows-lifecycle.md)的放行條件，保留回復資料直到新程序確認，再設計回退 | 可拋棄的 Windows 環境，分別驗成功、已知失敗、結果未知、錄音中 |
| G6 | 資源 | 「跟隨」模式每 125 毫秒檢查一次輸入法，沒有量過待命耗用 | 先量待命的 CPU 與喚醒次數；有實證再改成事件通知。Windows CI 的「Standby resource baseline」用 `windows/measure_resources.ps1` 分別量跟隨、一律顯示、隱藏三種模式。第一次基準：跟隨比一律顯示多約每秒 6 次喚醒、0.035% 單核 CPU，0.11.0 先不改輪詢，等實機數字 | 同機同條件前後量測 |
| G7 | 資源 | 沒有長時間或連續多輪的資源回收紀錄 | 依資源生命週期的量測口徑，量待命、長錄音、連續輪次、取消後回到待命的殘留。`measure_resources.ps1` 只讀不改，可對已在跑的那一份量；CI 另記程序結束後的殘留程序 | 隔離環境實測 |
| G8 | 輸入法 | Win+Space 切換、瀏覽器欄位、浮窗不搶焦點都還沒有實機紀錄 | 用 `windows-acceptance` 流程，在隔離環境裝同一個 commit 的整套組件後驗收 | 實機，結果記到 [#6](https://github.com/skydreamer0/tingzi/issues/6) |
| G9 | 安裝與版本 | 跨版測試遇到 0.10.0 安裝程式已知的首次安裝失敗就中斷 | 遇到這個已知失敗時重跑一次（[PR #120](https://github.com/skydreamer0/tingzi/pull/120)，已隨 [PR #129](https://github.com/skydreamer0/tingzi/pull/129) 併入候選） | CI 跨版工作 |

## 完成狀態（2026-12-05）

候選版是 [PR #111](https://github.com/skydreamer0/tingzi/pull/111) 的分支，程式內容等同 `e3c21a5`（[PR #119](https://github.com/skydreamer0/tingzi/pull/119) 的整合結果 `ab76e90`，再加 [PR #132](https://github.com/skydreamer0/tingzi/pull/132)）。之後只加文件的 commit 不改程式，驗收一律用這個 SHA 的 CI 工件；下表在 `ab76e90` 驗過的項目，只有 G5 受 #132 影響要重驗。各欄的意思：

- 程式完成：修正已寫好並併入候選。
- CI 通過：GitHub Actions 的單元測試、安裝或跨版工作通過。
- 隔離測試：在 Windows Sandbox 或隔離資料夾裡裝同一個 SHA 的組件實際執行。
- 實機驗收：在日常使用的電腦上，用真實麥克風、真實應用程式操作。
- 正式發布：出現在已發布的 release。0.11.0 尚未發布，所以全部是「否」。

| 編號 | 程式完成 | CI 通過 | 隔離測試 | 實機驗收 | 正式發布 |
| --- | --- | --- | --- | --- | --- |
| G1 錄音狀態列舉與轉換表 | 是（[#124](https://github.com/skydreamer0/tingzi/pull/124)） | 是，`cargo test` | 不適用（邏輯） | 隨 G8 一起看，未完成 | 否 |
| G2 已送字與待處理分開 | 是（[#128](https://github.com/skydreamer0/tingzi/pull/128)、[#130](https://github.com/skydreamer0/tingzi/pull/130)） | 是，`cargo test` | 未完成 | 未完成（要看浮窗收合） | 否 |
| G3 錄音中安裝先等待 | 是（[#125](https://github.com/skydreamer0/tingzi/pull/125)） | 是，安裝測試 | 未完成（錄音中安裝） | 未完成 | 否 |
| G4 系統匣結束先取消錄音 | 是（[#123](https://github.com/skydreamer0/tingzi/pull/123)） | 是，`cargo test` | 未完成 | 未完成 | 否 |
| G5 新版啟動失敗自動回退 | 是（[#129](https://github.com/skydreamer0/tingzi/pull/129)、[#132](https://github.com/skydreamer0/tingzi/pull/132)） | 是，0.10.0 → 候選暫留升級再還原；#132 另驗結果未知後手動還原的清單版號 | 部分（Sandbox，依 #129 的驗收清單）：確認成功（A）、已知失敗自動回退（B）、錄音中（D）、不開到舊版浮窗（E 的 1–3）在 `ab76e90` 通過；結果未知（C）找到的三個問題由 #132 修正，待在 `e3c21a5` 重驗；已開著的舊宿主（E-4）與設定頁自動更新（F）未驗 | 未完成 | 否 |
| G6 待命耗用與 125 毫秒輪詢 | 量測工具完成（[#128](https://github.com/skydreamer0/tingzi/pull/128)）；0.11.0 不改輪詢 | 是，「Standby resource baseline」 | 部分：隔離版待命已量，最終 SHA 待重量 | 未完成（日用機只讀量測） | 否 |
| G7 長時間與多輪資源回收 | 量測工具完成（[#128](https://github.com/skydreamer0/tingzi/pull/128)） | 只記結束後的殘留程序 | 未完成（長錄音、連續多輪、取消後） | 未完成 | 否 |
| G8 輸入法切換、焦點、首鍵 | 不需改程式 | CI 做不到 | 部分：Sandbox 的 Win+Space 冷切、暖切、首鍵與換視窗已驗，最終 SHA 待重跑 | 未完成（記到 [#6](https://github.com/skydreamer0/tingzi/issues/6)） | 否 |
| G9 跨版測試重跑已知失敗 | 是（[#120](https://github.com/skydreamer0/tingzi/pull/120) 隨 [#129](https://github.com/skydreamer0/tingzi/pull/129) 併入） | 是，跨版升級與回退 | 不適用 | 不適用 | 否 |

macOS 版只有應用程式與錄音工作階段兩個生命週期，G1、G2、G4 的邏輯與 Windows 共用，macOS CI 會跑同一組 `cargo test`；Mac 實機驗收尚未開始。

## 完成條件

- 每個生命週期的擁有者表與程式一致；改了擁有者或釋放時機的 PR，要在同一個 PR 更新本文。
- G1 到 G4 完成，且 CI 綠燈。
- G8 在隔離環境用同一個 commit 的整套組件做完實機驗收；PC4070 的日用版在使用者同意之前不覆裝。
- G5 到 G7 可以在 0.11.0 之後處理，但要在發行說明寫明尚未完成的項目。
