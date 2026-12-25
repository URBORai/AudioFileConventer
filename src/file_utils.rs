use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

pub const MAX_PATH_LEN: usize = 250;

pub const SUPPORTED_EXTS: &[&str] = &[
    ".m4a", ".aac", ".caf", ".mp3", ".wav", ".flac", ".wma", ".ogg", ".mp4", ".mov", ".mkv", ".avi",
];

pub fn is_supported_file(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    let dot_ext = format!(".{}", ext.to_ascii_lowercase());
    SUPPORTED_EXTS.contains(&dot_ext.as_str())
}

/// Maps illegal cross-platform filename characters to full-width equivalents.
pub fn sanitize_filename(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        match ch {
            '?' => out.push('？'),
            '*' => out.push('＊'),
            ':' => out.push('：'),
            '<' => out.push('＜'),
            '>' => out.push('＞'),
            '|' => out.push('｜'),
            '"' => out.push('＂'),
            '/' => out.push('／'),
            '\\' => out.push('＼'),
            _ => out.push(ch),
        }
    }
    out
}

pub fn is_file_accessible(path: &Path) -> bool {
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 1024];
    f.read(&mut buf).is_ok()
}

pub fn get_ffmpeg_paths() -> (PathBuf, PathBuf) {
    #[cfg(windows)]
    let (ff_name, fp_name) = ("ffmpeg.exe", "ffprobe.exe");
    #[cfg(not(windows))]
    let (ff_name, fp_name) = ("ffmpeg", "ffprobe");

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let ff = dir.join(ff_name);
            let fp = dir.join(fp_name);
            if ff.exists() && fp.exists() {
                return (ff, fp);
            }
        }
    }

    let cwd_ff = PathBuf::from(ff_name);
    let cwd_fp = PathBuf::from(fp_name);
    if cwd_ff.exists() && cwd_fp.exists() {
        return (cwd_ff, cwd_fp);
    }

    #[cfg(all(windows, feature = "embed-ffmpeg"))]
    if let Some(paths) = ensure_embedded_ffmpeg() {
        return paths;
    }

    (cwd_ff, cwd_fp)
}

#[cfg(all(windows, feature = "embed-ffmpeg"))]
fn ensure_embedded_ffmpeg() -> Option<(PathBuf, PathBuf)> {
    const FFMPEG_GZ: &[u8] = include_bytes!("../assets/ffmpeg.exe.gz");
    const FFPROBE_GZ: &[u8] = include_bytes!("../assets/ffprobe.exe.gz");

    let base_dir = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("EasyAudioConverter")
        .join("bin");

    if std::fs::create_dir_all(&base_dir).is_err() {
        return None;
    }

    let ff_path = base_dir.join("ffmpeg.exe");
    let fp_path = base_dir.join("ffprobe.exe");

    if !ff_path.exists() && decompress_gz(FFMPEG_GZ, &ff_path).is_err() {
        return None;
    }
    if !fp_path.exists() && decompress_gz(FFPROBE_GZ, &fp_path).is_err() {
        return None;
    }

    Some((ff_path, fp_path))
}

#[cfg(all(windows, feature = "embed-ffmpeg"))]
fn decompress_gz(gz_bytes: &[u8], dst: &Path) -> std::io::Result<()> {
    use flate2::read::GzDecoder;
    let tmp = dst.with_extension("exe.tmp");
    let mut decoder = GzDecoder::new(gz_bytes);
    let mut out = File::create(&tmp)?;
    std::io::copy(&mut decoder, &mut out)?;
    drop(out);
    std::fs::rename(&tmp, dst)?;
    Ok(())
}

pub fn ffmpeg_exists(ffmpeg: &Path, ffprobe: &Path) -> bool {
    if ffmpeg.exists() && ffprobe.exists() {
        return true;
    }
    #[cfg(not(windows))]
    {
        // Allow PATH lookup when testing on Linux
        let has_ff = std::process::Command::new(ffmpeg)
            .arg("-version")
            .output()
            .is_ok();
        let has_fp = std::process::Command::new(ffprobe)
            .arg("-version")
            .output()
            .is_ok();
        has_ff && has_fp
    }
    #[cfg(windows)]
    {
        false
    }
}

/// Moves a file, falling back to copy + remove across different drives/filesystems.
pub fn move_file(src: &Path, dst: &Path) -> std::io::Result<()> {
    match std::fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(err) => {
            // Windows ERROR_NOT_SAME_DEVICE = 17, Unix EXDEV = 18
            if matches!(err.raw_os_error(), Some(17) | Some(18)) {
                std::fs::copy(src, dst)?;
                std::fs::remove_file(src)?;
                Ok(())
            } else {
                Err(err)
            }
        }
    }
}
