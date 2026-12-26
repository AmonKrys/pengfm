// SPDX-License-Identifier: GPL-3.0-or-later
//! Local folder scanner, audio tag/format/sidecar-cover extraction (`lofty`), subfolder playlists,
//! and shuffle/repeat management.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::tag::Accessor;

const SUPPORTED_EXTS: &[&str] = &["mp3", "flac", "wav", "ogg", "m4a", "aac", "alac"];
const MAX_COVER_BYTES: usize = 4 * 1024 * 1024;
const SIDECAR_COVERS: &[&str] = &[
    "cover.jpg",
    "cover.jpeg",
    "cover.png",
    "cover.webp",
    "folder.jpg",
    "folder.jpeg",
    "folder.png",
    "front.jpg",
    "front.jpeg",
    "front.png",
];

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub path: PathBuf,
    pub title: String,
    pub artist: String,
    pub folder_label: String,
    pub format_badge: String,
    pub duration_secs: f64,
}

impl Track {
    pub fn from_path(path: PathBuf, root_dir: &Path) -> Self {
        let (fallback_artist, fallback_title) = parse_filename(&path);
        let folder_label = relative_folder_label(&path, root_dir);
        let ext_upper = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("AUDIO")
            .to_ascii_uppercase();

        let mut title = fallback_title;
        let mut artist = fallback_artist;
        let mut duration_secs = 0.0;
        let mut format_badge = ext_upper.clone();

        if let Ok(tagged) = lofty::read_from_path(&path) {
            let props = tagged.properties();
            duration_secs = props.duration().as_secs_f64();
            format_badge = build_format_badge(
                tagged.file_type(),
                &ext_upper,
                props.bit_depth(),
                props.sample_rate(),
                props.audio_bitrate().or_else(|| props.overall_bitrate()),
            );

            if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
                if let Some(t) = tag.title() {
                    let s = t.trim();
                    if !s.is_empty() {
                        title = s.to_owned();
                    }
                }
                if let Some(a) = tag.artist() {
                    let s = a.trim();
                    if !s.is_empty() {
                        artist = s.to_owned();
                    }
                }
            }
        }

        Self {
            path,
            title,
            artist,
            folder_label,
            format_badge,
            duration_secs,
        }
    }

    /// Reads embedded album art via `lofty`, falling back to a track-matched sidecar image
    /// (`<stem>.{jpg,jpeg,png,webp}`) and—only inside album subfolders—generic `cover.*`/`folder.*`.
    pub fn read_cover_art(&self) -> Option<Vec<u8>> {
        if let Ok(tagged) = lofty::read_from_path(&self.path)
            && let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag())
            && let Some(pic) = tag.pictures().first()
        {
            let data = pic.data();
            if !data.is_empty() && data.len() <= MAX_COVER_BYTES {
                return Some(data.to_vec());
            }
        }
        let allow_folder_cover = self.folder_label != "Root";
        read_sidecar_cover(&self.path, allow_folder_cover)
    }
}

const IMAGE_EXTS: &[&str] = &["jpg", "jpeg", "png", "webp"];

fn read_image_file(path: &Path) -> Option<Vec<u8>> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_COVER_BYTES as u64 { return None; }
    let bytes = fs::read(path).ok()?;
    (!bytes.is_empty() && bytes.len() <= MAX_COVER_BYTES).then_some(bytes)
}

fn read_sidecar_cover(track_path: &Path, allow_folder_cover: bool) -> Option<Vec<u8>> {
    let dir = track_path.parent()?;

    // 1. Track-specific sidecar art (e.g. "Beat It.jpg" next to "Beat It.mp3"), works anywhere.
    if let Some(stem) = track_path.file_stem().and_then(|s| s.to_str()) {
        for ext in IMAGE_EXTS {
            if let Some(bytes) = read_image_file(&dir.join(format!("{stem}.{ext}"))) {
                return Some(bytes);
            }
        }
    }

    // 2. Generic album art (cover.jpg / folder.jpg / front.png) only inside dedicated subfolders,
    //    never in a flat mixed root playlist where a stray Folder.jpg would override every track.
    if !allow_folder_cover {
        return None;
    }

    for name in SIDECAR_COVERS {
        if let Some(bytes) = read_image_file(&dir.join(name)) {
            return Some(bytes);
        }
    }
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let fname = entry.file_name();
        let Some(name) = fname.to_str() else { continue };
        if SIDECAR_COVERS
            .iter()
            .any(|want| name.eq_ignore_ascii_case(want))
            && let Some(bytes) = read_image_file(&entry.path())
        {
            return Some(bytes);
        }
    }
    None
}

