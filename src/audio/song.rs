// SPDX-FileCopyrightText: 2022  Emmanuele Bassi
// SPDX-License-Identifier: GPL-3.0-or-later

use std::{
    cell::{Cell, RefCell},
    fmt::{self, Display, Formatter},
    path::PathBuf,
    time::Instant,
};

use glib::{ParamSpec, ParamSpecBoolean, ParamSpecObject, ParamSpecString, ParamSpecUInt, Value};
use gtk::{gdk, gio, glib, prelude::*, subclass::prelude::*};
use itertools::Itertools;
use lofty::{
    prelude::{Accessor, TaggedFileExt},
    probe::Probe,
    tag::ItemKey,
};
use log::{debug, warn};
use once_cell::sync::Lazy;
use sha2::{Digest, Sha256};

use crate::{
    audio::cover_cache::{CoverCache, CoverRequest},
    i18n::i18n,
};

#[derive(Debug, Clone)]
pub struct SongData {
    artist: Option<String>,
    title: Option<String>,
    album: Option<String>,
    cover_uuid: Option<String>,
    cached_palette: Option<Vec<gdk::RGBA>>,
    cover_cache_path: Option<PathBuf>,
    uuid: Option<String>,
    duration: u64,
    file: gio::File,
}

impl SongData {
    pub fn artist(&self) -> Option<&str> {
        self.artist.as_deref()
    }

    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    pub fn album(&self) -> Option<&str> {
        self.album.as_deref()
    }

    pub fn uuid(&self) -> Option<&str> {
        self.uuid.as_deref()
    }

    pub fn cover_uuid(&self) -> Option<&str> {
        self.cover_uuid.as_deref()
    }

    pub fn duration(&self) -> u64 {
        self.duration
    }

    pub fn cover_palette(&self) -> Option<&Vec<gdk::RGBA>> {
        self.cached_palette.as_ref()
    }

    pub fn cover_cache(&self) -> Option<&PathBuf> {
        self.cover_cache_path.as_ref()
    }

