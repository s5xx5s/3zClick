use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Append-only run log. Always keeps lines in memory; also writes to a file when one could be opened.
pub struct Logger {
    file: Mutex<Option<File>>,
    pub path: Option<PathBuf>,
    lines: Mutex<Vec<String>>,
}

impl Logger {
    pub fn memory() -> Self {
        Logger {
            file: Mutex::new(None),
            path: None,
            lines: Mutex::new(Vec::new()),
        }
    }

    /// Opens `<base>\logs\<computer>-<stamp>.log`, falling back to `<fallback>\logs\…`.
    pub fn open(base: &Path, fallback: &Path, computer: &str, stamp: &str) -> Self {
        for dir in [base.join("logs"), fallback.join("logs")] {
            if std::fs::create_dir_all(&dir).is_err() {
                continue;
            }
            let p = dir.join(format!("{computer}-{stamp}.log"));
            if let Ok(f) = OpenOptions::new().create(true).append(true).open(&p) {
                return Logger {
                    file: Mutex::new(Some(f)),
                    path: Some(p),
                    lines: Mutex::new(Vec::new()),
                };
            }
        }
        Self::memory()
    }

    pub fn line(&self, s: &str) {
        self.lines.lock().unwrap().push(s.to_string());
        if let Some(f) = self.file.lock().unwrap().as_mut() {
            let _ = writeln!(f, "{s}");
        }
    }

    pub fn lines(&self) -> Vec<String> {
        self.lines.lock().unwrap().clone()
    }
}
