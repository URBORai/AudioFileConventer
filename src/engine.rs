use crate::file_utils::{
    is_file_accessible, move_file, sanitize_filename, MAX_PATH_LEN,
};
use crate::win_utils::{allow_sleep, check_disk_space, copy_file_times, prevent_sleep};
use chrono::Local;
use std::collections::VecDeque;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use uuid::Uuid;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[derive(Debug, Clone)]
pub struct FileItem {
    pub id: String,
    pub path: PathBuf,
    pub base_dir: Option<PathBuf>,
    pub status: String,
    pub size_str: String,
}

#[derive(Debug, Clone)]
pub enum EngineEvent {
    Start { id: String },
    Success { id: String, msg: String },
    Fail { id: String, path: PathBuf, msg: String },
    Progress { processed: usize, total: usize },
    Error(String),
    PauseRequest(String),
    Finished { cancelled: bool },
}

pub struct PauseController {
    paused: Mutex<bool>,
    cond: Condvar,
    pub stop: AtomicBool,
}

impl PauseController {
    pub fn new() -> Self {
        Self {
            paused: Mutex::new(false),
            cond: Condvar::new(),
            stop: AtomicBool::new(false),
        }
    }

    pub fn reset(&self) {
        self.stop.store(false, Ordering::SeqCst);
        let mut p = self.paused.lock().unwrap();
        *p = false;
    }

    pub fn pause(&self) {
        let mut p = self.paused.lock().unwrap();
        *p = true;
    }

    pub fn resume(&self) {
        let mut p = self.paused.lock().unwrap();
        *p = false;
        self.cond.notify_all();
    }

    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.resume();
    }

    pub fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    pub fn wait_if_paused(&self) {
        let mut p = self.paused.lock().unwrap();
        while *p && !self.is_stopped() {
            p = self.cond.wait(p).unwrap();
        }
    }
}

struct TempGuard(Option<PathBuf>);

