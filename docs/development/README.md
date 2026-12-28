# 開發者入口

此頁記錄聽字目前的原始碼位置與本機操作入口。產品名稱與系統識別見[產品識別](../specs/tingzi-product.md)，待補功能見[一般用戶體驗規格](../specs/general-user-experience.md)。

## 原始碼地圖

| 路徑 | 用途 |
| --- | --- |
| `windows/service.cpp`、`profile.h`、`engine.h`、`learning.h` | C++ Windows TSF 文字服務、輸入法識別與自有引擎。 |
| `windows/journal.h` | 注音輸入法的操作記錄 `tingzi-ime-log.txt`：在哪個程式啟用、哪一步失敗、哪些按鍵沒能交給輸入法；只記事件，不記按鍵與文字。設定頁的「回報問題…」會和語音浮窗的記錄依時間合併。 |
| `windows/setup.cpp`、`upgrade.cpp`、`InstallTingzi.cmd`、`RemoveTingzi.cmd` | 註冊、升級與移除。 |
| `windows/keyboard.cpp`、`learning_cli.cpp` | 切換輸入法與學習工具。 |
| `app/src-tauri/` | 語音浮窗與設定頁的 Rust 後端（Tauri 2）：錄音、辨識（內建 codex-asr 與本機 Whisper）、貼入規則、設定、系統匣與單一執行個體。各檔案的職責見[語音浮窗架構](architecture.md)的架構表；Codex 逐句辨識與 Claude B2 候選的 Provider 邊界見[語音串流](../specs/streaming-asr.md#claude-b2產品呼叫與-provider-擴充)。 |
| `app/src-tauri/src/sys/` | 向作業系統要求的每一件事，一個系統一個檔：`win.rs`（Win32、登錄檔、認證管理員）與 `mac.rs`（AppKit、Quartz 按鍵事件、鑰匙圈）。兩個檔提供同一組函式，其他模組只呼叫 `sys::`，不直接使用系統 API。 |
| `app/src-tauri/dev-run.cmd` | 開發用啟動腳本：以 `cargo build` 的 debug 版在本機開浮窗，並給它自己的 `TINGZI_RECORD_KEY`，不會把要求轉給已安裝的版本後結束。 |
| `macos/build.sh`、`notices.py`、`README.md` | macOS 版的建置腳本（組出同時支援 Apple 晶片與 Intel 的 `Tingzi.app` 與磁碟映像檔）、磁碟映像檔的檢查腳本 `check_dmg.sh`、第三方聲明產生器與使用說明。macOS 版只有語音浮窗，沒有注音輸入法。 |
| `.github/workflows/windows.yml` | 在 GitHub 的 Windows 電腦上執行 `cargo test`、`windows/test_engine.cmd`、`windows/build.cmd`、打包 ZIP 與安裝程式，再在那台用完即丟的電腦上以 `windows/test_installer.ps1` 安裝、升級與移除一次，並存成工作流程的產物。 |
| `.github/workflows/macos.yml` | 在 GitHub 的 Mac 上執行 `cargo test` 與 `macos/build.sh`，檢查磁碟映像檔，並把 `.dmg` 與 `.sha256` 存成工作流程的產物。發行時由 `release.yml` 的 macOS 工作附到草稿 release。 |
| `app/tests/ui/`、`.github/workflows/ui.yml` | 網頁介面的測試，以及在 GitHub 上執行它們和色票檢查的工作流程。瀏覽器測試可在本機執行 `node app/tests/ui/overlay-startup-smoke.mjs <Chrome 或 Edge 的路徑>`。 |
| `app/ui/` | 浮窗（`index.html`）與設定頁（`settings.html`）的網頁介面，只顯示狀態與收集選擇。 |
| `windows/engine_test.cpp`、`learning_test.cpp`、`test_engine.cmd` | 自有引擎與學習的測試。`test_engine.cmd` 編譯並執行它們和選字基準測試，Windows 工作流程每次都會跑。 |
| `windows/tsf_contract_test.cpp`、`tsf_keys.tsv`、`test_tsf_contract.cmd` | 把正式的按鍵處理原始碼編成 x86 與 x64 兩個測試程式，在同一程序的測試環境裡照 `tsf_keys.tsv` 的按鍵順序檢查大千、倚天、選字、全形標點、取消與自訂詞，另驗 Ctrl 放行、宿主拒絕同步編輯時不留下組字、Enter 不重複送出。不安裝或切換輸入法，不能取代實機驗收。Windows 工作流程每次都會跑。 |
| `windows/bench/` | 選字基準測試：測試句、各類別的基準數字與量測程式，說明見[選字基準測試](../../windows/bench/README.md)。 |
| `windows/segment_compare.cpp` | 開發用比對工具：同一串按鍵分別以「整句最高分」與「分批定案」兩種斷詞模式轉換並列出差異。分批定案預設關閉，可在 `HKCU\Software\Tingzi\Engine` 設 DWORD `StagedSegmentation=1` 啟用。 |
| `windows/build.cmd`、`package_release.py` | 完整 Windows 建置與明列檔案的 ZIP 打包入口。 |
| `windows/build_installer.py`、`windows/installer/` | 由發行 ZIP 做出單一安裝程式（Inno Setup 6）。`ChineseTraditional.isl` 是 Inno Setup 官方儲存庫 `is-6_4_3` 標籤的繁體中文翻譯，原樣收錄。 |
| `windows/licenses/` | 標準授權全文，打包時附給沒有自帶授權檔的 Rust 相依套件；macOS 的建置也使用這一份。 |
| `windows/standalone-data/pairs.txt`、`windows/tools/build_pairs.py` | 詞語搭配統計與產生它的腳本。腳本讀詞庫和一份語料（維基百科分卷或純文字檔），輸出常一起出現的詞對；語料本身不放進專案。授權見 `pairs-NOTICE.txt`。 |
| `assets/icons/` | 介面圖示集的 SVG 原稿；規範見[圖示集說明](../../assets/icons/README.md)。 |
| `assets/brand/` | 橫耳鍵品牌素材。Windows 建置使用 `windows/tingzi.svg` 與 `windows/tingzi.ico`。 |
| `assets/design/tokens.json`、`build_tokens.py` | 所有視窗共用的顏色、圓角、字級與動畫時間。改 `tokens.json` 後執行 `python assets/design/build_tokens.py`，會重寫浮窗與設定頁用的 `app/ui/tokens.css`，以及候選窗與輸入行用的 `windows/palette.h`；加 `--check` 只檢查兩個檔是否最新。CSS 與 `app.js` 的動畫時間一律用 `--motion-*`，不要寫死毫秒數；`layout.rs` 的 `CARD_MS` 有測試確認等於 `motion.fast`。 |
| `docs/specs/` | 產品識別與待實作規格。 |

目前沒有根目錄 `source/`、`tests/` 或 `tools/` 的統一建置架構；過去版本的一次性紀錄放在 `docs/archive/`。重整須先依規格確認相對路徑和發行依賴。

## 固定版本的浮窗實機驗收

以隔離的已授權 Windows 環境驗收，不覆蓋日用版。以乾淨的固定 commit 建置；Windows CI 已將 `SOURCE_SHA` 與實際 checkout 比對，本機 PowerShell 用 `$env:SOURCE_SHA = (git rev-parse HEAD).Trim()` 後按現有建置流程執行。保留 Setup 及執行檔各自的 SHA-256。

1. 開始捷徑／系統匣「開啟設定… → 關於 → 執行版本詳情」對完整 SHA 與執行檔。以 `Get-Process TingziFloat,Tingzi -ErrorAction SilentlyContinue | Select-Object Id,SessionId,Path` 核對同一工作階段的 PID 和路徑，對照 64 位元 TSF 註冊 DLL 所在目錄下的 `TingziFloat\TingziFloat.exe`、登入項目與測試包雜湊。未提供來源時不以版號取代 SHA。
2. 同名預覽與安裝版並存時，記錄啟動前後的 PID、路徑、Run 項目；檢查是否由舊程序接管，或預覽啟動時改寫登入項目。遇到身分不明先記錄，不要強制終止或刪除。不要把已安裝視為安裝版已在運行。
3. 測試「完全隱藏 → 切換時短暫提示 → 全域顯示 → 跟隨聽字輸入法」。各做一次冷切（程序尚未啟動）與熱切 Windows＋空白鍵，切走、切回。完全隱藏時錄音、取消、錯誤、定稿不得自動顯窗；可手動取回預覽。預設在可提示的非敏感文字欄位顯示約一秒；立即開始錄音時舊計時不得藏掉新錄音。常駐時取消／完成後回到小圖示。每種模式關閉重開設定、從快捷鍵連講兩輪、驗原欄位不失焦、不自動錄音、不重複插字。跟隨模式切入密碼／敏感欄位不得顯示待命小圖示。既有短暫提示仍沿用原相容訊號，不能拿來證明欄位狀態。

4. 跟隨模式先在記事本普通欄位確認待命小圖示，再切到另一套 IME、另一個 App、同一 App 的第二個視窗或不同欄位。驗真正的離開／切回及快速 A→B→A，不應讓晚到的 A 事件替 B 顯示；錄音快捷鍵仍可用，切換不取消錄音或改寫注音組字，手動預覽保留。再驗 Chrome 普通輸入、跨 iframe／密碼欄、VS Code 與舊快取 TSF DLL：文檔窗口、擁有者或 TSF 輸入範圍無法確定時隱藏待命浮窗，不用單一前景 PID 或語系推測。這些應用程式的 TSF 回呼順序以及同 HWND 欄位變化尚需實機驗證；舊 DLL 不提供跟隨證據。

「跟隨」以 Windows 的 [TSF 選用通知](https://learn.microsoft.com/windows/win32/api/msctf/nf-msctf-itfinputprocessorprofileactivationsink-onactivated)、[文字服務焦點](https://learn.microsoft.com/windows/win32/api/msctf/nf-msctf-itfkeyeventsink-onsetfocus) 及 [文件視圖 HWND](https://learn.microsoft.com/windows/win32/api/msctf/nf-msctf-itfcontextview-getwnd) 匯合確認。只讀取欄位的範圍類型，不交換文字、帳號或錄音。輸入環境無證據時，仍可選原有的短暫提示或全域顯示。

## 建置與檢查浮窗

在 Windows 安裝 Rust（stable，含 `cargo`）與 Visual Studio 的 C++ 工具；不再需要 .NET SDK 或 NuGet。浮窗是 Tauri 2 程式，執行時使用 Microsoft Edge WebView2 Runtime（Windows 11 已內建）。首次建置時 cargo 會從 crates.io 下載相依套件。

在 `app/src-tauri` 執行：

```powershell
cargo test
cargo build --release
```

開發版（`cargo build`、`cargo test`）只保留行號的除錯資訊，也不使用增量編譯，讓 `target` 資料夾小一點。錯誤訊息仍有檔名與行號，但偵錯工具看不到區域變數。需要增量編譯時，先設定環境變數 `CARGO_INCREMENTAL=1`。發行版的設定不受影響。

`cargo test` 涵蓋貼入規則、簡繁轉換與啟動參數等邏輯。測試成功不代表真實麥克風、線上辨識、Windows 焦點或 TSF 安裝已通過。

要看開發版在做什麼，在 `app/src-tauri` 執行 `dev-run.cmd`（先用 `cargo build` 建出 `target\debug\Tingzi.exe`）。腳本用 `TINGZI_RECORD_KEY` 讓開發版使用自己的單一執行個體名稱，不會把要求轉給已安裝的浮窗，兩者可同時開著。程式停住的原因與離開碼留在同一個視窗裡。

未設定 `TINGZI_RECORD_KEY` 時，腳本預設用 `devbuild`，錄音鍵是 `D`。開發版取變數值開頭的英文字母（`A`–`Z`，不分大小寫）當錄音鍵；儲存的修飾鍵若包含 Ctrl、Alt 或 Windows 鍵，就沿用該組合，否則使用預設的 Ctrl＋Alt。單一執行個體名稱分開，並不代表快捷鍵也分開：如果完整組合和已安裝版本相同，就會衝突。聽字也保留 Ctrl＋Alt＋E（語音改寫）、Ctrl＋Alt＋V（貼入草稿）與 Alt＋Shift＋Z（貼上上一則）；如果沿用的修飾鍵會組成其中一組，請改選其他字母。例如，在命令提示字元中把錄音鍵改成 `T`：

```bat
set "TINGZI_RECORD_KEY=T"
dev-run.cmd
set "TINGZI_RECORD_KEY="
```

要手動啟動剛建置的浮窗，執行建置輸出裡的 `Tingzi.exe`。已安裝的浮窗與開發版共用單一執行個體識別；先把環境變數 `TINGZI_RECORD_KEY` 設為一個字母（例如 `T`）再啟動，開發版會改用該字母當錄音鍵並使用另一組執行個體名稱，可以和已安裝的版本同時執行。`--show`、`--settings`、`--edit`、`--open-wav` 與 `--transcribe` 等啟動參數見[語音浮窗架構](architecture.md)的「開發與測試」。

AI 潤稿的評測句在 `app/src-tauri/refine-cases/cases.json`。`cargo test` 只確認回應的檢查不會擋掉合格的潤稿；要看真實模型處理口頭禪、改口與數字的表現，在填好潤稿服務的電腦上執行 `python app/src-tauri/refine-cases/try_refine.py <Tingzi.exe 的路徑>`，每一句會用到一次服務的額度。說明見 [AI 潤稿規格](../specs/ai-refine.md)的「評測句」。

開發版浮窗不會替你安裝 TSF。線上辨識已內建，不需要另備 `codex-asr.exe`，但需要這台電腦上可用的 Codex 登入。本機模式需要既有 Whisper 工具與模型。不要為測試提交這些私人檔案。

## 建置 macOS 版

macOS 版要在 Mac 上建置，需要 Rust、Python 3 與 Xcode 命令列工具：

```bash
bash macos/build.sh
```

腳本以 `cargo build --release --locked` 分別建置 `aarch64-apple-darwin` 與 `x86_64-apple-darwin`，用 `lipo` 合成一個執行檔，組出 `.build/macos/Tingzi.app`（執行檔、`Info.plist`、圖示、字音表 `phrases.txt` 與第三方聲明），做本機簽章，再用 `hdiutil` 做成 `Tingzi-<版本>-macos.dmg`（裡面是 `Tingzi.app` 與「應用程式」資料夾的捷徑）和它的 `.sha256`。需要用 rustup 安裝的 Rust。第三方聲明沿用 `windows/package_release.py` 的授權審核清單，遇到清單以外的授權字串會停下來。使用方式與目前的限制見 [macOS 說明](../../macos/README.md)。

在 Windows 上無法編譯 macOS 版（錄音與加密的相依套件需要 Apple 的工具與 SDK）。改動 `sys/mac.rs` 後，以推送到 GitHub 觸發的 macOS 工作流程確認編譯與測試。

## 完整建置與打包

`windows/build.cmd` 使用 Visual Studio 的 C++ x86 與 x64 工具、Windows SDK、`vswhere.exe`、資源編譯器與 Rust 的 `cargo`。它先建置 C++ 的文字服務與工具，再以 `cargo build --release --locked` 建置 `app/src-tauri`，把結果複製為套件裡的 `TingziFloat\TingziFloat.exe`，最後寫出 `cargo-metadata.json`。建置時會重新對應原始碼路徑，執行檔不含建置電腦的資料夾名稱。

從儲存庫根目錄執行。唯一的參數是輸出資料夾，可省略，預設為 `.build`：

```powershell
windows\build.cmd
python windows/package_release.py .build/package .build/Tingzi-<版本>-windows-x64.zip --cargo-metadata .build/cargo-metadata.json
```

再由 ZIP 做出單一安裝程式，需要 [Inno Setup](https://jrsoftware.org/isinfo.php) 6.3 以上：

```powershell
python windows/build_installer.py .build/Tingzi-<版本>-windows-x64.zip .build/installer
```

它解開 ZIP、逐一核對 `release-manifest.json` 的雜湊，再以 ISCC 編譯 `windows/installer/Tingzi.iss`，輸出 `Tingzi-Setup-<版本>-x64.exe` 與它的 `.sha256`。發行時兩個檔都要上傳到 GitHub Releases，檔名不要改：設定頁的「下載並安裝」靠 `Tingzi-Setup-` 開頭、`-x64.exe` 結尾找安裝程式，並用同名加 `.sha256` 的檔核對；少了 `.sha256` 就只開下載頁。升級時安裝程式會先關掉開著的語音浮窗（新舊版用同一個單一執行個體名稱），安裝完成後開啟新版。版號取自 ZIP 的清單，不必另外修改。安裝程式原封不動帶著 ZIP，在開始複製檔案前解開到暫存資料夾並執行 `InstallTingzi.cmd /quiet`（失敗時停止安裝、不登記應用程式清單，腳本的輸出寫進安裝記錄），所以註冊與升級的規則仍只寫在 `InstallTingzi.cmd` 與 `upgrade.cpp`；安裝程式只另外處理 WebView2 Runtime、應用程式清單的登記，以及解除安裝時是否刪除 `%LOCALAPPDATA%\Tingzi` 與 `HKCU\Software\Tingzi`。`AppId` 決定應用程式清單裡的那一筆，發行後不可更改。

發行新版時，改好版號（見下方）、把 `CHANGELOG.md` 的「尚未發行」改成該版並合併進 main 後，推送 `v<版本>` 標籤。`.github/workflows/release.yml` 會在 GitHub 的 Windows 電腦上建置、檢查安裝程式，再把 `Tingzi-Setup-<版本>-x64.exe` 和 `.sha256` 附到該標籤的**草稿** release。標籤和建置出來的版號不一致時會停下來。草稿的說明由 `.github/release_notes.py` 依 `.github/release-notes.md` 範本與 `CHANGELOG.md` 產生，寫法見[貢獻指南](../../CONTRIBUTING.md)的「發行說明」。草稿只有維護者看得到；補好摘要、升級須知與已知問題，按「Publish release」後使用者才看得到，設定頁的檢查更新也是從那時起才會找到它。也可以在 Actions 頁手動執行這個工作流程，指定已存在的標籤。

同一版重新安裝時，`upgrade.cpp` 遇到內容不同的程式檔，會先把舊檔改名（加上 `.replaced-<數字>`；執行中的程式和已載入的 DLL 也可以改名），再放入新檔；舊檔在沒有程式使用時刪除，或排到下次開機刪除。

`windows/package_release.py` 的介面如下：

```text
python windows/package_release.py <package-directory> <new-output.zip> --cargo-metadata <metadata.json>
```

`metadata.json` 是 `build.cmd` 以 `cargo metadata` 產生的檔案，須包含各 Rust 相依套件的 `packages` 清單與可讀取的 `manifest_path`。打包器讀取各依賴的授權檔（沒有附授權檔的套件改附 `windows/licenses/` 的標準全文），拒絕未審核的授權字串，建立 `THIRD-PARTY-NOTICES.txt`、檔案雜湊 manifest 與 ZIP 雜湊。既有輸出 ZIP 會被拒絕。打包器另會在輸入目錄寫入第三方聲明，測試時使用獨立 staging 目錄。

明列檔案不等於完整的隱私或授權審查。公開前仍須人工檢查 ZIP、來源歷史與第三方聲明。不要執行安裝腳本作為一般文件變更的驗證。

## 版本與授權界線

主分支的浮窗專案（`app/src-tauri`）、升級目錄與打包器均標記程式版本 `0.14.0`。

浮窗內建第三方 codex-asr 0.1.2。打包器把它與其他 Rust 相依套件的名稱、版本與授權記錄在套件的 `notices/rust-dependencies.json` 與 `THIRD-PARTY-NOTICES.txt`。專案以 MIT 授權公開（見 [LICENSE](../../LICENSE)）。發行檔不做程式碼簽章（不購買簽章憑證，見 [#8](https://github.com/skydreamer0/tingzi/issues/8)）；可重現建置尚未確認，實機驗收的進度記在 [#156](https://github.com/skydreamer0/tingzi/issues/156)。

可用 `git ls-files app windows docs assets` 重新列出受版控的檔案。`target/`、`.build/`、錄音、私人詞庫、模型與本機資料不屬於來源地圖。

## Windows 穩定候選：安裝回退與 4070 效能比對

- 在 GitHub Actions 手動執行 **Windows**（不是 **Release**），選固定候選分支並核對 run SHA。沿用既有 ZIP、安裝器和隔離安裝測試。候選乾淨安裝與官方舊包比較各用獨立的 Windows runner；手動執行另從 Windows PowerShell 5.1 啟動雜湊固定的官方舊包，再驗舊包→候選→移除候選→重裝舊包。舊包解檔失敗不得拿重製包冒充；候選乾淨安裝通過也不等於可回退。核對三個程式檔雜湊及設定、個人詞庫不變。若用可拋棄 VM，將候選 EXE、候選 ZIP 的 `.manifest.json`、舊 EXE 與官方 SHA-256 傳給 `windows/test_installer.ps1 -Installer <候選> -CandidateManifest <候選清單> -PreviousInstaller <舊版> -PreviousSha256 <官方雜湊>`。不能在日用 4070 執行此測試。
- 4070 實機另用同一音訊裝置、音量、引擎／語言、同一空白輸入欄，比對目前日用 EXE 與候選 EXE 的雜湊（即使顯示同版號）。Windows 版本／縮放、App 版本、音源樣本率、代理與編碼設定需一致。每版先暖機 3 次，再跑至少 30 句；同一組非敏感繁中、臺灣院名、醫藥詞、中英短句及少量稍長語句，分開記錄正常與密集切換。若尚未核准安裝／音源或同一引擎未就緒，標未執行，不用其他機器或測試音源冒充。
- 記錄快捷鍵到首字、停止到尾字 P50/P95、實際交付數、漏字／重字、CPU 時間差與 RAM 峰值；從既有診斷或受控測例另記佇列、連線重用與重取樣耗時，缺少觀測就留空。保留版本、計時與計數，不留錄音、識別原文、登入內容。先有同機基準再設改善門檻。
- 固定版本另外驗 Win+Space、隱藏與完全退出的浮窗恢復、取消／逾時／斷線後回原焦點，以及 #88 同一麥克風在 Codex 內建語音與聽字間三輪立即交還。任何誤貼、重複句尾、非預期收音、資料喪失或不能回退都阻擋正式替換。合成測試、隔離安裝器、實機出字與正式發布分開記錄。

[B2 與既有語音核心對齊](b2-core-alignment.md)記錄實際呼叫圖與需保留的隔離。
