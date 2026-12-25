use crate::engine::{run_batch, EngineEvent, FileItem, PauseController};
use crate::file_utils::{ffmpeg_exists, get_ffmpeg_paths, is_supported_file};
use crate::settings::AppSettings;
use crate::win_utils::{get_desktop_dir, show_toast, SingletonGuard};
use chrono::Local;
use eframe::egui;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use walkdir::WalkDir;

const ADV_FORMATS: &[&str] = &[".aac", ".m4a", ".flac", ".ogg", ".wma"];

pub struct ConverterApp {
    _singleton: SingletonGuard,
    settings: AppSettings,
    ffmpeg_path: PathBuf,
    ffmpeg_ok: bool,
    ffmpeg_error_shown: bool,

    file_list: Vec<FileItem>,
    item_counter: usize,
    logs: Vec<String>,
    scroll_log_to_bottom: bool,

    status_text: String,
    progress: f32,
    is_converting: bool,
    failed_list: Vec<(PathBuf, String)>,

    ctrl: Arc<PauseController>,
    rx: Option<Receiver<EngineEvent>>,

    // Modals
    show_settings: bool,
    show_guide: bool,
    temp_workers: usize,

    show_confirm: bool,
    selected_confirm_ids: HashSet<String>,

    io_pause_msg: Option<String>,
    show_stop_confirm: bool,
    show_close_confirm: bool,
    allow_close: bool,
}

impl ConverterApp {
    pub fn new(cc: &eframe::CreationContext<'_>, singleton: SingletonGuard) -> Self {
        setup_cjk_fonts(&cc.egui_ctx);
        let settings = AppSettings::load();
        apply_theme(&cc.egui_ctx, settings.dark_mode);
        apply_font_size(&cc.egui_ctx, settings.font_size);

        let (ffmpeg_path, ffprobe_path) = get_ffmpeg_paths();
        let ffmpeg_ok = ffmpeg_exists(&ffmpeg_path, &ffprobe_path);
        let temp_workers = settings.max_workers;

        Self {
            _singleton: singleton,
            settings,
            ffmpeg_path,
            ffmpeg_ok,
            ffmpeg_error_shown: false,
            file_list: Vec::new(),
            item_counter: 0,
            logs: Vec::new(),
            scroll_log_to_bottom: false,
            status_text: "準備就緒，請先加入檔案".to_string(),
            progress: 0.0,
            is_converting: false,
            failed_list: Vec::new(),
            ctrl: Arc::new(PauseController::new()),
            rx: None,
            show_settings: false,
            show_guide: false,
            temp_workers,
            show_confirm: false,
            selected_confirm_ids: HashSet::new(),
            io_pause_msg: None,
            show_stop_confirm: false,
            show_close_confirm: false,
            allow_close: false,
        }
    }

    fn append_log(&mut self, msg: impl Into<String>) {
        self.logs.push(msg.into());
        self.scroll_log_to_bottom = true;
    }

    fn add_to_list(&mut self, path: PathBuf, base_dir: Option<PathBuf>) {
        if self.file_list.iter().any(|item| item.path == path) {
            return;
        }
        let id = format!("item_{}", self.item_counter);
        self.item_counter += 1;

        let size_str = match std::fs::metadata(&path) {
            Ok(m) => format!("{:.2} MB", (m.len() as f64) / (1024.0 * 1024.0)),
            Err(_) => "未知".to_string(),
        };

        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("未知檔案")
            .to_string();

        self.file_list.push(FileItem {
            id,
            path,
            base_dir,
            status: "等待中".to_string(),
            size_str: size_str.clone(),
        });
        self.append_log(format!("已加入檔案: {name} ({size_str})"));
    }

    fn add_path_recursive(&mut self, path: &Path) {
        if path.is_dir() {
            let base = path.to_path_buf();
            for entry in WalkDir::new(path).into_iter().filter_map(|e| e.ok()) {
                let p = entry.path();
                if p.is_file() && is_supported_file(p) {
                    self.add_to_list(p.to_path_buf(), Some(base.clone()));
                }
            }
        } else if path.is_file() && is_supported_file(path) {
            self.add_to_list(path.to_path_buf(), None);
        }
    }

