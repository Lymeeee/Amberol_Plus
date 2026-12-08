// SPDX-FileCopyrightText: 2022  Emmanuele Bassi
// SPDX-License-Identifier: GPL-3.0-or-later

use core::cmp::Ordering;
use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering as AtomicOrdering},
        Arc, Mutex,
    },
    thread,
};

use color_thief::{get_palette, ColorFormat};
use gtk::{gdk, gio, glib, prelude::*};
use itertools::Itertools;
use lofty::{
    prelude::{Accessor, AudioFile, TaggedFileExt},
    probe::Probe,
    tag::ItemKey,
};
use log::{debug, warn};
use once_cell::sync::Lazy;
use sha2::{Digest, Sha256};

use crate::{
    audio::{CoverCache, Queue, RepeatMode, Song},
    config::APPLICATION_ID,
};

pub fn settings_manager() -> gio::Settings {
    // We ship a single schema for both default and development profiles
    let app_id = APPLICATION_ID.trim_end_matches(".Devel");
    gio::Settings::new(app_id)
}

pub fn format_remaining_time(t: i64) -> String {
    // We use an explicit LRM character so the MINUS SIGN character
    // stays in front of the remaining time even in RTL locales, instead
    // of getting flipped at the end of the text
    format!("\u{200e}\u{2212}{}:{:02}", (t - (t % 60)) / 60, t % 60)
}

pub fn format_time(t: i64) -> String {
    format!("{}:{:02}", (t - (t % 60)) / 60, t % 60)
}

// The base cover size is 192px, but we need to account for HiDPI;
// better to scale down when rendering on displays with a scaling
// factor of 1 than having to scale up on displays with a scaling
// factor of 2.
const COVER_SIZE: i32 = 192 * 2;

pub fn load_cover_texture(buffer: &glib::Bytes) -> Option<gdk_pixbuf::Pixbuf> {
    let stream = gio::MemoryInputStream::from_bytes(buffer);

    if let Ok(pixbuf) = gdk_pixbuf::Pixbuf::from_stream(&stream, gio::Cancellable::NONE) {
        let width = pixbuf.width();
        let height = pixbuf.height();
        let ratio = width as f32 / height as f32;

        let w: i32;
        let h: i32;

        if ratio > 1.0 {
            w = COVER_SIZE;
            h = (COVER_SIZE as f32 / ratio) as i32;
        } else {
            w = (COVER_SIZE as f32 * ratio) as i32;
            h = COVER_SIZE;
        }

        debug!("Cover size {width} x {height} (ratio: {ratio}), scaled: {w} x {h}");

        pixbuf.scale_simple(w, h, gdk_pixbuf::InterpType::Nearest)
    } else {
        warn!("Unable to load cover art");
        None
    }
}

pub fn cache_cover_art(uuid: &str, pixbuf: &gdk_pixbuf::Pixbuf) -> Option<PathBuf> {
    let mut cache_dir = glib::user_cache_dir();
    cache_dir.push("amberol");
    cache_dir.push("covers");
    glib::mkdir_with_parents(&cache_dir, 0o755);

    cache_dir.push(format!("{}.png", &uuid));
    let file = gio::File::for_path(&cache_dir);
    match file.create(gio::FileCreateFlags::NONE, gio::Cancellable::NONE) {
        Ok(stream) => {
            debug!("Creating cover data cache at {:?}", &cache_dir);
            pixbuf.save_to_streamv_async(
                &stream,
                "png",
                &[("tEXt::Software", "amberol")],
                gio::Cancellable::NONE,
                move |res| {
                    if let Err(e) = res {
                        warn!("Unable to cache cover data: {}", e);
                    }
                },
            );
        }
        Err(e) => {
            if let Some(file_error) = e.kind::<glib::FileError>() {
                match file_error {
                    glib::FileError::Exist => (),
                    _ => {
                        warn!("Unable to create cache file: {}", e);
                        return None;
                    }
                };
            }
        }
    };

    Some(cache_dir)
}

