//! A throwaway folder with files in it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use quarter_compat::{LoadOptions, Os, ProjectSetup};

static NEXT: AtomicUsize = AtomicUsize::new(0);

pub struct Dir(pub PathBuf);

impl Dir {
    pub fn new(files: &[(&str, &str)]) -> Dir {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let d = Dir(std::env::temp_dir().join(format!("quarter-compat-{}-{n}", std::process::id())).join("my amp"));
        std::fs::create_dir_all(&d.0).unwrap();
        for (f, text) in files {
            d.write(f, text.as_bytes());
        }
        d
    }

    pub fn write(&self, f: &str, text: &[u8]) {
        let p = self.0.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[allow(dead_code)]
    pub fn load(&self, os: Os) -> ProjectSetup {
        ProjectSetup::load_with(&self.0, &options(os))
    }

    /// The text with the folder's own path written as `ROOT`, and `/` in what
    /// follows it, so one expected line serves on every system.
    #[allow(dead_code)]
    pub fn short(&self, s: &str) -> String {
        let root = self.0.to_string_lossy();
        let mut parts = s.split(&*root);
        let mut out = parts.next().unwrap_or_default().to_string();
        for p in parts {
            let end = p.find(['\'', '"', ' ']).unwrap_or(p.len());
            out += "ROOT";
            out += &p[..end].replace('\\', "/");
            out += &p[end..];
        }
        out
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
    }
}

#[allow(dead_code)]
pub fn options(os: Os) -> LoadOptions {
    LoadOptions {
        os,
        env: [("CC".to_string(), "clang".to_string())].into(),
        home: Some(Path::new("/home/ada").to_path_buf()),
        user_settings: serde_json::Value::Null,
    }
}