impl Drop for TempGuard {
    fn drop(&mut self) {
        if let Some(ref path) = self.0 {
            if path.exists() {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

pub fn run_batch(
    ffmpeg_path: PathBuf,
    file_list: Vec<FileItem>,
    out_format: String,
    auto_vol: bool,
    out_dir: PathBuf,
    max_workers: usize,
    ctrl: Arc<PauseController>,
    tx: Sender<EngineEvent>,
) {
    ctrl.reset();
    prevent_sleep();

    let total_count = file_list.len();
    let total_size: u64 = file_list
        .iter()
        .filter_map(|f| std::fs::metadata(&f.path).ok().map(|m| m.len()))
        .sum();
    let req_space = ((total_size as f64) * 1.5) as u64;

    if !check_disk_space(&out_dir, req_space) {
        let _ = tx.send(EngineEvent::Error(
            "目標硬碟剩餘空間不足！(需來源總大小 1.5 倍)".to_string(),
        ));
        allow_sleep();
        let _ = tx.send(EngineEvent::Finished { cancelled: false });
        return;
    }

    let timestamp = Local::now().format("%Y%m%d_%H%M%S").to_string();
    let batch_out_dir = out_dir.join(format!("轉檔完成_{timestamp}"));

    let queue = Arc::new(Mutex::new(VecDeque::from(file_list)));
    let processed = Arc::new(AtomicUsize::new(0));
    let worker_count = max_workers.max(1).min(total_count.max(1));

    std::thread::scope(|scope| {
        for _ in 0..worker_count {
            let queue = Arc::clone(&queue);
            let processed = Arc::clone(&processed);
            let ctrl = Arc::clone(&ctrl);
            let tx = tx.clone();
            let ffmpeg_path = ffmpeg_path.clone();
            let out_format = out_format.clone();
            let batch_out_dir = batch_out_dir.clone();

            scope.spawn(move || loop {
                let item = {
                    let mut q = queue.lock().unwrap();
                    q.pop_front()
                };
                let Some(item) = item else {
                    break;
                };

                let (ok, msg) = convert_single_file(
                    &ffmpeg_path,
                    &item,
                    &out_format,
                    auto_vol,
                    &batch_out_dir,
                    &ctrl,
                    &tx,
                );

                if ok {
                    let _ = tx.send(EngineEvent::Success {
                        id: item.id.clone(),
                        msg,
                    });
                } else {
                    let _ = tx.send(EngineEvent::Fail {
                        id: item.id.clone(),
                        path: item.path.clone(),
                        msg,
                    });
                }

                let done = processed.fetch_add(1, Ordering::SeqCst) + 1;
                let _ = tx.send(EngineEvent::Progress {
                    processed: done,
                    total: total_count,
                });
            });
        }
    });

    allow_sleep();

    if batch_out_dir.exists() {
        if let Ok(mut entries) = std::fs::read_dir(&batch_out_dir) {
            if entries.next().is_none() {
                let _ = std::fs::remove_dir(&batch_out_dir);
            }
        }
    }

    let _ = tx.send(EngineEvent::Finished {
        cancelled: ctrl.is_stopped(),
    });
}

fn convert_single_file(
    ffmpeg_path: &Path,
    item: &FileItem,
    out_format: &str,
    auto_vol: bool,
    base_out_dir: &Path,
    ctrl: &Arc<PauseController>,
    tx: &Sender<EngineEvent>,
) -> (bool, String) {
    if ctrl.is_stopped() {
        return (false, "已取消".to_string());
    }

    let _ = tx.send(EngineEvent::Start {
        id: item.id.clone(),
    });
    ctrl.wait_if_paused();
    if ctrl.is_stopped() {
        return (false, "已取消".to_string());
    }

    if !is_file_accessible(&item.path) {
        return (false, "無法讀取 (可能被佔用或權限不足)".to_string());
    }

    if let Some(ext) = item.path.extension().and_then(|e| e.to_str()) {
        if format!(".{}", ext.to_ascii_lowercase()) == out_format.to_ascii_lowercase() && !auto_vol
        {
            return (true, "格式相同已略過".to_string());
        }
    }

    let src_stem = item
        .path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    let mut original_safe_name = sanitize_filename(src_stem);
    let mut safe_name = format!("{original_safe_name}{out_format}");

    let final_out_dir = compute_final_out_dir(&item.path, item.base_dir.as_deref(), base_out_dir);
    if let Err(e) = std::fs::create_dir_all(&final_out_dir) {
        ctrl.pause();
        let _ = tx.send(EngineEvent::PauseRequest(format!(
            "無法建立資料夾 {}\n檢查是否為磁碟機斷線！\n{}",
            final_out_dir.display(),
            e
        )));
        return (false, "I/O 錯誤".to_string());
    }

    let mut actual_out_dir = final_out_dir.clone();
    let mut final_out_path = actual_out_dir.join(&safe_name);
    if final_out_path.as_os_str().len() > MAX_PATH_LEN {
        actual_out_dir = base_out_dir.to_path_buf();
        final_out_path = actual_out_dir.join(&safe_name);
        if final_out_path.as_os_str().len() > MAX_PATH_LEN {
            original_safe_name = original_safe_name.chars().take(50).collect();
            safe_name = format!("{original_safe_name}{out_format}");
            final_out_path = actual_out_dir.join(&safe_name);
        }
    }

    let mut counter = 1usize;
    while final_out_path.exists() {
        safe_name = format!("{original_safe_name} ({counter}){out_format}");
        final_out_path = actual_out_dir.join(&safe_name);
        counter += 1;
    }

    let temp_out = std::env::temp_dir().join(format!("temp_conv_{}{}", Uuid::new_v4().simple(), out_format));
    let mut temp_guard = TempGuard(Some(temp_out.clone()));

    let mut cmd = Command::new(ffmpeg_path);
    cmd.arg("-y")
        .arg("-i")
        .arg(&item.path)
        .args(["-vn", "-map_metadata", "0"]);

    if auto_vol {
        cmd.args(["-af", "loudnorm=I=-16:TP=-1.5:LRA=11"]);
    }

    match out_format {
        ".mp3" => cmd.args(["-c:a", "libmp3lame", "-q:a", "0"]),
        ".wav" => cmd.args(["-c:a", "pcm_s16le"]),
        ".flac" => cmd.args(["-c:a", "flac"]),
        ".aac" | ".m4a" => cmd.args(["-c:a", "aac", "-b:a", "256k"]),
        ".ogg" => cmd.args(["-c:a", "libvorbis", "-q:a", "5"]),
        ".wma" => cmd.args(["-c:a", "wmav2", "-b:a", "192k"]),
        _ => &mut cmd,
    };

    cmd.arg(&temp_out)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x00004000;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(BELOW_NORMAL_PRIORITY_CLASS | CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (false, format!("無法啟動轉檔引擎: {e}")),
    };

    let status = loop {
        if ctrl.is_stopped() {
            let _ = child.kill();
            let _ = child.wait();
            return (false, "已取消".to_string());
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => std::thread::sleep(Duration::from_millis(250)),
            Err(e) => return (false, format!("等待轉檔程序失敗: {e}")),
        }
    };

    if !status.success() {
        return (false, "轉檔引擎回報錯誤".to_string());
    }
    if !temp_out.exists() {
        return (false, "無法產生檔案 (來源檔損毀或不含音軌)".to_string());
    }

    copy_file_times(&item.path, &temp_out);

    ctrl.wait_if_paused();
    if ctrl.is_stopped() {
        return (false, "已取消".to_string());
    }

    match move_file(&temp_out, &final_out_path) {
        Ok(()) => {
            temp_guard.0 = None;
            (true, "成功".to_string())
        }
        Err(e) => {
            if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::PermissionDenied) {
                ctrl.pause();
                let _ = tx.send(EngineEvent::PauseRequest(format!(
                    "來源異常，檢查是否已斷線\n錯誤: {e}"
                )));
                (false, "I/O 斷線".to_string())
            } else {
                (false, e.to_string())
            }
        }
    }
}

fn compute_final_out_dir(src_path: &Path, base_src_dir: Option<&Path>, base_out_dir: &Path) -> PathBuf {
    let Some(base) = base_src_dir else {
        return base_out_dir.to_path_buf();
    };
    let Some(parent) = src_path.parent() else {
        return base_out_dir.to_path_buf();
    };
    if let Ok(rel) = parent.strip_prefix(base) {
        if rel.as_os_str().is_empty() {
            base_out_dir.to_path_buf()
        } else {
            base_out_dir.join(rel)
        }
    } else {
        base_out_dir.to_path_buf()
    }
}