fn build_format_badge(
    file_type: FileType,
    ext_upper: &str,
    bit_depth: Option<u8>,
    sample_rate: Option<u32>,
    bitrate_kbps: Option<u32>,
) -> String {
    let codec = match file_type {
        FileType::Flac => "FLAC",
        FileType::Wav => "WAV",
        FileType::Mpeg => "MP3",
        FileType::Vorbis => "OGG",
        FileType::Aac => "AAC",
        FileType::Mp4 => {
            if bit_depth.is_some() || bitrate_kbps.is_some_and(|b| b > 450) {
                "ALAC"
            } else {
                "M4A"
            }
        }
        _ => ext_upper,
    };

    let rate_str = sample_rate.map(|hz| {
        if hz.is_multiple_of(1000) {
            format!("{}kHz", hz / 1000)
        } else {
            format!("{:.1}kHz", hz as f32 / 1000.0)
        }
    });

    if let Some(bits) = bit_depth {
        match rate_str {
            Some(r) => format!("{codec} {bits}b {r}"),
            None => format!("{codec} {bits}b"),
        }
    } else if let Some(kbps) = bitrate_kbps.filter(|&k| k > 0) {
        format!("{codec} {kbps}k")
    } else if let Some(r) = rate_str {
        format!("{codec} {r}")
    } else {
        codec.to_owned()
    }
}

fn relative_folder_label(path: &Path, root_dir: &Path) -> String {
    let Some(parent) = path.parent() else {
        return "Root".to_owned();
    };
    let Ok(rel) = parent.strip_prefix(root_dir) else {
        return "Root".to_owned();
    };
    let s = rel.to_string_lossy();
    if s.is_empty() {
        "Root".to_owned()
    } else {
        s.into_owned()
    }
}

pub fn parse_filename(path: &Path) -> (String, String) {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Unknown track")
        .trim();

    if let Some((left, right)) = stem.split_once(" - ") {
        let a = left.trim();
        let t = right.trim();
        if !a.is_empty() && !t.is_empty() {
            return (a.to_owned(), t.to_owned());
        }
    }
    (String::new(), stem.to_owned())
}

fn is_supported_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| SUPPORTED_EXTS.iter().any(|s| ext.eq_ignore_ascii_case(s)))
}

fn collect_files(
    dir: &Path, recursive: bool, ancestors: &mut Vec<PathBuf>, out: &mut Vec<PathBuf>,
    stop: &std::sync::atomic::AtomicBool,
) -> Result<(), String> {
    if stop.load(std::sync::atomic::Ordering::Acquire) { return Err("scan cancelled".into()); }
    if ancestors.len() > 16 { return Ok(()); }
    let canonical = fs::canonicalize(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if ancestors.contains(&canonical) { return Ok(()); }
    let entries = fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut subdirs = Vec::new();
    for entry in entries {
        if stop.load(std::sync::atomic::Ordering::Acquire) { return Err("scan cancelled".into()); }
        let path = entry.map_err(|e| e.to_string())?.path();
        // Dangling symlinks and non-audio files are not library entries.
        if path.is_dir() { if recursive { subdirs.push(path); } }
        else if path.is_file() && is_supported_audio(&path) { out.push(path); }
    }
    subdirs.sort(); ancestors.push(canonical);
    for sub in subdirs {
        let depth = ancestors.len();
        let result = collect_files(&sub, true, ancestors, out, stop);
        ancestors.truncate(depth);
        if stop.load(std::sync::atomic::Ordering::Acquire) {
            return Err("scan cancelled".into());
        }
        // An inaccessible child should not hide tracks found in other folders.
        if result.is_err() { continue; }
    }
    ancestors.pop(); Ok(())
}

/// Cached metadata for unchanged files; rebuilt in a separate indexing thread.
#[derive(Default)]
pub struct LibraryIndex {
    root: Option<PathBuf>,
    recursive: bool,
    entries: std::collections::BTreeMap<PathBuf, (u64, Option<std::time::SystemTime>, Track)>,
}
impl LibraryIndex {
    pub fn scan(&mut self, dir: &Path, recursive: bool, stop: &std::sync::atomic::AtomicBool)
        -> Result<(Vec<Track>, bool), String> {
        let mut files = Vec::new();
        collect_files(dir, recursive, &mut Vec::new(), &mut files, stop)?;
        files.sort(); files.dedup();
        let same_root = self.root.as_deref() == Some(dir) && self.recursive == recursive;
        let mut changed = !same_root || self.entries.len() != files.len();
        let mut next = std::collections::BTreeMap::new();
        let mut tracks = Vec::with_capacity(files.len());
        for path in files {
            if stop.load(std::sync::atomic::Ordering::Acquire) { return Err("scan cancelled".into()); }
            let meta = fs::metadata(&path).map_err(|e| format!("file disappeared during scan: {e}"))?;
            let signature = (meta.len(), meta.modified().ok());
            let track = if let Some((size, mtime, track)) = self.entries.get(&path)
                && same_root && (*size, *mtime) == signature {
                track.clone()
            } else {
                changed = true;
                Track::from_path(path.clone(), dir)
            };
            tracks.push(track.clone());
            next.insert(path, (signature.0, signature.1, track));
        }
        self.root = Some(dir.to_path_buf()); self.recursive = recursive; self.entries = next;
        Ok((tracks, changed))
    }
}

#[cfg(test)]
pub fn scan_folder(dir: &Path, recursive: bool) -> Vec<Track> {
    LibraryIndex::default().scan(dir, recursive, &std::sync::atomic::AtomicBool::new(false))
        .map(|(tracks, _)| tracks).unwrap_or_default()
}

/// Fast seeded PRNG (SplitMix64) avoiding extra crate dependencies.
struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x9e37_79b9_7f4a_7c15
        } else {
            seed
        })
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