    fn add_files_dialog(&mut self) {
        if let Some(files) = rfd::FileDialog::new().set_title("選擇影音檔案").pick_files() {
            for f in files {
                if is_supported_file(&f) {
                    self.add_to_list(f, None);
                }
            }
        }
    }

    fn add_folder_dialog(&mut self) {
        if let Some(folder) = rfd::FileDialog::new()
            .set_title("選擇包含影音的資料夾")
            .pick_folder()
        {
            self.add_path_recursive(&folder);
        }
    }

    fn select_out_dir(&mut self) {
        if let Some(dir) = rfd::FileDialog::new().set_title("選擇儲存資料夾").pick_folder() {
            self.settings.out_dir = dir.to_string_lossy().to_string();
            self.settings.save();
        }
    }

    fn start_conversion(&mut self) {
        if self.file_list.is_empty() {
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Warning)
                .set_title("提示")
                .set_description("請先加入檔案或資料夾！")
                .show();
            return;
        }
        if self.settings.out_dir.trim().is_empty() {
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Warning)
                .set_title("提示")
                .set_description("請先選擇儲存位置！")
                .show();
            return;
        }
        self.selected_confirm_ids.clear();
        self.show_confirm = true;
    }

    fn execute_conversion(&mut self) {
        if self.file_list.is_empty() {
            self.append_log("轉檔清單為空，已取消轉檔。");
            return;
        }
        self.settings.save();
        self.is_converting = true;
        self.failed_list.clear();
        for item in &mut self.file_list {
            item.status = "處理中...".to_string();
        }
        self.status_text = "轉檔中，請稍候...".to_string();
        self.progress = 0.0;
        self.logs.clear();
        self.append_log("=== 開始轉檔 ===");

        let actual_format = if self.settings.format == "advanced" {
            self.settings.adv_format.clone()
        } else {
            self.settings.format.clone()
        };

        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);

        let ffmpeg_path = self.ffmpeg_path.clone();
        let file_list = self.file_list.clone();
        let auto_vol = self.settings.auto_vol != 0;
        let out_dir = PathBuf::from(&self.settings.out_dir);
        let max_workers = self.settings.max_workers;
        let ctrl = Arc::clone(&self.ctrl);

        std::thread::spawn(move || {
            run_batch(
                ffmpeg_path,
                file_list,
                actual_format,
                auto_vol,
                out_dir,
                max_workers,
                ctrl,
                tx,
            );
        });
    }

    fn poll_engine_events(&mut self) {
        let Some(rx) = self.rx.take() else {
            return;
        };
        let mut finished = false;
        while let Ok(ev) = rx.try_recv() {
            match ev {
                EngineEvent::Start { id } => {
                    let name = self
                        .file_list
                        .iter()
                        .find(|i| i.id == id)
                        .and_then(|i| i.path.file_name())
                        .and_then(|n| n.to_str())
                        .unwrap_or(&id)
                        .to_string();
                    self.append_log(format!("[開始] 正在處理: {name}"));
                }
                EngineEvent::Success { id, msg } => {
                    let name = self
                        .file_list
                        .iter()
                        .find(|i| i.id == id)
                        .and_then(|i| i.path.file_name())
                        .and_then(|n| n.to_str())
                        .unwrap_or(&id)
                        .to_string();
                    if msg == "格式相同已略過" {
                        self.append_log(format!("[略過] {name} - 格式相同"));
                    } else {
                        self.append_log(format!("[成功] {name}"));
                    }
                    self.file_list.retain(|i| i.id != id);
                }
                EngineEvent::Fail { id, path, msg } => {
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(&id)
                        .to_string();
                    self.append_log(format!("[失敗] {name} - 原因: {msg}"));
                    if let Some(item) = self.file_list.iter_mut().find(|i| i.id == id) {
                        item.status = "失敗".to_string();
                    }
                    self.failed_list.push((path, msg));
                }
                EngineEvent::Progress { processed, total } => {
                    self.status_text = format!("轉檔進度: {processed} / {total}");
                    if total > 0 {
                        self.progress = (processed as f32) / (total as f32);
                    }
                }
                EngineEvent::Error(msg) => {
                    self.append_log(format!("錯誤: {msg}"));
                    rfd::MessageDialog::new()
                        .set_level(rfd::MessageLevel::Error)
                        .set_title("錯誤")
                        .set_description(&msg)
                        .show();
                }
                EngineEvent::PauseRequest(msg) => {
                    self.append_log(format!("發生 I/O 錯誤，暫停中: {msg}"));
                    self.io_pause_msg = Some(msg);
                }
                EngineEvent::Finished { cancelled } => {
                    finished = true;
                    self.is_converting = false;
                    if cancelled {
                        self.status_text = "已取消。".to_string();
                        show_toast("轉檔取消", "任務已手動終止。");
                    } else if self.failed_list.is_empty() {
                        self.status_text = "✅ 所有檔案轉檔完成！".to_string();
                        show_toast("轉檔完成", "所有檔案已順利處理完畢！");
                    } else {
                        self.status_text =
                            format!("⚠️ 完成，但有 {} 個失敗。", self.failed_list.len());
                        self.export_failed_report();
                        show_toast("轉檔完成 (部分失敗)", "請查看桌面失敗清單報告。");
                    }
                }
            }
        }
        if !finished {
            self.rx = Some(rx);
        }
    }

    fn export_failed_report(&self) {
        let desktop = get_desktop_dir();
        let timestamp = Local::now().format("%Y%m%d_%H%M%S").to_string();
        let report_path = desktop.join(format!("轉檔失敗清單_{timestamp}.txt"));
        let mut content = format!("--- 影音轉檔失敗報告 ({timestamp}) ---\n\n");
        for (path, msg) in &self.failed_list {
            content.push_str(&format!("檔案: {}\n原因: {}\n\n", path.display(), msg));
        }
        let _ = std::fs::write(report_path, content);
    }

    fn retry_failed(&mut self) {
        self.file_list.retain(|item| item.status == "失敗");
        for item in &mut self.file_list {
            item.status = "等待重試".to_string();
        }
        self.selected_confirm_ids.clear();
        self.show_confirm = true;
    }

    fn adjust_font(&mut self, ctx: &egui::Context, delta: f32) {
        let new_size = (self.settings.font_size + delta).clamp(10.0, 22.0);
        if (new_size - self.settings.font_size).abs() > f32::EPSILON {
            self.settings.font_size = new_size;
            apply_font_size(ctx, new_size);
            self.settings.save();
        }
    }
}

