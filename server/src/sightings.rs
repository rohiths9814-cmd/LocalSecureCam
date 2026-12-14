//! People seen by person detection, kept beside the day's clips:
//!   <recordings_dir>/<camera>/<YYYY-MM-DD>/people/<HH-MM-SS>.jpg   (marked picture)
//!   <recordings_dir>/<camera>/<YYYY-MM-DD>/people/people.jsonl     (one line each)
//! They live in the date folder, so old ones go when old footage is cleaned up.

use crate::library::date_dir;
use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

const LIST: &str = "people.jsonl";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sighting {
    pub at: NaiveDateTime,
    /// The best score among the people in the picture (0 to 1).
    pub score: f32,
    /// How many people were in the picture.
    pub count: usize,
    /// The picture's file name inside the people folder.
    pub picture: String,
}

pub fn people_dir(root: &Path, camera: &str, at: NaiveDateTime) -> PathBuf {
    date_dir(root, camera, at.date()).join("people")
}

/// A picture name we wrote: "HH-MM-SS.jpg", or "HH-MM-SS-N.jpg" when two
/// fall in the same second. Anything else is refused, which keeps path
/// tricks out of file lookups.
pub fn is_picture_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".jpg") else {
        return false;
    };
    if !stem.is_ascii() || stem.len() < 8 {
        return false;
    }
    let (time, extra) = stem.split_at(8);
    let b = time.as_bytes();
    let time_ok = b.len() == 8
        && b.iter().enumerate().all(|(i, c)| match i {
            2 | 5 => *c == b'-',
            _ => c.is_ascii_digit(),
        });
    let extra_ok = extra.is_empty()
        || (extra.len() <= 3
            && extra.starts_with('-')
            && extra.len() > 1
            && extra[1..].bytes().all(|c| c.is_ascii_digit()));
    time_ok && extra_ok
}

/// Saves the marked picture and adds a line to the day's list.
pub fn save(
    root: &Path,
    camera: &str,
    at: NaiveDateTime,
    score: f32,
    count: usize,
    jpeg: &[u8],
) -> std::io::Result<Sighting> {
    let dir = people_dir(root, camera, at);
    std::fs::create_dir_all(&dir)?;
    let base = at.format("%H-%M-%S").to_string();
    let mut picture = format!("{base}.jpg");
    let mut n = 2;
    while dir.join(&picture).exists() && n < 100 {
        picture = format!("{base}-{n}.jpg");
        n += 1;
    }
    let tmp = dir.join(format!(".{picture}.tmp"));
    std::fs::write(&tmp, jpeg)?;
    std::fs::rename(&tmp, dir.join(&picture))?;
    let s = Sighting {
        at,
        score,
        count,
        picture,
    };
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(LIST))?;
    writeln!(f, "{}", serde_json::to_string(&s)?)?;
    Ok(s)
}

/// The day's sightings for one camera, oldest first. Lines whose picture is
/// gone are left out.
pub fn read(root: &Path, camera: &str, date: chrono::NaiveDate) -> Vec<Sighting> {
    let dir = date_dir(root, camera, date).join("people");
    let Ok(text) = std::fs::read_to_string(dir.join(LIST)) else {
        return Vec::new();
    };
    let mut out: Vec<Sighting> = text
        .lines()
        .filter_map(|l| serde_json::from_str::<Sighting>(l).ok())
        .filter(|s| is_picture_name(&s.picture) && dir.join(&s.picture).is_file())
        .collect();
    out.sort_by_key(|s| s.at);
    out
}

/// Where a saved picture is, if the name is valid and it exists.
pub fn picture_path(
    root: &Path,
    camera: &str,
    date: chrono::NaiveDate,
    name: &str,
) -> Option<PathBuf> {
    if !is_picture_name(name) {
        return None;
    }
    let p = date_dir(root, camera, date).join("people").join(name);
    p.is_file().then_some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_names() {
        assert!(is_picture_name("22-15-03.jpg"));
        assert!(is_picture_name("22-15-03-2.jpg"));
        assert!(!is_picture_name("../22-15-03.jpg"));
        assert!(!is_picture_name("22-15-03.png"));
        assert!(!is_picture_name("22-15-3.jpg"));
        assert!(!is_picture_name("22-15-03-.jpg"));
        assert!(!is_picture_name("22-15-03-x.jpg"));
        assert!(!is_picture_name("people.jsonl"));
    }

    #[test]
    fn saves_and_reads_back() {
        let root = std::env::temp_dir().join(format!("lsc-people-{}", std::process::id()));
        let at = NaiveDateTime::parse_from_str("2026-12-14 22:15:03", "%Y-%m-%d %H:%M:%S").unwrap();
        let a = save(&root, "cam1", at, 0.8, 1, b"jpeg").unwrap();
        let b = save(&root, "cam1", at, 0.6, 2, b"jpeg").unwrap();
        assert_eq!(a.picture, "22-15-03.jpg");
        assert_eq!(b.picture, "22-15-03-2.jpg");
        let list = read(&root, "cam1", at.date());
        assert_eq!(list.len(), 2);
        assert_eq!(list[1].count, 2);
        assert!(picture_path(&root, "cam1", at.date(), "22-15-03-2.jpg").is_some());
        assert!(picture_path(&root, "cam1", at.date(), "people.jsonl").is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