pub struct Playlist {
    tracks: Vec<Track>,
    order: Vec<usize>,
    cursor: usize,
    shuffle: bool,
    repeat_one: bool,
    active_folder: Option<String>,
    rng: SplitMix64,
}

impl Playlist {
    pub fn new(tracks: Vec<Track>, shuffle: bool, seed: u64) -> Self {
        let mut list = Self {
            tracks,
            order: Vec::new(),
            cursor: 0,
            shuffle,
            repeat_one: false,
            active_folder: None,
            rng: SplitMix64::new(seed),
        };
        list.rebuild_order(None);
        list
    }

    pub fn matches_tracks(&self, tracks: &[Track]) -> bool { self.tracks.as_slice() == tracks }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn current(&self) -> Option<&Track> {
        let idx = *self.order.get(self.cursor)?;
        self.tracks.get(idx)
    }

    pub fn current_index(&self) -> Option<usize> {
        self.order.get(self.cursor).copied()
    }

    pub fn repeat_one(&self) -> bool {
        self.repeat_one
    }

    pub fn set_repeat_one(&mut self, repeat: bool) {
        self.repeat_one = repeat;
    }

    pub fn active_folder(&self) -> Option<&str> {
        self.active_folder.as_deref()
    }

    pub fn folders(&self) -> Vec<String> {
        let mut set = BTreeSet::new();
        for t in &self.tracks {
            set.insert(t.folder_label.clone());
        }
        if set.len() <= 1 {
            return Vec::new();
        }
        set.into_iter().collect()
    }

    /// Stable local source IDs are relative folder labels, not row positions.
    pub fn cycle_source(&self) -> Option<Option<String>> {
        let folders = self.folders();
        if folders.is_empty() { return self.active_folder().map(|_| None); }
        Some(match self.active_folder() {
            None => folders.first().cloned(),
            Some(current) => folders.iter().position(|f| f == current)
                .and_then(|i| folders.get(i + 1)).cloned(),
        })
    }

    pub fn contains_source(&self, folder: Option<&str>) -> bool {
        folder.is_none_or(|f| self.tracks.iter().any(|t| t.folder_label == f))
    }

    pub fn jump_to_path(&mut self, path: &Path) -> Option<&Track> {
        let idx = self.order.iter().copied().find(|&i| self.tracks[i].path == path)?;
        self.jump_to_track(idx)
    }

    pub fn set_folder_filter(&mut self, folder: Option<String>) {
        if self.active_folder == folder {
            return;
        }
        let prev = self.current_index();
        self.active_folder = folder;
        self.rebuild_order(prev);
    }

    pub fn set_shuffle(&mut self, shuffle: bool) {
        if self.shuffle == shuffle {
            return;
        }
        let current = self.current_index();
        self.shuffle = shuffle;
        self.rebuild_order(current);
    }