impl eframe::App for ConverterApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.ffmpeg_ok && !self.ffmpeg_error_shown {
            self.ffmpeg_error_shown = true;
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("嚴重錯誤")
                .set_description("找不到轉檔核心 (ffmpeg.exe)！\n請確認程式完整性。")
                .show();
            self.allow_close = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close {
            if self.is_converting {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.show_close_confirm = true;
            } else {
                self.settings.save();
            }
        }

        // Handle dropped files/folders
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        for p in dropped {
            self.add_path_recursive(&p);
        }

        self.poll_engine_events();
        if self.is_converting {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }

        // Top bar
        egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("字體大小 ({} pt):", self.settings.font_size as i32));
                if ui.button("放大").clicked() {
                    self.adjust_font(ctx, 2.0);
                }
                if ui.button("縮小").clicked() {
                    self.adjust_font(ctx, -2.0);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("設定").clicked() {
                        self.temp_workers = self.settings.max_workers;
                        self.show_settings = true;
                    }
                    if ui.button("使用教學").clicked() {
                        self.show_guide = true;
                    }
                    let theme_lbl = if self.settings.dark_mode {
                        "淺色模式"
                    } else {
                        "深色模式"
                    };
                    if ui.button(theme_lbl).clicked() {
                        self.settings.dark_mode = !self.settings.dark_mode;
                        apply_theme(ctx, self.settings.dark_mode);
                        self.settings.save();
                    }
                });
            });
            ui.add_space(6.0);
        });

        // Bottom log panel
        egui::TopBottomPanel::bottom("log_panel")
            .resizable(true)
            .default_height(220.0)
            .min_height(120.0)
            .show(ctx, |ui| {
                ui.add_space(4.0);
                ui.strong("詳細執行紀錄 (Log)");
                ui.separator();
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .stick_to_bottom(self.scroll_log_to_bottom)
                    .show(ui, |ui| {
                        for line in &self.logs {
                            ui.label(line);
                        }
                    });
                self.scroll_log_to_bottom = false;
            });

        // Main center area
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
            ui.columns(2, |cols| {
                // Left column: 3 steps
                cols[0].group(|ui| {
                    ui.strong("第一步：選擇檔案");
                    ui.add_space(6.0);
                    ui.columns(2, |btns| {
                        if btns[0]
                            .add_sized([btns[0].available_width(), 40.0], egui::Button::new("加入影音檔案"))
                            .clicked()
                        {
                            self.add_files_dialog();
                        }
                        btns[0].small("*可拖曳或多選");

                        if btns[1]
                            .add_sized([btns[1].available_width(), 40.0], egui::Button::new("加入整個資料夾"))
                            .clicked()
                        {
                            self.add_folder_dialog();
                        }
                        btns[1].small("*自動找出所有影音");
                    });
                });

                cols[0].add_space(8.0);
                cols[0].group(|ui| {
                    ui.strong("第二步：儲存位置");
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let mut out_display = self.settings.out_dir.clone();
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("瀏覽...").clicked() {
                                self.select_out_dir();
                            }
                            let w = ui.available_width().max(80.0);
                            ui.add_enabled(
                                false,
                                egui::TextEdit::singleline(&mut out_display).desired_width(w),
                            );
                        });
                    });
                    ui.small("（轉檔後會自動在此建立「轉檔完成_日期時間」資料夾，絕不覆蓋原檔）");
                });

                cols[0].add_space(8.0);
                cols[0].group(|ui| {
                    ui.strong("第三步：格式設定");
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.radio_value(&mut self.settings.format, ".mp3".to_string(), "轉成 MP3 (最通用)");
                        ui.small("（適合手機、車用音響、Line 分享）");
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.radio_value(&mut self.settings.format, ".wav".to_string(), "轉成 WAV (無損音質)");
                        ui.small("（音質最佳但檔案較大）");
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.radio_value(
                            &mut self.settings.format,
                            "advanced".to_string(),
                            "其他格式:",
                        );
                        ui.add_enabled_ui(self.settings.format == "advanced", |ui| {
                            egui::ComboBox::from_id_salt("adv_fmt")
                                .selected_text(&self.settings.adv_format)
                                .show_ui(ui, |ui| {
                                    for fmt in ADV_FORMATS {
                                        ui.selectable_value(
                                            &mut self.settings.adv_format,
                                            (*fmt).to_string(),
                                            *fmt,
                                        );
                                    }
                                });
                        });
                        ui.small("（進階：aac / m4a / flac / ogg / wma）");
                    });
                    ui.add_space(4.0);
                    let mut auto_vol = self.settings.auto_vol != 0;
                    if ui.checkbox(&mut auto_vol, "自動增強音量").changed() {
                        self.settings.auto_vol = if auto_vol { 1 } else { 0 };
                    }
                    ui.small("（自動把太小聲或大小不一的錄音調整至舒適一致的音量）");
                });

                // Right column: execution zone
                cols[1].group(|ui| {
                    ui.strong("執行區");
                    ui.add_space(8.0);

                    ui.vertical_centered(|ui| {
                        let status_color = if self.settings.dark_mode {
                            egui::Color32::from_rgb(100, 181, 246)
                        } else {
                            egui::Color32::from_rgb(0, 70, 200)
                        };
                        ui.colored_label(status_color, &self.status_text);
                    });
                    ui.add_space(6.0);
                    draw_rainbow_progress(ui, self.progress, self.settings.dark_mode);
                    ui.add_space(12.0);

                    let w = ui.available_width();
                    let start_fill = if self.settings.dark_mode {
                        egui::Color32::from_rgb(40, 110, 60)
                    } else {
                        egui::Color32::from_rgb(212, 237, 218)
                    };
                    let start_btn = egui::Button::new("開始轉檔")
                        .fill(start_fill)
                        .min_size(egui::vec2(w, 48.0));
                    if ui.add_enabled(!self.is_converting, start_btn).clicked() {
                        self.start_conversion();
                    }
                    ui.small("（點擊後會先跳出清單讓您再次確認，確定後才開始）");
                    ui.add_space(6.0);
                    if ui
                        .add_enabled(
                            self.is_converting,
                            egui::Button::new("停止轉檔").min_size(egui::vec2(w, 40.0)),
                        )
                        .clicked()
                    {
                        self.show_stop_confirm = true;
                    }
                    ui.small("（轉檔中途可隨時安全取消，不會損壞原始檔案）");
                    ui.add_space(6.0);
                    let has_failed = !self.is_converting && !self.failed_list.is_empty();
                    if ui
                        .add_enabled(
                            has_failed,
                            egui::Button::new("重試失敗項目").min_size(egui::vec2(w, 36.0)),
                        )
                        .clicked()
                    {
                        self.retry_failed();
                    }
                    ui.small("（若有部分檔案失敗，可點擊此鍵只重試失敗的項目）");
                });
            });
                });
        });

        self.render_modals(ctx);
    }
}

