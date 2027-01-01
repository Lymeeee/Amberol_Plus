// SPDX-FileCopyrightText: 2022  Emmanuele Bassi
// SPDX-License-Identifier: GPL-3.0-or-later

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Mutex,
    thread,
};

use gtk::{gdk, gio, glib, prelude::*};
use log::debug;
use once_cell::sync::OnceCell;
use sha2::{Digest, Sha256};

use crate::utils;

const MAX_CACHE_ENTRIES: usize = 48;
const MAX_MISSING_ENTRIES: usize = 2048;

#[derive(Debug)]
struct CacheEntry {
    art: CoverArt,
    last_used: u64,
}

#[derive(Clone, Debug)]
pub struct CoverArt {
    texture: gdk::Texture,
    palette: Vec<gdk::RGBA>,
    cache: Option<PathBuf>,
}

impl CoverArt {
    pub fn texture(&self) -> &gdk::Texture {
        self.texture.as_ref()
    }

    pub fn palette(&self) -> &Vec<gdk::RGBA> {
        self.palette.as_ref()
    }

    pub fn cache(&self) -> Option<&PathBuf> {
        self.cache.as_ref()
    }
}

pub enum CoverRequest {
    Ready(CoverArt),
    Missing,
    Pending(async_channel::Receiver<Option<(CoverArt, String)>>),
}

struct CoverJob {
    uuid: String,
    cached_palette: Option<Vec<gdk::RGBA>>,
    path: Option<PathBuf>,
    generation: u64,
}

type CoverWaiter = async_channel::Sender<Option<(CoverArt, String)>>;

fn cover_loader_sender() -> &'static async_channel::Sender<CoverJob> {
    static SENDER: OnceCell<async_channel::Sender<CoverJob>> = OnceCell::new();

    SENDER.get_or_init(|| {
        let (tx, rx) = async_channel::unbounded::<CoverJob>();

        // Keep a single dedicated cover decoding thread to avoid multiplying
        // glibc malloc arenas and cross-thread texture allocation churn.
        let _ = thread::Builder::new()
            .name("cover-loader-0".to_string())
            .spawn(move || {
                while let Ok(job) = rx.recv_blocking() {
                    let result = load_cover_blocking(
                        &job.uuid,
                        job.cached_palette.as_deref(),
                        job.path.as_deref(),
                    );

                    let (waiters, evicted) = {
                        let mut cache = CoverCache::global().lock().unwrap();
                        if cache.generation != job.generation {
                            (None, Vec::new())
                        } else {
                            let mut evicted = Vec::new();
                            match &result {
                                Some((art, actual_uuid)) => {
                                    evicted.extend(cache.add_entry(&job.uuid, art.clone()));
                                    if actual_uuid != &job.uuid {
                                        evicted.extend(cache.add_entry(actual_uuid, art.clone()));
                                    }
                                }
                                None => {
                                    cache.insert_missing(job.uuid.clone());
                                }
                            }
                            (cache.in_flight.remove(&job.uuid), evicted)
                        }
                    };

                    if let Some(waiters) = waiters {
                        for waiter in waiters {
                            let _ = waiter.send_blocking(result.clone());
                        }
                    }

                    if !evicted.is_empty() {
                        drop(evicted);
                        utils::trim_allocator_memory();
                    }
                }
            });

        tx
    })
}

fn load_cover_art_bytes(tag: &lofty::tag::Tag, path: Option<&Path>) -> Option<glib::Bytes> {
    if let Some(picture) = tag.get_picture_type(lofty::picture::PictureType::CoverFront) {
        debug!("Found CoverFront");
        return Some(glib::Bytes::from(picture.data()));
    } else {
        // If we don't have a CoverFront picture, we fall back to Other
        // and BandLogo types
        for picture in tag.pictures() {
            let cover_art = match picture.pic_type() {
                lofty::picture::PictureType::Other => Some(glib::Bytes::from(picture.data())),
                lofty::picture::PictureType::BandLogo => Some(glib::Bytes::from(picture.data())),
                _ => None,
            };

            if cover_art.is_some() {
                debug!("Found fallback");
                return cover_art;
            }
        }
    }

    // We always favour the cover art in the song metadata because it's going
    // to be in a hot cache; looking for a separate file will blow a bunch of
    // caches out of the water, which will slow down loading the song into the
    // playlist model
    if let Some(p) = path {
        let ext_cover_basename = ["Cover", "cover", "Folder", "folder"];
        let ext_cover_ext = ["jpg", "png"];

        for b in &ext_cover_basename {
            for e in &ext_cover_ext {
                let mut cover_file = PathBuf::from(p);
                cover_file.push(format!("{}.{}", b, e));
                debug!("Looking for external cover file: {:?}", &cover_file);

                let f = gio::File::for_path(&cover_file);
                if let Ok((res, _)) = f.load_bytes(None::<&gio::Cancellable>) {
                    debug!("Loading cover from external cover file");
                    return Some(res);
                }
            }
        }
    }

    debug!("No cover art");

    None
}