fn color_format(has_alpha: bool) -> ColorFormat {
    if has_alpha {
        ColorFormat::Rgba
    } else {
        ColorFormat::Rgb
    }
}

pub fn load_palette(pixbuf: &gdk_pixbuf::Pixbuf) -> Option<Vec<gdk::RGBA>> {
    if let Ok(palette) = get_palette(
        pixbuf.pixel_bytes().unwrap().as_ref(),
        color_format(pixbuf.has_alpha()),
        5,
        4,
    ) {
        let colors: Vec<gdk::RGBA> = palette
            .iter()
            .map(|c| {
                gdk::RGBA::new(
                    c.r as f32 / 255.0,
                    c.g as f32 / 255.0,
                    c.b as f32 / 255.0,
                    1.0,
                )
            })
            .collect();

        return Some(colors);
    }

    None
}

fn load_files_from_folder_internal(
    base: &gio::File,
    folder: &gio::File,
    recursive: bool,
) -> Vec<gio::File> {
    let mut enumerator = if let Ok(enumerator) = folder.enumerate_children(
        "standard::name,standard::type",
        gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
        None::<&gio::Cancellable>,
    ) {
        enumerator
    } else {
        warn!("Unable to enumerate {}", folder.uri());
        return Vec::new();
    };

    let mut files = Vec::new();
    while let Some(info) = enumerator.next().and_then(|s| s.ok()) {
        let child = enumerator.child(&info);
        if recursive && info.file_type() == gio::FileType::Directory {
            let mut res = load_files_from_folder_internal(base, &child, recursive);
            files.append(&mut res);
        } else if info.file_type() == gio::FileType::Regular {
            files.push(child.clone());
        }
    }

    // gio::FileEnumerator has no guaranteed order, so we should
    // rely on the basename being formatted in a way that gives us an
    // implicit order; if anything, this will queue songs in the same
    // order in which they appear in the directory when browsing its
    // contents
    files.sort_by(|a, b| cmp_two_files(Some(base), a, b));

    files
}

pub fn cmp_two_files(base: Option<&gio::File>, a: &gio::File, b: &gio::File) -> Ordering {
    let parent_a = a.parent().unwrap();
    let parent_b = b.parent().unwrap();
    let parent_basename_a = if let Some(base) = base {
        if let Some(path) = base.relative_path(&parent_a) {
            path
        } else {
            parent_a.basename().unwrap()
        }
    } else {
        parent_a.basename().unwrap()
    };
    let parent_basename_b = if let Some(base) = base {
        if let Some(path) = base.relative_path(&parent_b) {
            path
        } else {
            parent_b.basename().unwrap()
        }
    } else {
        parent_b.basename().unwrap()
    };
    let basename_a = a.basename().unwrap();
    let basename_b = b.basename().unwrap();

    let mut order = cmp_like_nautilus(
        &parent_basename_a.to_string_lossy(),
        &parent_basename_b.to_string_lossy(),
    );

    if order.is_eq() {
        order = cmp_like_nautilus(&basename_a.to_string_lossy(), &basename_b.to_string_lossy());
    }

    order
}

fn cmp_like_nautilus(filename_a: &str, filename_b: &str) -> Ordering {
    let order;

    let sort_last_a = filename_a.as_bytes()[0] == b'.' || filename_a.as_bytes()[0] == b'#';
    let sort_last_b = filename_b.as_bytes()[0] == b'.' || filename_b.as_bytes()[0] == b'#';

    if !sort_last_a && sort_last_b {
        order = Ordering::Less;
    } else if sort_last_a && !sort_last_b {
        order = Ordering::Greater;
    } else {
        let key_a = glib::FilenameCollationKey::from(filename_a);
        let key_b = glib::FilenameCollationKey::from(filename_b);
        order = key_a.partial_cmp(&key_b).unwrap();
    }

    order
}