impl ConverterApp {
    fn render_modals(&mut self, ctx: &egui::Context) {
        // Guide modal
        if self.show_guide {
            egui::Window::new("使用教學（操作導覽）")
                .collapsible(false)
                .resizable(false)
                .min_width(540.0)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.strong("只要 4 個步驟即可完成轉檔：");
                    ui.add_space(8.0);
                    ui.label("1. 第一步【選擇檔案】：點「加入影音檔案」或「加入整個資料夾」，也可以直接把檔案/資料夾拖曳到視窗內。");
                    ui.label("   （支援 mp3、m4a、aac、wav、flac、ogg、wma、mp4、mov、mkv、avi）");
                    ui.add_space(6.0);
                    ui.label("2. 第二步【儲存位置】：點「瀏覽...」選擇轉檔後要存放的資料夾。");
                    ui.label("   （程式會自動建立「轉檔完成_日期時間」子資料夾，遇到同名檔案會自動加編號，絕不覆蓋原檔）");
                    ui.add_space(6.0);
                    ui.label("3. 第三步【格式設定】：一般建議選「MP3 (最通用)」，若檔案太小聲可勾選「自動增強音量」。");
                    ui.add_space(6.0);
                    ui.label("4. 第四步【開始轉檔】：按下右側「開始轉檔」，在確認清單核對無誤後點「確認轉檔」即可。");
                    ui.add_space(8.0);
                    ui.separator();
                    ui.small("貼心提醒：若轉檔到隨身碟時不慎拔除，程式會自動暫停等待您插回；字體太小可按左上角「放大」，電腦若覺得卡頓可點右上角「設定」調降核心數。");
                    ui.add_space(10.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("我知道了").clicked() {
                            self.show_guide = false;
                        }
                    });
                });
        }

        // Settings modal
        if self.show_settings {
            let max_c = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4);
            egui::Window::new("效能設定")
                .collapsible(false)
                .resizable(false)
                .min_width(440.0)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label("選擇運作模式或手動調整核心數：");
                    ui.add_space(8.0);
                    ui.columns(4, |cols| {
                        let p25 = ((max_c as f64) * 0.25).floor().max(1.0) as usize;
                        let p50 = ((max_c as f64) * 0.50).floor().max(1.0) as usize;
                        let p75 = ((max_c as f64) * 0.75).floor().max(1.0) as usize;
                        if cols[0]
                            .add_sized([cols[0].available_width(), 32.0], egui::Button::new("安靜 (25%)"))
                            .clicked()
                        {
                            self.temp_workers = p25;
                        }
                        if cols[1]
                            .add_sized([cols[1].available_width(), 32.0], egui::Button::new("平衡 (50%)"))
                            .clicked()
                        {
                            self.temp_workers = p50;
                        }
                        if cols[2]
                            .add_sized([cols[2].available_width(), 32.0], egui::Button::new("效能 (75%)"))
                            .clicked()
                        {
                            self.temp_workers = p75;
                        }
                        if cols[3]
                            .add_sized([cols[3].available_width(), 32.0], egui::Button::new("滿速 (100%)"))
                            .clicked()
                        {
                            self.temp_workers = max_c;
                        }
                    });
                    ui.add_space(12.0);
                    ui.scope(|ui| {
                        let slider_w = (ui.available_width() - 95.0).max(200.0);
                        ui.style_mut().spacing.slider_width = slider_w;
                        ui.add(
                            egui::Slider::new(&mut self.temp_workers, 1..=max_c)
                                .text("核心"),
                        );
                    });
                    ui.add_space(6.0);
                    ui.vertical_centered(|ui| {
                        ui.strong(format!("目前設定：{} 核心", self.temp_workers));
                    });
                    ui.add_space(12.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("取消").clicked() {
                            self.show_settings = false;
                        }
                        if ui.button("儲存設定").clicked() {
                            self.settings.max_workers = self.temp_workers;
                            self.settings.save();
                            self.show_settings = false;
                        }
                    });
                });
        }

        // Confirmation dialog
        if self.show_confirm {
            egui::Window::new("二次確認 - 待轉檔清單")
                .collapsible(false)
                .default_size([760.0, 460.0])
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        if ui.button("移除選取項目").clicked()
                            || ui.input(|i| i.key_pressed(egui::Key::Delete))
                        {
                            let sel = &self.selected_confirm_ids;
                            self.file_list.retain(|item| !sel.contains(&item.id));
                            self.selected_confirm_ids.clear();
                        }
                        ui.small("(點選列可選取，按 Delete 或按鈕可移除)");
                    });
                    ui.separator();

                    egui::ScrollArea::vertical()
                        .max_height(320.0)
                        .show(ui, |ui| {
                            egui::Grid::new("confirm_grid")
                                .striped(true)
                                .num_columns(3)
                                .show(ui, |ui| {
                                    ui.strong("檔案路徑");
                                    ui.strong("大小");
                                    ui.strong("狀態");
                                    ui.end_row();

                                    for item in &self.file_list {
                                        let is_sel = self.selected_confirm_ids.contains(&item.id);
                                        let path_str = item.path.to_string_lossy().to_string();
                                        if ui.selectable_label(is_sel, path_str).clicked() {
                                            if is_sel {
                                                self.selected_confirm_ids.remove(&item.id);
                                            } else {
                                                self.selected_confirm_ids.insert(item.id.clone());
                                            }
                                        }
                                        ui.label(&item.size_str);
                                        ui.label(&item.status);
                                        ui.end_row();
                                    }
                                });
                        });

                    ui.separator();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let cancel_btn = egui::Button::new("取消")
                            .fill(egui::Color32::from_rgb(248, 215, 218));
                        if ui.add(cancel_btn).clicked() {
                            self.show_confirm = false;
                        }
                        let ok_btn = egui::Button::new("確認轉檔")
                            .fill(egui::Color32::from_rgb(212, 237, 218));
                        if ui.add(ok_btn).clicked() {
                            self.show_confirm = false;
                            self.execute_conversion();
                        }
                    });
                });
        }

        // I/O Error Pause dialog
        if let Some(msg) = self.io_pause_msg.clone() {
            egui::Window::new("⚠️ 儲存裝置異常中斷 ⚠️")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.colored_label(
                        egui::Color32::RED,
                        format!("{msg}\n\n請將隨身碟插回，或排除問題後點擊繼續。"),
                    );
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if ui.button("✅ 我已插好，繼續執行").clicked() {
                            self.ctrl.resume();
                            self.io_pause_msg = None;
                        }
                        if ui.button("❌ 放棄本次任務").clicked() {
                            self.ctrl.request_stop();
                            self.io_pause_msg = None;
                        }
                    });
                });
        }

        // Stop confirmation dialog
        if self.show_stop_confirm {
            egui::Window::new("確認")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label("確定要取消目前的轉檔任務嗎？");
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.button("確定取消").clicked() {
                            self.ctrl.request_stop();
                            self.status_text = "正在取消中...".to_string();
                            self.show_stop_confirm = false;
                        }
                        if ui.button("繼續轉檔").clicked() {
                            self.show_stop_confirm = false;
                        }
                    });
                });
        }

        // Close confirmation dialog
        if self.show_close_confirm {
            egui::Window::new("警告")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label("轉檔正在進行中，確定要強制關閉程式嗎？\n這將會中斷所有進度！");
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.button("強制關閉").clicked() {
                            self.ctrl.request_stop();
                            self.settings.save();
                            self.allow_close = true;
                            self.show_close_confirm = false;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        if ui.button("取消").clicked() {
                            self.show_close_confirm = false;
                        }
                    });
                });
        }
    }
}