    pub fn from_uri(uri: &str) -> Self {
        let now = Instant::now();

        let file = gio::File::for_uri(uri);
        let path = file.path().expect("Unable to find file");

        let (mime_type, _) = gio::content_type_guess(Some(&path), None);
        if !mime_type.starts_with("audio") || mime_type.ends_with("x-mpegurl") {
            return SongData::default();
        }

        let file_probe = match Probe::open(&path) {
            Ok(p) => p,
            Err(e) => {
                warn!("Unable to open file {:?}: {}", path, e);
                return SongData::default();
            }
        };

        let tagged_file = match file_probe.guess_file_type() {
            Ok(t) => match t.read() {
                Ok(f) => f,
                Err(e) => {
                    warn!("Unable to read parsed file {:?}: {}", path, e);
                    return SongData::default();
                }
            },
            Err(e) => {
                warn!("Unable to parse file type {:?}: {}", path, e);
                return SongData::default();
            }
        };

        let mut artist = None;
        let mut title = None;
        let mut album = None;
        let mut cover_uuid = None;
        let mut cached_palette = None;
        let mut cover_cache_path = None;
        if let Some(tag) = tagged_file.primary_tag() {
            debug!("Found primary tag");
            artist = Some(tag.get_strings(ItemKey::TrackArtist).join(", "));
            title = tag.title().map(|s| s.to_string());
            album = tag.album().map(|s| s.to_string());
            if let Some((uuid, palette, cache_path)) = CoverCache::cache_cover_from_tag(&path, tag)
            {
                cover_uuid = Some(uuid);
                cached_palette = palette;
                cover_cache_path = cache_path;
            }
        } else {
            warn!("Unable to load primary tag for: {}", uri);
            for tag in tagged_file.tags() {
                debug!("Found tag: {:?}", tag.tag_type());
                artist = Some(tag.get_strings(ItemKey::TrackArtist).join(", "));
                title = tag.title().map(|s| s.to_string());
                album = tag.album().map(|s| s.to_string());
                if let Some((uuid, palette, cache_path)) =
                    CoverCache::cache_cover_from_tag(&path, tag)
                {
                    cover_uuid = Some(uuid);
                    cached_palette = palette;
                    cover_cache_path = cache_path;
                }

                if artist.is_some() && title.is_some() {
                    break;
                }
            }
        };

        let uuid = match file.query_info(
            "standard::display-name",
            gio::FileQueryInfoFlags::NONE,
            gio::Cancellable::NONE,
        ) {
            Ok(info) => {
                let mut hasher = Sha256::new();

                hasher.update(info.display_name().as_str());

                if let Some(ref artist) = artist {
                    hasher.update(artist);
                }
                if let Some(ref title) = title {
                    hasher.update(title);
                }
                if let Some(ref album) = album {
                    hasher.update(album);
                }

                Some(format!("{:x}", hasher.finalize()))
            }
            _ => None,
        };

        let properties = lofty::prelude::AudioFile::properties(&tagged_file);
        let duration = properties.duration().as_secs();

        debug!(
            "Song {:?} ('{:?}') loading time: {} ms",
            &uuid,
            &title,
            now.elapsed().as_millis()
        );

        SongData {
            artist,
            title,
            album,
            cover_uuid,
            cached_palette,
            cover_cache_path,
            uuid,
            duration,
            file,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn from_cached(
        uri: &str,
        artist: Option<String>,
        title: Option<String>,
        album: Option<String>,
        duration: u64,
        uuid: Option<String>,
        cover_uuid: Option<String>,
        cached_palette: Option<Vec<gdk::RGBA>>,
    ) -> Self {
        let cover_cache_path = cover_uuid
            .as_deref()
            .map(CoverCache::disk_cache_path)
            .filter(|p| p.exists());
        SongData {
            artist,
            title,
            album,
            cover_uuid,
            cached_palette,
            cover_cache_path,
            uuid,
            duration,
            file: gio::File::for_uri(uri),
        }
    }

    pub fn uri(&self) -> String {
        self.file.uri().to_string()
    }

    pub fn file(&self) -> gio::File {
        self.file.clone()
    }
}

impl Default for SongData {
    fn default() -> Self {
        SongData {
            artist: Some("Invalid Artist".to_string()),
            title: Some("Invalid Title".to_string()),
            album: Some("Invalid Album".to_string()),
            cover_uuid: None,
            cached_palette: None,
            cover_cache_path: None,
            uuid: None,
            duration: 0,
            file: gio::File::for_path("/does-not-exist"),
        }
    }
}

mod imp {
    use super::*;

    #[derive(Debug, Default)]
    pub struct Song {
        pub data: RefCell<SongData>,
        pub playing: Cell<bool>,
        pub selected: Cell<bool>,
        pub cover_loaded: Cell<bool>,
        pub cover_loading: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Song {
        const NAME: &'static str = "AmberolSong";
        type Type = super::Song;
    }

    impl ObjectImpl for Song {
        fn properties() -> &'static [ParamSpec] {
            static PROPERTIES: Lazy<Vec<ParamSpec>> = Lazy::new(|| {
                vec![
                    ParamSpecString::builder("uri").construct_only().build(),
                    ParamSpecString::builder("artist").read_only().build(),
                    ParamSpecString::builder("title").read_only().build(),
                    ParamSpecString::builder("album").read_only().build(),
                    ParamSpecUInt::builder("duration").read_only().build(),
                    ParamSpecObject::builder::<gdk::Texture>("cover")
                        .read_only()
                        .build(),
                    ParamSpecBoolean::builder("playing").build(),
                    ParamSpecBoolean::builder("selected").build(),
                ]
            });
            PROPERTIES.as_ref()
        }

        fn set_property(&self, _id: usize, value: &Value, pspec: &ParamSpec) {
            match pspec.name() {
                "uri" => {
                    let obj = self.obj();
                    if let Ok(p) = value.get::<&str>() {
                        self.data.replace(SongData::from_uri(p));
                        self.cover_loaded.set(false);
                        obj.notify("artist");
                        obj.notify("title");
                        obj.notify("album");
                        obj.notify("duration");
                        obj.notify("cover");
                    }
                }
                "playing" => {
                    let p = value.get::<bool>().expect("Value must be a boolean");
                    self.playing.set(p);
                }
                "selected" => {
                    let p = value.get::<bool>().expect("Value must be a boolean");
                    self.selected.set(p);
                }
                _ => unimplemented!(),
            }
        }

        fn property(&self, _id: usize, pspec: &ParamSpec) -> Value {
            let obj = self.obj();
            match pspec.name() {
                "artist" => obj.artist().to_value(),
                "title" => obj.title().to_value(),
                "album" => obj.album().to_value(),
                "duration" => obj.duration().to_value(),
                "uri" => obj.uri().to_value(),
                "cover" => obj.cover_texture().to_value(),
                "playing" => self.playing.get().to_value(),
                "selected" => self.selected.get().to_value(),
                _ => unimplemented!(),
            }
        }
    }
}

glib::wrapper! {
    pub struct Song(ObjectSubclass<imp::Song>);
}

impl Song {
    pub fn new(uri: &str) -> Self {
        glib::Object::builder::<Self>().property("uri", uri).build()
    }

    pub fn from_uri(uri: &str) -> Result<Song, &'static str> {
        let res = Song::new(uri);
        if res.equals(&Song::default()) {
            Err("Invalid song")
        } else {
            Ok(res)
        }
    }

    pub fn empty() -> Self {
        glib::Object::new()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn from_cached(
        uri: &str,
        artist: Option<String>,
        title: Option<String>,
        album: Option<String>,
        duration: u64,
        uuid: Option<String>,
        cover_uuid: Option<String>,
        cached_palette: Option<Vec<gdk::RGBA>>,
    ) -> Self {
        let song = Song::empty();
        let has_cover = cover_uuid.is_some();
        song.imp().data.replace(SongData::from_cached(
            uri,
            artist,
            title,
            album,
            duration,
            uuid,
            cover_uuid,
            cached_palette,
        ));
        song.imp().cover_loaded.set(!has_cover);
        song
    }

    fn ensure_cover_loaded(&self) -> Option<gdk::Texture> {
        let (cover_uuid, cached_palette, path) = {
            let data = self.imp().data.borrow();
            (
                data.cover_uuid.clone(),
                data.cached_palette.clone(),
                data.file.path(),
            )
        };

        let Some(cover_uuid) = cover_uuid else {
            self.imp().cover_loaded.set(true);
            return None;
        };

        if let Some(cover_art) = CoverCache::lookup_cached(&cover_uuid) {
            {
                let mut data = self.imp().data.borrow_mut();
                if data.cached_palette.is_none() {
                    data.cached_palette = Some(cover_art.palette().clone());
                }
                if data.cover_cache_path.is_none() {
                    data.cover_cache_path = cover_art.cache().cloned();
                }
            }
            self.imp().cover_loaded.set(true);
            return Some(cover_art.texture().clone());
        }

        if self.imp().cover_loading.get() {
            return None;
        }

        match CoverCache::request_async(cover_uuid, cached_palette, path) {
            CoverRequest::Ready(cover_art) => {
                {
                    let mut data = self.imp().data.borrow_mut();
                    if data.cached_palette.is_none() {
                        data.cached_palette = Some(cover_art.palette().clone());
                    }
                    if data.cover_cache_path.is_none() {
                        data.cover_cache_path = cover_art.cache().cloned();
                    }
                }
                self.imp().cover_loaded.set(true);
                Some(cover_art.texture().clone())
            }
            CoverRequest::Missing => {
                self.imp().cover_loaded.set(true);
                None
            }
            CoverRequest::Pending(rx) => {
                self.imp().cover_loading.set(true);
                let song_weak = self.downgrade();
                glib::spawn_future_local(async move {
                    match rx.recv().await {
                        Ok(res) => {
                            if let Some(song) = song_weak.upgrade() {
                                song.imp().cover_loading.set(false);
                                song.imp().cover_loaded.set(true);
                                if let Some((cover_art, new_uuid)) = res {
                                    {
                                        let mut data = song.imp().data.borrow_mut();
                                        data.cover_uuid = Some(new_uuid);
                                        if data.cached_palette.is_none() {
                                            data.cached_palette =
                                                Some(cover_art.palette().clone());
                                        }
                                        if data.cover_cache_path.is_none() {
                                            data.cover_cache_path = cover_art.cache().cloned();
                                        }
                                    }
                                    // Keep cover_art alive while notify("cover") synchronously
                                    // reads it back from the bounded LRU cache.
                                    song.notify("cover");
                                    drop(cover_art);
                                }
                            }
                        }
                        Err(_) => {
                            if let Some(song) = song_weak.upgrade() {
                                song.imp().cover_loading.set(false);
                            }
                        }
                    }
                });
                None
            }
        }
    }

    pub fn equals(&self, other: &Self) -> bool {
        if self.uuid().is_some() && other.uuid().is_some() {
            self.uuid() == other.uuid()
        } else {
            self.uri() == other.uri()
        }
    }

    pub fn uri(&self) -> String {
        self.imp().data.borrow().uri()
    }

    pub fn artist(&self) -> String {
        match self.imp().data.borrow().artist() {
            Some(artist) => artist.to_string(),
            None => i18n("Unknown artist"),
        }
    }

    pub fn title(&self) -> String {
        match self.imp().data.borrow().title() {
            Some(title) => title.to_string(),
            None => i18n("Unknown title"),
        }
    }

    pub fn album(&self) -> String {
        match self.imp().data.borrow().album() {
            Some(album) => album.to_string(),
            None => i18n("Unknown album"),
        }
    }

    pub fn raw_artist(&self) -> Option<String> {
        self.imp().data.borrow().artist().map(|s| s.to_string())
    }

    pub fn raw_title(&self) -> Option<String> {
        self.imp().data.borrow().title().map(|s| s.to_string())
    }

    pub fn raw_album(&self) -> Option<String> {
        self.imp().data.borrow().album().map(|s| s.to_string())
    }

    pub fn cached_or_loaded_palette(&self) -> Option<Vec<gdk::RGBA>> {
        self.imp().data.borrow().cover_palette().cloned()
    }

    pub fn cover_texture(&self) -> Option<gdk::Texture> {
        self.ensure_cover_loaded()
    }

    pub fn cover_color(&self) -> Option<gdk::RGBA> {
        if self.imp().data.borrow().cover_palette().is_none() {
            let _ = self.ensure_cover_loaded();
        }
        self.imp()
            .data
            .borrow()
            .cover_palette()
            .and_then(|p| p.first().copied())
    }

    pub fn cover_palette(&self) -> Option<Vec<gdk::RGBA>> {
        if self.imp().data.borrow().cover_palette().is_none() {
            let _ = self.ensure_cover_loaded();
        }
        self.imp().data.borrow().cover_palette().cloned()
    }

    pub fn cover_uuid(&self) -> Option<String> {
        self.imp().data.borrow().cover_uuid().map(|s| s.to_string())
    }

    pub fn cover_cache(&self) -> Option<PathBuf> {
        if self.imp().data.borrow().cover_cache().is_none() {
            let _ = self.ensure_cover_loaded();
        }
        self.imp().data.borrow().cover_cache().cloned()
    }

    pub fn duration(&self) -> u64 {
        self.imp().data.borrow().duration()
    }

    pub fn playing(&self) -> bool {
        self.imp().playing.get()
    }

    pub fn set_playing(&self, playing: bool) {
        let was_playing = self.imp().playing.replace(playing);
        if was_playing != playing {
            self.notify("playing");
        }
    }

    pub fn selected(&self) -> bool {
        self.imp().selected.get()
    }

    pub fn set_selected(&self, selected: bool) {
        let was_selected = self.imp().selected.replace(selected);
        if was_selected != selected {
            self.notify("selected");
        }
    }

    pub fn uuid(&self) -> Option<String> {
        self.imp().data.borrow().uuid().map(|s| s.to_string())
    }

    pub fn search_key(&self) -> String {
        format!("{} {} {}", self.artist(), self.album(), self.title())
    }

    pub fn file(&self) -> gio::File {
        self.imp().data.borrow().file()
    }
}

impl Default for Song {
    fn default() -> Self {
        Self::empty()
    }
}

impl Display for Song {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        write!(
            f,
            "Song {{ uuid: {}, uri: {}, artist: '{}', title: '{}' }}",
            self.uuid().unwrap(),
            self.uri(),
            self.artist(),
            self.title()
        )
    }
}
