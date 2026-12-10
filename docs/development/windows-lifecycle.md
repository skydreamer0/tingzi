# Windows：輸入法、語音浮窗與安裝後啟動

本候選從 601c09c 收斂，不取代 39beeb1 原始 B2 或既有日用版本。保留注音、各辨識引擎、全域語音快捷鍵及 Claude 服務閘門。

## 顯示狀態

Windows TSF 的 profile activation sink 只提供重新核對的時機。待命「跟隨」另要求目前前景執行緒／視窗擁有可核對的 TSF 編輯焦點、活躍的聽字設定檔和一般可輸入的範圍；不能用某個應用曾載入 DLL 推論目前輸入法。新版 DLL 以有生命週期的本機唯讀狀態回報，不送視窗文字，不要求開始錄音。失焦、選到其他 IME、來源不明或安全欄位時，不顯示跟隨的待命圖示。完成後的預覽、錯誤和進行中錄音由既有流程管理，切換輸入法不即席取消。短暫提示、完全隱藏、全域顯示仍可用，舊設定不轉成常駐。

對照 [OnActivated](https://learn.microsoft.com/en-us/windows/win32/api/msctf/nf-msctf-itfinputprocessorprofileactivationsink-onactivated) 與 [TSF Thread Manager](https://learn.microsoft.com/en-us/windows/win32/tsf/thread-manager)。在不同視窗層級或無可查輸入範圍的瀏覽器欄位，跟隨採保守狀態，並不阻止手動開啟、語音快捷鍵或一般注音。

## 版本與啟動回覆

安裝入口採固定的版本解析器。正常啟動以 Windows 原本安裝契約的 64 位元登錄與核對過的組件清單為準，不能從某個已載入的上版 DLL 推測目前語音程式路徑。包裝清單區分候選／正式通道、完整來源 SHA 與執行檔 SHA-256。僅當原生本機訊號接收和介面初始化成功後回報就緒；回覆只包含協定版本、PID、完整來源 SHA、正規化執行檔路徑和安裝／預覽範圍。啟動器另用 [GetNamedPipeServerProcessId](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-getnamedpipeserverprocessid) 與 OS 程序路徑核對回覆，不能只信同名、相同版號或資料列。沒有新常駐服務或新的自動下載機制。

## 驗收限制與放行

- Windows x64/x86 編譯、冷暖切入、不同輸入法前後切換、瀏覽器一般欄位／iframe／密碼欄、出現及隱藏時不搶焦點、原注音及全域快捷鍵。
- 先前正在運轉、同版號不同 SHA、重新登入、舊版 DLL 還在已開的應用程式、新開應用程式載入新版 DLL、其他預覽執行檔不得被關閉。
- 匯入、檔案替換及登錄失敗延用原回復機制。
- 升級前浮窗在跑時，安裝器傳 `/hold-upgrade` 給 `InstallTingzi.cmd`，`TingziVersion.exe upgrade --hold` 完成切換後保留交易資料夾（`v<版本>\.tingzi-upgrade-{GUID}`：`recovery.txt` 與所有被取代的原檔），印出資料夾名稱。安裝器在 Inno Setup 登記新版之前，以原使用者身分執行 `TingziLauncher.exe --verify-setup-startup`：
  - 0（新版程序已回報身分）：`TingziVersion.exe confirm <資料夾>` 釋放回復資料。
  - 2、3、5、7（登錄或檔案不符、無法建立程序、程序在回報前結束）：`TingziVersion.exe revert <資料夾>` 先還原登錄（逆序），再還原檔案，成功回 8（與 `InstallTingzi.cmd` 的「已還原」同一代碼）；跨版時目標版本目錄還原後若是空的就一併刪掉；接著重新開啟原本、雜湊相同的浮窗，安裝停止並說明已還原（Inno Setup 結束碼 7，記錄寫 `Automatic rollback completed`）。還原時任何登錄值已不是升級寫入的值就不動（12）；中途失敗保留交易資料夾（11）。`confirm`／`revert` 需要系統管理員權限，不足時回 13、什麼都不動。
  - 其他（逾時、無法以未提權身分核對、無法執行）：結果未知，不還原、保留交易資料夾，安裝結束碼 80。之後以系統管理員執行 `v<版本>\TingziVersion.exe revert <資料夾>` 可手動還原：「應用程式」清單的版本一併改回原版本；還在使用中的檔案（例如已被開著的程式載入的新版 DLL）與留空的版本目錄排到下次重新開機時刪除，輸出會寫 `removed at next restart`。
  - 錄音中：G3 已讓安裝器在停止舊浮窗前等錄音結束；還原只在新版程序已經結束時發生，所以不會打斷錄音。
- 啟動確認最多等 30 秒（一般從開始功能表開啟仍是 7.5 秒），慢電腦第一次啟動 WebView2 不會落入「結果未知」。
- 升級完成（不需確認的升級，或 `confirm` 之後）會清理：`earlier` 清單裡、登錄已不指向的舊版本目錄，先試著刪掉兩個 DLL，任一個還被開著的程式載入就整個目錄留到下次升級；DLL 都刪得掉才刪整個目錄（不跟隨連結）。目前版本目錄下其他 `.tingzi-upgrade-*` 交易資料夾（先前結果未知時保留的）也一併刪除，此後就不能再手動還原到那之前的版本。
- 安裝程式設 `SetupMutex=TingziSetupV1`，同時只有一個聽字安裝程式在跑。靜默安裝（自動更新）遇到錄音或辨識最多等 900 秒，仍在忙就停止安裝、不變更已安裝程式。
- 已安裝版本比安裝程式新時，`InitializeSetup` 說明並停止，不嘗試降級（0.12.1 起；0.12.0 以前的安裝程式沒有這項檢查）。
- `revert`／`confirm` 只接受目標版本目錄下的交易資料夾名稱；記錄裡的登錄值只能是 InprocServer32 預設值與語言設定檔的 `IconFile`、`Description`，檔案只能在 `%ProgramFiles%\Tingzi` 之下。
- 升級前浮窗沒有開著時不做啟動確認，也不保留回復資料。
- 舊 DLL 不會從別的 Windows 應用程式中強制卸載。測試時需要區分「磁碟及登錄已更新」「新開應用程式已載入新版」和「原本已開的應用程式仍持有舊 DLL」。
- 0.10.0 以前的 DLL 會直接啟動同一版本目錄下的 `TingziFloat\TingziFloat.exe`（0.11.0 起改經由根目錄的啟動器，依登錄找目前版本）。升級時把每個較舊版本目錄裡的浮窗程式當成「退役」項目移進交易資料夾：版本目錄與 DLL 留給還開著的宿主，但它們叫不起舊浮窗；還原時一併放回。移除程式時，沒有浮窗程式的已知版本目錄仍會被認出並刪除。其他使用者若在 HKCU Run 指向舊版浮窗路徑，登入時不會自動開啟，需從開始功能表開啟一次。
- GitHub 建置與隔離測具不取代 4070 本機的冷暖切換、升級回退與登入驗收；沒有用正式日用版當測試環境，不以 Draft 的安裝工件為可升級交付。