fn apply_theme(ctx: &egui::Context, dark: bool) {
    if dark {
        ctx.options_mut(|o| o.theme_preference = egui::ThemePreference::Dark);
        ctx.set_theme(egui::Theme::Dark);
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = egui::Color32::from_rgb(30, 32, 36);
        visuals.window_fill = egui::Color32::from_rgb(36, 39, 44);
        visuals.widgets.inactive.weak_bg_fill = egui::Color32::from_rgb(52, 56, 64);
        visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(52, 56, 64);
        visuals.widgets.inactive.bg_stroke =
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(90, 96, 108));
        visuals.widgets.inactive.fg_stroke =
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(235, 238, 242));
        visuals.widgets.hovered.weak_bg_fill = egui::Color32::from_rgb(66, 80, 102);
        visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(66, 80, 102);
        visuals.widgets.hovered.bg_stroke =
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(110, 160, 230));
        visuals.widgets.hovered.fg_stroke =
            egui::Stroke::new(1.0_f32, egui::Color32::WHITE);
        visuals.widgets.active.weak_bg_fill = egui::Color32::from_rgb(76, 98, 130);
        visuals.widgets.active.bg_fill = egui::Color32::from_rgb(76, 98, 130);
        ctx.set_visuals_of(egui::Theme::Dark, visuals.clone());
        ctx.set_visuals(visuals);
    } else {
        ctx.options_mut(|o| o.theme_preference = egui::ThemePreference::Light);
        ctx.set_theme(egui::Theme::Light);
        let mut visuals = egui::Visuals::light();
        visuals.widgets.inactive.weak_bg_fill = egui::Color32::from_rgb(240, 242, 245);
        visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(240, 242, 245);
        visuals.widgets.inactive.bg_stroke =
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(160, 170, 180));
        visuals.widgets.inactive.fg_stroke =
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(20, 20, 20));
        visuals.widgets.hovered.weak_bg_fill = egui::Color32::from_rgb(220, 232, 248);
        visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(220, 232, 248);
        visuals.widgets.hovered.bg_stroke =
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(80, 130, 200));
        visuals.widgets.hovered.fg_stroke =
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(10, 10, 10));
        visuals.widgets.active.weak_bg_fill = egui::Color32::from_rgb(195, 215, 240);
        visuals.widgets.active.bg_fill = egui::Color32::from_rgb(195, 215, 240);
        visuals.widgets.active.fg_stroke =
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(10, 10, 10));
        ctx.set_visuals_of(egui::Theme::Light, visuals.clone());
        ctx.set_visuals(visuals);
    }
}

