# 長輩專用影音轉檔神器 (EasyAudioConverter - Rust 重寫版)

這是一個使用 **Rust (`eframe` / `egui` + `windows-sys`)** 重新打造的圖形化影音轉檔工具，底層採用 FFmpeg 作為轉檔核心。專為需要大量處理影音檔案的使用者設計，具備極度防呆的直覺操作介面與內建指引。

## ✨ 主要功能特色

1. **開箱即用（已內建 FFmpeg）**
   - `EasyAudioConverter.exe` 已內建壓縮後的 `ffmpeg.exe` 與 `ffprobe.exe`，首次啟動時會自動解壓至 `%LOCALAPPDATA%\EasyAudioConverter\bin\`，下載單一執行檔即可直接使用。
2. **拖曳加入與多選 (Drag & Drop)**
   - 支援將檔案或整個資料夾直接拖曳進視窗，自動遞迴掃描支援格式（`.mp3`, `.m4a`, `.aac`, `.caf`, `.wav`, `.flac`, `.wma`, `.ogg`, `.mp4`, `.mov`, `.mkv`, `.avi`）。
3. **多執行緒效能控制**
   - 內建 4 種模式預設（安靜 25%、平衡 50%、效能 75%、滿速 100%）與核心數滑桿，可依電腦效能自由調整。
4. **自動更名與防覆寫**
   - 會在目標資料夾建立 `轉檔完成_YYYYMMDD_HHMMSS` 子目錄，遇到同名檔案自動加上編號（如 `video (1).mp3`），絕不覆寫原檔，並保留原始檔案時間戳記。
5. **異常防護與一鍵重試**
   - 支援中途安全停止、隨身碟／外接硬碟斷線自動暫停等待插回、轉檔前二次確認清單，以及失敗時自動於桌面產生失敗報告清單。
6. **友善操作介面**
   - 內建「使用教學」導覽視窗與各項功能白話註解。
   - 支援字體大小縮放（`10 ~ 22 pt`）、**深色／淺色主題切換**、**彩虹漸層進度條**，並透過 `EasyConverterSettings.json` 自動記住個人偏好設定。
   - 轉檔完成自動發出 Windows Toast 系統通知。

## 🚀 如何使用

### Windows 使用者
前往 [Releases](https://github.com/URBORai/AudioFileConventer/releases/tag/v1.0.0-rs) 下載 `EasyAudioConverter.exe`，雙擊即可執行。

## 🛠️ 從原始碼編譯 (Linux 交叉編譯 Windows `.exe`)

```bash
# 1. 安裝 Windows MSVC target 與 cargo-xwin
rustup target add x86_64-pc-windows-msvc
cargo install cargo-xwin

# 2. 若需內嵌 FFmpeg，請先將 ffmpeg.exe.gz 與 ffprobe.exe.gz 放入 assets/
cargo xwin build --release --features embed-ffmpeg --target x86_64-pc-windows-msvc

# 若不內嵌 FFmpeg（使用同目錄外部 ffmpeg.exe / ffprobe.exe）
cargo xwin build --release --target x86_64-pc-windows-msvc
```

## 📁 專案架構
- `src/main.rs`：程式進入點、視窗設定、內嵌圖示與單一實例 Mutex 保護
- `src/app.rs`：`egui` 圖形介面、導覽視窗、深淺色主題與彩虹進度條
- `src/engine.rs`：多執行緒 FFmpeg 轉檔引擎與 I/O 暫停控制
- `src/win_utils.rs`：Windows API 封裝（防休眠、磁碟空間檢查、時間戳記保留、Toast 通知）
- `src/file_utils.rs`：檔名安全處理、內嵌 FFmpeg 解壓與跨磁碟搬移
- `src/settings.rs`：`EasyConverterSettings.json` 設定讀寫
- `build.rs` / `assets/`：Windows PE 圖示資源編譯設定