pub fn load_files_from_folder(folder: &gio::File, recursive: bool) -> Vec<gio::File> {
    use std::time::Instant;

    let now = Instant::now();
    let res = load_files_from_folder_internal(folder, folder, recursive);
    debug!(
        "Folder enumeration: {} us (recursive: {}), total files: {}",
        now.elapsed().as_micros(),
        recursive,
        res.len()
    );

    res
}

static PLAYLIST_SAVE_LOCK: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));
static PLAYLIST_GENERATION: AtomicU64 = AtomicU64::new(0);

struct CachedSong {
    uri: String,
    artist: Option<String>,
    title: Option<String>,
    album: Option<String>,
    duration: u64,
    uuid: Option<String>,
    cover_uuid: Option<String>,
}

struct PlaylistSnapshot {
    songs: Vec<CachedSong>,
    palettes: HashMap<String, Vec<[f32; 4]>>,
    current_uri: Option<String>,
    library_folder: Option<String>,
    repeat_mode: RepeatMode,
    shuffled: bool,
}

pub struct RestoredPlaylist {
    pub songs: Vec<Song>,
    pub current_index: Option<u32>,
    pub library_folder: Option<String>,
    pub repeat_mode: RepeatMode,
    pub shuffled: bool,
}

fn playlists_cache_dir() -> PathBuf {
    let mut dir = glib::user_cache_dir();
    dir.push("amberol");
    dir.push("playlists");
    dir
}

fn playlist_state_path() -> PathBuf {
    let mut path = playlists_cache_dir();
    path.push("state.json");
    path
}

fn playlist_pls_path() -> PathBuf {
    let mut path = playlists_cache_dir();
    path.push("current.pls");
    path
}

fn snapshot_playlist(queue: &Queue) -> PlaylistSnapshot {
    let songs_vec = queue.songs();
    let mut songs = Vec::with_capacity(songs_vec.len());
    let mut palettes: HashMap<String, Vec<[f32; 4]>> = HashMap::new();

    for song in &songs_vec {
        let cover_uuid = song.cover_uuid();
        if let Some(ref cuuid) = cover_uuid {
            if !palettes.contains_key(cuuid) {
                if let Some(palette) = song.cached_or_loaded_palette() {
                    let encoded: Vec<[f32; 4]> = palette
                        .iter()
                        .map(|c| [c.red(), c.green(), c.blue(), c.alpha()])
                        .collect();
                    palettes.insert(cuuid.clone(), encoded);
                }
            }
        }

        songs.push(CachedSong {
            uri: song.uri(),
            artist: song.raw_artist(),
            title: song.raw_title(),
            album: song.raw_album(),
            duration: song.duration(),
            uuid: song.uuid(),
            cover_uuid,
        });
    }

    PlaylistSnapshot {
        songs,
        palettes,
        current_uri: queue.current_song().map(|s| s.uri()),
        library_folder: queue.library_folder(),
        repeat_mode: queue.repeat_mode(),
        shuffled: queue.is_shuffled(),
    }
}