    pub fn jump_to_track(&mut self, track_idx: usize) -> Option<&Track> {
        if track_idx >= self.tracks.len() {
            return None;
        }
        if let Some(pos) = self.order.iter().position(|&i| i == track_idx) {
            self.cursor = pos;
            return self.current();
        }
        // Track is outside current filter — reset to all folders and jump.
        self.active_folder = None;
        self.rebuild_order(Some(track_idx));
        self.current()
    }

    /// Advances on natural track end (respects `repeat_one`).
    pub fn advance_auto(&mut self) -> Option<&Track> {
        if self.repeat_one {
            return self.current();
        }
        self.next()
    }

    pub fn next(&mut self) -> Option<&Track> {
        if self.order.is_empty() {
            return None;
        }
        if self.cursor + 1 < self.order.len() {
            self.cursor += 1;
        } else {
            // Keep the shuffled cycle reversible: LB after wrapping returns to the
            // track just heard. Explicit shuffle changes/reloads rebuild the order.
            self.cursor = 0;
        }
        self.current()
    }

    pub fn prev(&mut self) -> Option<&Track> {
        if self.order.is_empty() {
            return None;
        }
        if self.cursor > 0 {
            self.cursor -= 1;
        } else {
            self.cursor = self.order.len() - 1;
        }
        self.current()
    }

    fn filtered_indices(&self) -> Vec<usize> {
        match &self.active_folder {
            None => (0..self.tracks.len()).collect(),
            Some(folder) => self
                .tracks
                .iter()
                .enumerate()
                .filter(|(_, t)| t.folder_label == *folder)
                .map(|(i, _)| i)
                .collect(),
        }
    }

    fn rebuild_order(&mut self, keep_current: Option<usize>) {
        self.order = self.filtered_indices();
        if self.shuffle {
            self.shuffle_indices();
            if let Some(cur) = keep_current
                && let Some(pos) = self.order.iter().position(|&i| i == cur)
            {
                self.order.swap(0, pos);
                self.cursor = 0;
                return;
            }
            self.cursor = 0;
        } else {
            self.cursor = keep_current
                .and_then(|cur| self.order.iter().position(|&i| i == cur))
                .unwrap_or(0);
        }
    }

