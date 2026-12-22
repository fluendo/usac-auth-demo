use std::path::{Path, PathBuf};

const VIDEO_SUFFIXES: [&str; 6] = ["mp4", "m4v", "mkv", "webm", "mov", "avi"];

/// Newest video in the media dir, so `docker compose up` starts with something loaded.
pub fn first_video(dir: &Path) -> Option<PathBuf> {
    let mut videos: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| {
                        VIDEO_SUFFIXES
                            .iter()
                            .any(|suffix| extension.eq_ignore_ascii_case(suffix))
                    })
        })
        .map(|path| {
            let modified = std::fs::metadata(&path)
                .and_then(|meta| meta.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            (modified, path)
        })
        .collect();

    videos.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    videos.into_iter().next().map(|(_, path)| path)
}

pub fn human_size(bytes: u64) -> String {
    const MB: u64 = 1024 * 1024;
    if bytes >= MB {
        format!("{:.0} MB", bytes as f64 / MB as f64)
    } else {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    }
}

#[cfg(test)]
mod tests {
    use super::first_video;

    #[test]
    fn ignores_non_video_files() {
        let dir = std::env::temp_dir().join(format!("usac-first-video-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        std::fs::write(dir.join("cover.jpg"), b"x").unwrap();
        std::fs::write(dir.join("clip.MKV"), b"x").unwrap();

        assert_eq!(first_video(&dir), Some(dir.join("clip.MKV")));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