fn write_playlist_snapshot(snapshot: &PlaylistSnapshot, generation: u64) {
    let _guard = PLAYLIST_SAVE_LOCK.lock().unwrap();
    if PLAYLIST_GENERATION.load(AtomicOrdering::SeqCst) != generation {
        return;
    }

    let dir = playlists_cache_dir();
    glib::mkdir_with_parents(&dir, 0o755);

    let songs_json: Vec<serde_json::Value> = snapshot
        .songs
        .iter()
        .map(|s| {
            serde_json::json!({
                "uri": s.uri,
                "artist": s.artist,
                "title": s.title,
                "album": s.album,
                "duration": s.duration,
                "uuid": s.uuid,
                "cover_uuid": s.cover_uuid,
            })
        })
        .collect();

    let mut palettes_map = serde_json::Map::with_capacity(snapshot.palettes.len());
    for (k, v) in &snapshot.palettes {
        palettes_map.insert(k.clone(), serde_json::json!(v));
    }

    let root = serde_json::json!({
        "version": 1,
        "current_uri": snapshot.current_uri,
        "library_folder": snapshot.library_folder,
        "repeat_mode": snapshot.repeat_mode.to_string(),
        "shuffled": snapshot.shuffled,
        "palettes": palettes_map,
        "songs": songs_json,
    });

    let state_path = playlist_state_path();
    let tmp_path = dir.join("state.json.tmp");

    match serde_json::to_vec(&root) {
        Ok(bytes) => {
            if let Err(e) = fs::write(&tmp_path, bytes) {
                warn!("Unable to write temporary playlist state: {e}");
                return;
            }
            if let Err(e) = fs::rename(&tmp_path, &state_path) {
                warn!("Unable to commit playlist state: {e}");
                let _ = fs::remove_file(&tmp_path);
            } else {
                debug!(
                    "Saved playlist state ({} songs) to {:?}",
                    snapshot.songs.len(),
                    &state_path
                );
            }
        }
        Err(e) => warn!("Unable to serialize playlist state: {e}"),
    }
}

pub fn store_playlist(queue: &Queue) {
    if queue.is_empty() {
        clear_cached_playlist();
        return;
    }

    let generation = PLAYLIST_GENERATION.fetch_add(1, AtomicOrdering::SeqCst) + 1;
    let snapshot = snapshot_playlist(queue);
    thread::spawn(move || {
        write_playlist_snapshot(&snapshot, generation);
    });
}

pub fn store_playlist_sync(queue: &Queue) {
    if queue.is_empty() {
        clear_cached_playlist();
        return;
    }

    let generation = PLAYLIST_GENERATION.fetch_add(1, AtomicOrdering::SeqCst) + 1;
    let snapshot = snapshot_playlist(queue);
    write_playlist_snapshot(&snapshot, generation);
}

pub fn clear_cached_playlist() {
    PLAYLIST_GENERATION.fetch_add(1, AtomicOrdering::SeqCst);
    let _guard = PLAYLIST_SAVE_LOCK.lock().unwrap();
    for path in [playlist_state_path(), playlist_pls_path()] {
        if path.exists() {
            if let Err(e) = fs::remove_file(&path) {
                debug!("Unable to remove cached playlist {:?}: {e}", &path);
            }
        }
    }
}