fn draw_rainbow_progress(ui: &mut egui::Ui, progress: f32, dark_mode: bool) {
    let p = progress.clamp(0.0, 1.0);
    let desired_size = egui::vec2(ui.available_width(), 24.0);
    let (rect, _) = ui.allocate_exact_size(desired_size, egui::Sense::hover());

    let track_fill = if dark_mode {
        egui::Color32::from_rgb(44, 48, 54)
    } else {
        egui::Color32::from_rgb(230, 233, 238)
    };
    let border_col = if dark_mode {
        egui::Color32::from_rgb(90, 96, 108)
    } else {
        egui::Color32::from_rgb(170, 178, 188)
    };

    ui.painter().rect(
        rect,
        egui::Rounding::same(6.0),
        track_fill,
        egui::Stroke::new(1.0_f32, border_col),
    );

    if p > 0.002 {
        let fill_w = (rect.width() - 2.0) * p;
        let fill_rect = egui::Rect::from_min_size(
            egui::pos2(rect.left() + 1.0, rect.top() + 1.0),
            egui::vec2(fill_w.max(2.0), rect.height() - 2.0),
        );
        let mut mesh = egui::Mesh::default();
        let segments = 24usize;
        for i in 0..=segments {
            let t_local = (i as f32) / (segments as f32);
            let x = egui::lerp(fill_rect.left()..=fill_rect.right(), t_local);
            let hue = (t_local * p) * 0.82; // Red -> Orange -> Yellow -> Green -> Cyan -> Blue -> Violet
            let col = egui::ecolor::Hsva::new(hue, 0.82, 0.92, 1.0).into();
            mesh.colored_vertex(egui::pos2(x, fill_rect.top()), col);
            mesh.colored_vertex(egui::pos2(x, fill_rect.bottom()), col);
            if i > 0 {
                let base = ((i - 1) * 2) as u32;
                mesh.add_triangle(base, base + 1, base + 2);
                mesh.add_triangle(base + 1, base + 3, base + 2);
            }
        }
        ui.painter().add(egui::Shape::mesh(mesh));
    }

    let pct_text = format!("{:.0}%", p * 100.0);
    let text_col = if dark_mode {
        egui::Color32::WHITE
    } else {
        egui::Color32::from_rgb(20, 20, 20)
    };
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        pct_text,
        egui::TextStyle::Body.resolve(ui.style()),
        text_col,
    );
}