fn decode_and_cache_cover(uuid: &str, tag: &lofty::tag::Tag, path: &Path) -> Option<CoverArt> {
    debug!("Loading cover art for UUID: {}", uuid);

    let cover_art = load_cover_art_bytes(tag, path.parent());

    // The pixel buffer for the cover art
    let cover_pixbuf = if let Some(ref cover_art) = cover_art {
        utils::load_cover_texture(cover_art)
    } else {
        None
    };

    // Cache the pixel buffer, so that the MPRIS controller can
    // reference it later
    let cache_path = if let Some(ref pixbuf) = cover_pixbuf {
        utils::cache_cover_art(uuid, pixbuf)
    } else {
        None
    };

    // The texture we draw on screen
    let texture = cover_pixbuf.as_ref().map(gdk::Texture::for_pixbuf);

    // The color palette we use for styling the UI
    let palette = if let Some(ref pixbuf) = cover_pixbuf {
        utils::load_palette(pixbuf)
    } else {
        None
    };

    // We want both texture and palette
    if let (Some(texture), Some(palette)) = (texture, palette) {
        Some(CoverArt {
            texture,
            palette,
            cache: cache_path,
        })
    } else {
        None
    }
}

fn load_cached_from_disk(uuid: &str, cached_palette: Option<&[gdk::RGBA]>) -> Option<CoverArt> {
    let mut cache_path = glib::user_cache_dir();
    cache_path.push("amberol");
    cache_path.push("covers");
    cache_path.push(format!("{}.png", uuid));

    if !cache_path.exists() {
        return None;
    }

    debug!("Loading cached cover art from {:?}", &cache_path);

    let (texture, palette) = match cached_palette {
        Some(p) if !p.is_empty() => {
            let texture = gdk::Texture::from_filename(&cache_path).ok()?;
            (texture, p.to_vec())
        }
        _ => {
            let pixbuf = gdk_pixbuf::Pixbuf::from_file(&cache_path).ok()?;
            let texture = gdk::Texture::for_pixbuf(&pixbuf);
            let palette = utils::load_palette(&pixbuf)?;
            (texture, palette)
        }
    };

    Some(CoverArt {
        texture,
        palette,
        cache: Some(cache_path),
    })
}

fn load_from_audio_file(path: &Path) -> Option<(CoverArt, String)> {
    use lofty::{prelude::TaggedFileExt, probe::Probe};

    let file_probe = Probe::open(path).ok()?;
    let tagged_file = file_probe.guess_file_type().ok()?.read().ok()?;

    if let Some(tag) = tagged_file.primary_tag() {
        let uuid = CoverCache::compute_uuid(path, tag);
        if let Some(art) = decode_and_cache_cover(&uuid, tag, path) {
            return Some((art, uuid));
        }
    } else {
        for tag in tagged_file.tags() {
            let uuid = CoverCache::compute_uuid(path, tag);
            if let Some(art) = decode_and_cache_cover(&uuid, tag, path) {
                return Some((art, uuid));
            }
        }
    }

    None
}

fn load_cover_blocking(
    uuid: &str,
    cached_palette: Option<&[gdk::RGBA]>,
    path: Option<&Path>,
) -> Option<(CoverArt, String)> {
    if let Some(art) = load_cached_from_disk(uuid, cached_palette) {
        return Some((art, uuid.to_string()));
    }

    if let Some(path) = path {
        return load_from_audio_file(path);
    }

    None
}

#[derive(Debug)]
pub struct CoverCache {
    entries: HashMap<String, CacheEntry>,
    access_counter: u64,
    missing: HashSet<String>,
    in_flight: HashMap<String, Vec<CoverWaiter>>,
    generation: u64,
}

impl CoverCache {
    pub fn global() -> &'static Mutex<CoverCache> {
        static CACHE: OnceCell<Mutex<CoverCache>> = OnceCell::new();