    fn shuffle_indices(&mut self) {
        let n = self.order.len();
        for i in (1..n).rev() {
            let j = (self.rng.next_u64() as usize) % (i + 1);
            self.order.swap(i, j);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreadable_subfolder_does_not_abort_scan() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pengfm-unreadable-{}", std::process::id()));
        fs::create_dir_all(dir.join("blocked")).unwrap();
        fs::create_dir_all(dir.join("readable")).unwrap();
        fs::write(dir.join("readable/track.mp3"), []).unwrap();
        fs::set_permissions(dir.join("blocked"), fs::Permissions::from_mode(0o000)).unwrap();
        let inaccessible = fs::read_dir(dir.join("blocked")).is_err();
        let result = LibraryIndex::default().scan(&dir, true, &std::sync::atomic::AtomicBool::new(false));
        fs::set_permissions(dir.join("blocked"), fs::Permissions::from_mode(0o700)).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(result.unwrap().0.len(), 1);
        if unsafe { libc::geteuid() } != 0 { assert!(inaccessible); }
    }

    #[test]
    fn parses_artist_and_title_from_filename() {
        let (a, t) = parse_filename(Path::new("/music/Kavinsky - Nightcall.mp3"));
        assert_eq!(a, "Kavinsky");
        assert_eq!(t, "Nightcall");

        let (a2, t2) = parse_filename(Path::new("/music/chill_beat_01.flac"));
        assert_eq!(a2, "");
        assert_eq!(t2, "chill_beat_01");
    }

    #[test]
    fn detects_sidecar_cover_only_in_album_subfolder_or_by_track_stem() {
        let dir = std::env::temp_dir().join(format!("pengfm_cover_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let folder_png = [0x89u8, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let track_jpg = [0xFFu8, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
        fs::write(dir.join("Cover.PNG"), folder_png).unwrap();

        // Flat root playlist must NOT inherit a stray Cover.PNG / Folder.jpg onto unrelated tracks.
        let root_track = Track {
            path: dir.join("song.mp3"),
            title: "Song".to_owned(),
            artist: String::new(),
            folder_label: "Root".to_owned(),
            format_badge: "MP3".to_owned(),
            duration_secs: 0.0,
        };
        assert_eq!(root_track.read_cover_art(), None);

        // Track-specific "<stem>.jpg" still works even in the root folder.
        fs::write(dir.join("song.jpg"), track_jpg).unwrap();
        assert_eq!(
            root_track.read_cover_art().as_deref(),
            Some(track_jpg.as_slice())
        );

        // Dedicated album subfolder inherits Cover.PNG when no per-track art exists.
        let album_track = Track {
            path: dir.join("other.mp3"),
            title: "Other".to_owned(),
            artist: String::new(),
            folder_label: "Metallica - 72 Seasons".to_owned(),
            format_badge: "MP3".to_owned(),
            duration_secs: 0.0,
        };
        assert_eq!(
            album_track.read_cover_art().as_deref(),
            Some(folder_png.as_slice())
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn subfolder_filter_jump_and_repeat_one_work() {
        let tracks = vec![
            Track {
                path: PathBuf::from("Phonk/a.mp3"),
                title: "A".to_owned(),
                artist: String::new(),
                folder_label: "Phonk".to_owned(),
                format_badge: "MP3".to_owned(),
                duration_secs: 10.0,
            },
            Track {
                path: PathBuf::from("Synth/b.flac"),
                title: "B".to_owned(),
                artist: String::new(),
                folder_label: "Synth".to_owned(),
                format_badge: "FLAC".to_owned(),
                duration_secs: 20.0,
            },
            Track {
                path: PathBuf::from("Synth/c.m4a"),
                title: "C".to_owned(),
                artist: String::new(),
                folder_label: "Synth".to_owned(),
                format_badge: "ALAC".to_owned(),
                duration_secs: 30.0,
            },
        ];
        let mut pl = Playlist::new(tracks, false, 7);
        assert_eq!(pl.folders(), vec!["Phonk", "Synth"]);
        assert_eq!(pl.cycle_source(), Some(Some("Phonk".to_owned())));
        assert!(!pl.contains_source(Some("Missing")));
        pl.set_folder_filter(Some("Phonk".into()));
        assert_eq!(pl.cycle_source(), Some(Some("Synth".to_owned())));
        assert!(pl.jump_to_path(Path::new("Synth/b.flac")).is_none());
        pl.set_folder_filter(Some("Synth".to_owned()));
        assert_eq!(pl.len(), 2);
        assert_eq!(pl.current().unwrap().title, "B");

        pl.set_repeat_one(true);
        assert_eq!(pl.advance_auto().unwrap().title, "B");
        assert_eq!(pl.next().unwrap().title, "C");

        assert_eq!(pl.jump_to_track(0).unwrap().title, "A");
        assert!(pl.active_folder().is_none());
    }

    #[test]
    fn selected_last_source_can_return_to_all_music() {
        let tracks = vec![Track { path: PathBuf::from("Rock/a.mp3"), title: "A".into(),
            artist: String::new(), folder_label: "Rock".into(), format_badge: "MP3".into(), duration_secs: 1.0 }];
        let mut pl = Playlist::new(tracks, false, 1);
        pl.set_folder_filter(Some("Rock".into()));
        assert_eq!(pl.cycle_source(), Some(None));
        pl.set_folder_filter(None);
        assert_eq!(pl.cycle_source(), None);
    }

    #[test]
    fn shuffle_cycle_visits_all_tracks_without_immediate_repeat() {
        let tracks: Vec<Track> = (0..5)
            .map(|i| Track {
                path: PathBuf::from(format!("track_{i}.wav")),
                title: format!("Track {i}"),
                artist: String::new(),
                folder_label: "Root".to_owned(),
                format_badge: "WAV".to_owned(),
                duration_secs: 10.0,
            })
            .collect();
        let mut pl = Playlist::new(tracks, true, 42);
        let mut seen = Vec::new();
        seen.push(pl.current_index().unwrap());
        for _ in 0..4 {
            pl.next();
            seen.push(pl.current_index().unwrap());
        }
        let last_of_cycle = *seen.last().unwrap();
        seen.sort();
        assert_eq!(seen, vec![0, 1, 2, 3, 4]);

        pl.next();
        assert_ne!(pl.current_index().unwrap(), last_of_cycle);
        pl.prev();
        assert_eq!(pl.current_index().unwrap(), last_of_cycle);
        pl.next();
        let first = pl.current_index();
        pl.prev();
        pl.next();
        assert_eq!(pl.current_index(), first);
    }

    #[test]
    fn does_not_duplicate_tracks_through_symlink_loop() {
        let dir = std::env::temp_dir().join(format!("pengfm-loop-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("track.wav"), []).unwrap();
        std::os::unix::fs::symlink(&dir, dir.join("loop")).unwrap();
        let tracks = scan_folder(&dir, true);
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(tracks.len(), 1);
    }
}