fn apply_font_size(ctx: &egui::Context, base_size: f32) {
    let mut style = (*ctx.style()).clone();
    style.text_styles.insert(
        egui::TextStyle::Body,
        egui::FontId::proportional(base_size),
    );
    style.text_styles.insert(
        egui::TextStyle::Button,
        egui::FontId::proportional(base_size),
    );
    style.text_styles.insert(
        egui::TextStyle::Heading,
        egui::FontId::proportional(base_size * 1.25),
    );
    style.text_styles.insert(
        egui::TextStyle::Small,
        egui::FontId::proportional((base_size * 0.8).max(9.0)),
    );
    ctx.set_style(style);
}

fn setup_cjk_fonts(ctx: &egui::Context) {
    let candidates: &[&str] = &[
        r"C:\Windows\Fonts\msjh.ttc",
        r"C:\Windows\Fonts\msjhbd.ttc",
        r"C:\Windows\Fonts\mingliu.ttc",
        r"C:\Windows\Fonts\simsun.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
    ];

    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            let mut fonts = egui::FontDefinitions::default();
            fonts.font_data.insert(
                "cjk_font".to_owned(),
                egui::FontData::from_owned(bytes).into(),
            );
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "cjk_font".to_owned());
            fonts
                .families
                .entry(egui::FontFamily::Monospace)
                .or_default()
                .push("cjk_font".to_owned());
            ctx.set_fonts(fonts);
            return;
        }
    }
}
