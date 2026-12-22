//! Locating the shipped executables.
//!
//! Release builds only run tools from `<engine dir>/tools/`. Debug builds additionally
//! accept `EASYTOOLS_TOOLS_DIR` and finally `PATH`, so developers do not need a package.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Aria2c,
    YtDlp,
    Ffmpeg,
    Ffprobe,
    Deno,
}

impl Tool {
    pub const ALL: [Tool; 5] = [
        Tool::Aria2c,
        Tool::YtDlp,
        Tool::Ffmpeg,
        Tool::Ffprobe,
        Tool::Deno,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Tool::Aria2c => "aria2c",
            Tool::YtDlp => "yt-dlp",
            Tool::Ffmpeg => "ffmpeg",
            Tool::Ffprobe => "ffprobe",
            Tool::Deno => "deno",
        }
    }

    fn file_name(self) -> String {
        if cfg!(windows) {
            format!("{}.exe", self.name())
        } else {
            self.name().to_string()
        }
    }
}

pub fn locate(tool: Tool, engine_dir: &Path) -> Option<PathBuf> {
    let bundled = engine_dir.join("tools").join(tool.file_name());
    if bundled.is_file() {
        return Some(bundled);
    }
    if cfg!(debug_assertions) {
        if let Some(dir) = std::env::var_os("EASYTOOLS_TOOLS_DIR") {
            let p = PathBuf::from(dir).join(tool.file_name());
            if p.is_file() {
                return Some(p);
            }
        }
        if let Some(path) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path) {
                let p = dir.join(tool.file_name());
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    None
}