        CACHE.get_or_init(|| {
            let c = CoverCache::new();
            Mutex::new(c)
        })
    }

    fn new() -> Self {
        CoverCache {
            entries: HashMap::new(),
            access_counter: 0,
            missing: HashSet::new(),
            in_flight: HashMap::new(),
            generation: 0,
        }
    }

    fn insert_missing(&mut self, uuid: String) {
        if self.missing.len() >= MAX_MISSING_ENTRIES && !self.missing.contains(&uuid) {
            self.missing.clear();
        }
        self.missing.insert(uuid);
    }

    fn add_entry(&mut self, uuid: &str, cover: CoverArt) -> Vec<CoverArt> {
        self.missing.remove(uuid);
        self.access_counter = self.access_counter.wrapping_add(1);
        let stamp = self.access_counter;
        self.entries.insert(
            uuid.to_string(),
            CacheEntry {
                art: cover,
                last_used: stamp,
            },
        );

        let mut evicted = Vec::new();
        while self.entries.len() > MAX_CACHE_ENTRIES {
            if let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(k, _)| k.clone())
            {
                if let Some(entry) = self.entries.remove(&oldest_key) {
                    evicted.push(entry.art);
                }
            } else {
                break;
            }
        }
        evicted
    }

    pub fn lookup_cached(uuid: &str) -> Option<CoverArt> {
        let mut cache = CoverCache::global().lock().unwrap();
        let next_stamp = cache.access_counter.wrapping_add(1);
        if let Some(entry) = cache.entries.get_mut(uuid) {
            entry.last_used = next_stamp;
            let art = entry.art.clone();
            cache.access_counter = next_stamp;
            Some(art)
        } else {
            None
        }
    }

    pub fn disk_cache_path(uuid: &str) -> PathBuf {
        let mut cache_path = glib::user_cache_dir();
        cache_path.push("amberol");
        cache_path.push("covers");
        cache_path.push(format!("{}.png", uuid));
        cache_path
    }

    /// Cache cover PNG to disk and compute its palette without holding the
    /// global cache lock or retaining a decoded gdk::Texture in RAM.
    pub fn cache_cover_from_tag(
        path: &Path,
        tag: &lofty::tag::Tag,
    ) -> Option<(String, Option<Vec<gdk::RGBA>>, Option<PathBuf>)> {
        let uuid = Self::compute_uuid(path, tag);

        {
            let cache = CoverCache::global().lock().unwrap();
            if cache.missing.contains(&uuid) {
                return None;
            }
            if let Some(entry) = cache.entries.get(&uuid) {
                return Some((
                    uuid,
                    Some(entry.art.palette().clone()),
                    entry.art.cache().cloned(),
                ));
            }
        }

        let cache_path = Self::disk_cache_path(&uuid);
        if cache_path.exists() {
            let palette = gdk_pixbuf::Pixbuf::from_file(&cache_path)
                .ok()
                .and_then(|pixbuf| utils::load_palette(&pixbuf));
            return Some((uuid, palette, Some(cache_path)));
        }

        let cover_art = load_cover_art_bytes(tag, path.parent())?;
        let cover_pixbuf = utils::load_cover_texture(&cover_art)?;
        let saved_path = utils::cache_cover_art(&uuid, &cover_pixbuf);
        let palette = utils::load_palette(&cover_pixbuf);
        drop(cover_pixbuf);

        if saved_path.is_some() || palette.is_some() {
            Some((uuid, palette, saved_path))
        } else {
            let mut cache = CoverCache::global().lock().unwrap();
            cache.insert_missing(uuid);
            None
        }
    }

    pub fn request_async(
        uuid: String,
        cached_palette: Option<Vec<gdk::RGBA>>,
        path: Option<PathBuf>,
    ) -> CoverRequest {
        let mut cache = CoverCache::global().lock().unwrap();
        let next_stamp = cache.access_counter.wrapping_add(1);
        if let Some(entry) = cache.entries.get_mut(&uuid) {
            entry.last_used = next_stamp;
            let art = entry.art.clone();
            cache.access_counter = next_stamp;
            return CoverRequest::Ready(art);
        }
        if cache.missing.contains(&uuid) {
            return CoverRequest::Missing;
        }

        let (tx, rx) = async_channel::bounded(1);
        if let Some(waiters) = cache.in_flight.get_mut(&uuid) {
            waiters.push(tx);
            return CoverRequest::Pending(rx);
        }

        let generation = cache.generation;
        cache.in_flight.insert(uuid.clone(), vec![tx]);
        drop(cache);

        let _ = cover_loader_sender().send_blocking(CoverJob {
            uuid,
            cached_palette,
            path,
            generation,
        });

        CoverRequest::Pending(rx)
    }

    pub fn compute_uuid(path: &Path, tag: &lofty::tag::Tag) -> String {
        let mut album_artist = None;
        let mut track_artist = None;
        let mut album = None;

        fn get_text_value(value: &lofty::tag::ItemValue) -> Option<String> {
            match value {
                lofty::tag::ItemValue::Text(s) => Some(s.to_string()),
                _ => None,
            }
        }

        for item in tag.items() {
            match item.key() {
                lofty::prelude::ItemKey::AlbumTitle => album = get_text_value(item.value()),
                lofty::prelude::ItemKey::AlbumArtist => album_artist = get_text_value(item.value()),
                lofty::prelude::ItemKey::TrackArtist => track_artist = get_text_value(item.value()),
                _ => (),
            };
        }

        // We use the album and artist to ensure we share the
        // same cover data for every track in the album; if we
        // don't have an album, we use the file name
        let mut hasher = Sha256::new();
        if let Some(album) = album {
            hasher.update(&album);

            if let Some(artist) = album_artist {
                hasher.update(&artist);
            } else if let Some(artist) = track_artist {
                hasher.update(&artist);
            }

            if let Some(parent) = path.parent() {
                hasher.update(parent.to_string_lossy().as_bytes());
            }
        } else {
            hasher.update(path.to_string_lossy().as_bytes());
        }

        format!("{:x}", hasher.finalize())
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.missing.clear();
        self.in_flight.clear();
        self.access_counter = 0;
        self.generation = self.generation.wrapping_add(1);
    }
}