pub fn load_playlist_snapshot() -> Option<RestoredPlaylist> {
    let state_path = playlist_state_path();
    let content = match fs::read(&state_path) {
        Ok(bytes) => bytes,
        Err(e) => {
            debug!("Unable to read playlist state {:?}: {e}", &state_path);
            return None;
        }
    };

    let root: serde_json::Value = match serde_json::from_slice(&content) {
        Ok(v) => v,
        Err(e) => {
            warn!("Unable to parse playlist state {:?}: {e}", &state_path);
            return None;
        }
    };

    let songs_arr = root.get("songs")?.as_array()?;
    if songs_arr.is_empty() {
        return None;
    }

    let mut palettes: HashMap<String, Vec<gdk::RGBA>> = HashMap::new();
    if let Some(palettes_obj) = root.get("palettes").and_then(|v| v.as_object()) {
        for (cuuid, colors_val) in palettes_obj {
            if let Some(colors_arr) = colors_val.as_array() {
                let colors: Vec<gdk::RGBA> = colors_arr
                    .iter()
                    .filter_map(|c| {
                        let arr = c.as_array()?;
                        if arr.len() < 4 {
                            return None;
                        }
                        Some(gdk::RGBA::new(
                            arr[0].as_f64()? as f32,
                            arr[1].as_f64()? as f32,
                            arr[2].as_f64()? as f32,
                            arr[3].as_f64()? as f32,
                        ))
                    })
                    .collect();
                if !colors.is_empty() {
                    palettes.insert(cuuid.clone(), colors);
                }
            }
        }
    }

    let current_uri = root
        .get("current_uri")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let library_folder = root
        .get("library_folder")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let repeat_mode = match root.get("repeat_mode").and_then(|v| v.as_str()) {
        Some("repeat-all") => RepeatMode::RepeatAll,
        Some("repeat-one") => RepeatMode::RepeatOne,
        _ => RepeatMode::Consecutive,
    };

    let shuffled = root
        .get("shuffled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let mut songs = Vec::with_capacity(songs_arr.len());
    let mut current_index = None;

    for entry in songs_arr {
        let uri = match entry.get("uri").and_then(|v| v.as_str()) {
            Some(u) if !u.is_empty() => u,
            _ => continue,
        };
        let artist = entry
            .get("artist")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let title = entry
            .get("title")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let album = entry
            .get("album")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let duration = entry.get("duration").and_then(|v| v.as_u64()).unwrap_or(0);
        let uuid = entry
            .get("uuid")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let cover_uuid = entry
            .get("cover_uuid")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let palette = cover_uuid.as_ref().and_then(|cu| palettes.get(cu).cloned());

        if current_index.is_none() {
            if let Some(ref cur) = current_uri {
                if cur == uri {
                    current_index = Some(songs.len() as u32);
                }
            }
        }

        songs.push(Song::from_cached(
            uri, artist, title, album, duration, uuid, cover_uuid, palette,
        ));
    }

    if songs.is_empty() {
        return None;
    }

    Some(RestoredPlaylist {
        songs,
        current_index,
        library_folder,
        repeat_mode,
        shuffled,
    })
}

pub fn load_cached_songs() -> Option<Vec<gio::File>> {
    let pls_cache = playlist_pls_path();

    let pls = glib::KeyFile::new();
    if let Err(e) = pls.load_from_file(&pls_cache, glib::KeyFileFlags::NONE) {
        debug!("Unable to load current playlist: {e}");
        return None;
    }

    let n_entries: usize = match pls.int64("playlist", "NumberOfEntries") {
        Ok(n) => n as usize,
        Err(_) => 0,
    };

    let mut res = Vec::with_capacity(n_entries);

    for i in 0..n_entries {
        match pls.value("playlist", &format!("File{i}")) {
            Ok(p) => res.push(gio::File::for_path(p)),
            Err(e) => debug!("Skipping File{i} from playlist: {e}"),
        }
    }

    Some(res)
}

pub struct ScannedSong {
    pub index: usize,
    pub uri: String,
    pub artist: Option<String>,
    pub title: Option<String>,
    pub album: Option<String>,
    pub duration: u64,
    pub uuid: Option<String>,
    pub cover_uuid: Option<String>,
}

pub enum ScanEvent {
    Progress(u32, u32),
    Finished(Vec<ScannedSong>),
}

fn scan_single_file(index: usize, uri: String, path: PathBuf) -> Option<ScannedSong> {
    let (mime_type, _) = gio::content_type_guess(Some(&path), None);
    if !mime_type.starts_with("audio") || mime_type.ends_with("x-mpegurl") {
        return None;
    }

    let file_probe = match Probe::open(&path) {
        Ok(p) => p,
        Err(e) => {
            warn!("Unable to open file {:?}: {}", path, e);
            return None;
        }
    };

    let tagged_file = match file_probe.guess_file_type() {
        Ok(t) => match t.read() {
            Ok(f) => f,
            Err(e) => {
                warn!("Unable to read parsed file {:?}: {}", path, e);
                return None;
            }
        },
        Err(e) => {
            warn!("Unable to parse file type {:?}: {}", path, e);
            return None;
        }
    };

    let mut artist = None;
    let mut title = None;
    let mut album = None;
    let mut cover_uuid = None;

    if let Some(tag) = tagged_file.primary_tag() {
        artist = Some(tag.get_strings(ItemKey::TrackArtist).join(", "));
        title = tag.title().map(|s| s.to_string());
        album = tag.album().map(|s| s.to_string());
        cover_uuid = Some(CoverCache::compute_uuid(&path, tag));
    } else {
        for tag in tagged_file.tags() {
            artist = Some(tag.get_strings(ItemKey::TrackArtist).join(", "));
            title = tag.title().map(|s| s.to_string());
            album = tag.album().map(|s| s.to_string());
            cover_uuid = Some(CoverCache::compute_uuid(&path, tag));

            if artist.is_some() && title.is_some() {
                break;
            }
        }
    }

    if cover_uuid.is_none() {
        let mut hasher = Sha256::new();
        hasher.update(path.to_string_lossy().as_bytes());
        cover_uuid = Some(format!("{:x}", hasher.finalize()));
    }

    let uuid = path.file_name().map(|name| {
        let mut hasher = Sha256::new();
        hasher.update(name.to_string_lossy().as_bytes());
        if let Some(ref artist) = artist {
            hasher.update(artist);
        }
        if let Some(ref title) = title {
            hasher.update(title);
        }
        if let Some(ref album) = album {
            hasher.update(album);
        }
        format!("{:x}", hasher.finalize())
    });

    let duration = tagged_file.properties().duration().as_secs();

    Some(ScannedSong {
        index,
        uri,
        artist,
        title,
        album,
        duration,
        uuid,
        cover_uuid,
    })
}

pub fn scan_files_parallel(files: Vec<gio::File>) -> async_channel::Receiver<ScanEvent> {
    let items: Vec<(usize, String, PathBuf)> = files
        .into_iter()
        .enumerate()
        .filter_map(|(idx, f)| {
            let path = f.path()?;
            Some((idx, f.uri().to_string(), path))
        })
        .collect();

    let (tx, rx) = async_channel::unbounded();

    thread::spawn(move || {
        let total = items.len() as u32;
        if total == 0 {
            let _ = tx.send_blocking(ScanEvent::Finished(Vec::new()));
            return;
        }

        let n_workers = thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(2, 8)
            .min(items.len());
        let progress_step = (total / 100).clamp(8, 64);

        let items = Arc::new(items);
        let next_idx = Arc::new(AtomicUsize::new(0));
        let done_count = Arc::new(AtomicU32::new(0));

        let mut handles = Vec::with_capacity(n_workers);
        for _ in 0..n_workers {
            let items = Arc::clone(&items);
            let next_idx = Arc::clone(&next_idx);
            let done_count = Arc::clone(&done_count);
            let tx = tx.clone();

            handles.push(thread::spawn(move || {
                let mut local = Vec::new();
                loop {
                    let i = next_idx.fetch_add(1, AtomicOrdering::Relaxed);
                    if i >= items.len() {
                        break;
                    }
                    let (orig_idx, ref uri, ref path) = items[i];
                    if let Some(song) = scan_single_file(orig_idx, uri.clone(), path.clone()) {
                        local.push(song);
                    }
                    let done = done_count.fetch_add(1, AtomicOrdering::Relaxed) + 1;
                    if done % progress_step == 0 || done == total {
                        let _ = tx.send_blocking(ScanEvent::Progress(done, total));
                    }
                }
                local
            }));
        }

        let mut all_songs = Vec::with_capacity(items.len());
        for handle in handles {
            if let Ok(mut local) = handle.join() {
                all_songs.append(&mut local);
            }
        }
        all_songs.sort_unstable_by_key(|s| s.index);

        let _ = tx.send_blocking(ScanEvent::Finished(all_songs));
    });

    rx
}

pub fn has_cached_playlist() -> bool {
    playlist_state_path().exists() || playlist_pls_path().exists()
}
