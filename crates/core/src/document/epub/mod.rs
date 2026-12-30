use std::io::Read;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::collections::BTreeSet;
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use fxhash::FxHashMap;
use zip::ZipArchive;
use percent_encoding::percent_decode_str;
use anyhow::{Error, format_err};
use regex::Regex;
use crate::framebuffer::Pixmap;
use crate::helpers::{Normalize, decode_entities, safe_slice};
use crate::document::{Document, Location, TextLocation, TocEntry, BoundedText, chapter_from_uri};
use crate::unit::pt_to_px;
use crate::geom::{Rectangle, Boundary, Edge, CycleDir};
use super::pdf::PdfOpener;
use super::html::dom::{XmlTree, NodeRef, NodeData};
use super::html::engine::{Page, Engine, ResourceFetcher, is_block_for_layout};
use super::html::layout::{StyleData, LoopContext};
use super::html::layout::{RootData, DrawState, DrawCommand, TextCommand, ImageCommand};
use super::html::layout::TextAlign;
use super::html::style::StyleSheet;
use super::html::css::CssParser;
use super::html::xml::XmlParser;
use crate::document::BYTES_PER_PAGE;
pub(crate) mod cache;
mod idle;
pub use self::idle::PageIndex;
use self::cache::{DiskCache, LayoutKey, PendingWrite};

const VIEWER_STYLESHEET: &str = "css/epub.css";
const USER_STYLESHEET: &str = "css/epub-user.css";

type AnchorOffsets = FxHashMap<String, usize>;

impl ResourceFetcher for ZipArchive<File> {
    fn fetch(&mut self, name: &str) -> Result<Vec<u8>, Error> {
        let mut file = self.by_name(name)?;
        let mut buf = Vec::new();
        file.read_to_end(&mut buf)?;
        Ok(buf)
    }
}

pub struct EpubDocument {
    search_mode: bool,
    cancel_token: Option<Arc<AtomicBool>>,
    book_path: PathBuf,
    archive: ZipArchive<File>,
    info: XmlTree,
    parent: PathBuf,
    engine: Engine,
    spine: Vec<Chunk>,
    cache: FxHashMap<usize, Arc<Vec<Page>>>,
    chapter_anchors: FxHashMap<usize, AnchorOffsets>,
    content_start_anchors: FxHashMap<usize, BTreeSet<String>>,
    ignore_document_css: bool,
    extra_css: Option<String>,
    disk_cache: Option<DiskCache>,
    layout_key: Option<LayoutKey>,
    font_family: Option<(String, String)>,
    pending_writes: Vec<PendingWrite>,
}

#[derive(Debug)]
struct Chunk {
    path: String,
    size: usize,
}

unsafe impl Send for EpubDocument {}
unsafe impl Sync for EpubDocument {}

// Read only: callers cannot accidentally trigger layout through page_index().
fn cached_page_index(pages: &[Page], offset: usize) -> Option<usize> {
    pages.iter().rposition(|page| page.first().map_or(false, |dc| dc.offset() <= offset))
        .or_else(|| if pages.is_empty() { None } else { Some(0) })
}

impl EpubDocument {
    pub fn new<P: AsRef<Path>>(path: P) -> Result<EpubDocument, Error> {
        let book_path = path.as_ref().to_path_buf();
        let file = File::open(&book_path)?;
        let mut archive = ZipArchive::new(file)?;

        let opf_path = {
            let mut zf = archive.by_name("META-INF/container.xml")?;
            let mut text = String::new();
            zf.read_to_string(&mut text)?;
            let root = XmlParser::new(&text).parse();
            root.root().find("rootfile")
                .and_then(|e| e.attribute("full-path"))
                .map(String::from)
        }.ok_or_else(|| format_err!("can't get the OPF path"))?;

        let parent = Path::new(&opf_path).parent()
                          .unwrap_or_else(|| Path::new(""));

        let text = {
            let mut zf = archive.by_name(&opf_path)?;
            let mut text = String::new();
            zf.read_to_string(&mut text)?;
            text
        };

        let info = XmlParser::new(&text).parse();
        let mut spine = Vec::new();

        {
            let manifest = info.root().find("manifest")
                               .ok_or_else(|| format_err!("the manifest is missing"))?;

            let spn = info.root().find("spine")
                         .ok_or_else(|| format_err!("the spine is missing"))?;

            for child in spn.children() {
                let vertebra_opt = child.attribute("idref").and_then(|idref| {
                    manifest.find_by_id(idref)
                }).and_then(|entry| {
                    entry.attribute("href")
                }).and_then(|href| {
                    let href = decode_entities(href);
                    let href = percent_decode_str(&href).decode_utf8_lossy();
                    let href_path = parent.join::<&str>(href.as_ref());
                    href_path.to_str().and_then(|path| {
                        archive.by_name(path).map_err(|e| {
                            eprintln!("Can't retrieve '{}' from the archive: {:#}.", path, e)
                        // We're assuming that the size of the spine is less than 4 GiB.
                        }).map(|zf| (zf.size() as usize, path.to_string())).ok()
                    })
                });

                if let Some((size, path)) = vertebra_opt {
                    spine.push(Chunk { path, size });
                }
            }
        }

        if spine.is_empty() {
            return Err(format_err!("the spine is empty"));
        }

        Ok(EpubDocument {
            search_mode: false,
            cancel_token: None,
            book_path,
            archive,
            info,
            parent: parent.to_path_buf(),
            engine: Engine::new(),
            spine,
            cache: FxHashMap::default(),
            chapter_anchors: FxHashMap::default(),
            content_start_anchors: FxHashMap::default(),
            ignore_document_css: false,
            extra_css: None,
            disk_cache: None,
            layout_key: None,
            font_family: None,
            pending_writes: Vec::new(),
        })
    }

    fn clear_page_cache(&mut self) {
        self.cache.clear();
        self.layout_key = None;
        self.pending_writes.clear();
    }

    fn resolved_css(&self) -> Option<String> {
        self.extra_css.as_ref().map(|text| {
            text.replace("%fontsize%", &format!("{:.1}pt", self.engine.font_size))
                .replace("%lineheight%", &format!("{:.3}em", self.engine.line_height))
                .replace("%textalign%", &self.engine.text_align.to_string().to_lowercase())
        })
    }

    fn disk_key(&mut self) -> Option<LayoutKey> {
        let disk = self.disk_cache.as_ref()?;
        if self.layout_key.is_none() {
            let margin = &self.engine.margin;
            let key = LayoutKey::new(&self.book_path, disk.book_stamp.clone(),
                self.engine.dims, self.engine.dpi, self.engine.font_size,
                [margin.top, margin.right, margin.bottom, margin.left],
                self.engine.text_align, self.engine.line_height,
                self.engine.hyphen_penalty, self.engine.stretch_tolerance,
                self.ignore_document_css, self.resolved_css(), self.font_family.clone());
            match key {
                Ok(key) => self.layout_key = Some(key),
                Err(error) => {
                    eprintln!("Layout cache disabled for {}: {error}", self.book_path.display());
                    self.disk_cache = None;
                    return None;
                },
            }
        }
        self.layout_key.clone()
    }

    fn load_cached_spine(&mut self, index: usize) -> bool {
        #[cfg(feature = "prefetch-profiling")]
        let started = std::time::Instant::now();
        let Some(key) = self.disk_key() else { return false; };
        let Some(disk) = &self.disk_cache else { return false; };
        let spine = &self.spine[index];
        let Some(loaded) = disk.read(&key, index, &spine.path, spine.size) else {
            #[cfg(feature = "prefetch-profiling")]
            tracing::info!(target: "plato_prefetch", stage = "layout-cache-miss", index,
                read_ms = started.elapsed().as_secs_f64() * 1000.0);
            return false;
        };
        #[cfg(feature = "prefetch-profiling")]
        tracing::info!(target: "plato_prefetch", stage = "layout-cache-hit", index,
            pages = loaded.pages.len(), read_ms = started.elapsed().as_secs_f64() * 1000.0);
        // A disk hit bypasses build_display_list, which normally initializes
        // the font set needed later by render_page.
        self.engine.load_fonts();
        self.chapter_anchors.insert(index, loaded.anchors);
        self.content_start_anchors.insert(index, loaded.content_starts);
        self.cache.insert(index, Arc::new(loaded.pages));
        true
    }

    pub(crate) fn prepare_for_search(&mut self) {
        self.search_mode = true;
    }

    fn ensure_pages(&mut self, index: usize, start_offset: usize) {
        if self.layout_cancelled() { return; }
        if self.cache.contains_key(&index) { return; }
        // A search visits spines sequentially. Keep just the current one,
        // and leave cache publication on misses to the pagination workers.
        if self.search_mode {
            self.cache.clear();
            self.chapter_anchors.clear();
            self.content_start_anchors.clear();
        }
        // Background requests join an in-flight layout before checking disk.
        let reservation = if self.cancel_token.is_some() {
            self.disk_key().and_then(|key| {
                let path = self.disk_cache.as_ref()?.entry_path(&key, index);
                cache::Reservation::acquire(path, self.cancel_token.as_deref())
            })
        } else { None };
        self.ensure_reserved_pages(index, start_offset, reservation);
    }

    fn ensure_reserved_pages(&mut self, index: usize, start_offset: usize,
                             reservation: Option<cache::Reservation>) {
        if self.layout_cancelled() { return; }
        if self.load_cached_spine(index) { return; }
        if self.layout_cancelled() { return; }
        #[cfg(feature = "prefetch-profiling")]
        let started = std::time::Instant::now();
        let pages = Arc::new(self.build_display_list(index, start_offset));
        if self.layout_cancelled() {
            self.chapter_anchors.remove(&index);
            self.content_start_anchors.remove(&index);
            return;
        }
        #[cfg(feature = "prefetch-profiling")]
        tracing::info!(target: "plato_prefetch", stage = "layout-cache-built", index,
            pages = pages.len(), layout_ms = started.elapsed().as_secs_f64() * 1000.0);
        if let Some(key) = self.disk_key().filter(|_| !self.search_mode) {
            if let (Some(disk), Some(anchors), Some(starts)) =
                (&self.disk_cache, self.chapter_anchors.get(&index), self.content_start_anchors.get(&index)) {
                let spine = &self.spine[index];
                self.pending_writes.push(PendingWrite {
                    reservation,
                    disk: disk.clone(), key, index, spine_path: spine.path.clone(),
                    spine_size: spine.size, pages: pages.clone(), anchors: anchors.clone(),
                    content_starts: starts.clone(),
                });
            }
        }
        self.cache.insert(index, pages);
    }

    #[inline]
    fn layout_cancelled(&self) -> bool {
        self.cancel_token.as_ref().map_or(false, |token| token.load(Ordering::Relaxed))
    }

    fn offset(&self, index: usize) -> usize {
        self.spine.iter().take(index).map(|c| c.size).sum()
    }

    fn size(&self) -> usize {
        self.offset(self.spine.len())
    }

    fn vertebra_coordinates_with<F>(&self, test: F) -> Option<(usize, usize)>
                           where F: Fn(usize, usize) -> bool {
        let mut start_offset = 0;
        let mut end_offset = start_offset;
        let mut index = 0;

        while index < self.spine.len() {
            end_offset += self.spine[index].size;
            if test(index, end_offset) {
                return Some((index, start_offset))
            }
            start_offset = end_offset;
            index += 1;
        }

        None
    }

    fn vertebra_coordinates(&self, offset: usize) -> Option<(usize, usize)> {
        self.vertebra_coordinates_with(|_, end_offset| {
            offset < end_offset
        })
    }

    fn vertebra_coordinates_from_name(&self, name: &str) -> Option<(usize, usize)> {
        self.vertebra_coordinates_with(|index, _| {
            self.spine[index].path == name
        })
    }

    fn set_margin(&mut self, margin: &Edge) {
        self.engine.set_margin(margin);
        self.clear_page_cache();
    }

    fn set_font_size(&mut self, font_size: f32) {
        self.engine.set_font_size(font_size);
        self.clear_page_cache();
    }

    #[inline]
    fn rect(&self) -> Rectangle {
        let (width, height) = self.engine.dims;
        rect![0, 0, width as i32, height as i32]
    }

    fn walk_toc_ncx(&mut self, node: NodeRef, toc_dir: &Path, index: &mut usize) -> Vec<TocEntry> {
        let mut entries = Vec::new();
        // TODO: Take `playOrder` into account?

        for child in node.children() {
            if child.tag_name() == Some("navPoint") {
                let title = child.find("navLabel").and_then(|label| {
                    label.find("text")
                }).map(|text| {
                    decode_entities(&text.text()).into_owned()
                }).unwrap_or_default();

                // Example URI: pr03.html#codecomma_and_what_to_do_with_it
                let rel_uri = child.find("content").and_then(|content| {
                    content.attribute("src")
                           .map(|src| percent_decode_str(&decode_entities(src)).decode_utf8_lossy()
                                                                               .into_owned())
                }).unwrap_or_default();

                let loc = toc_dir.join(&rel_uri).normalize().to_str()
                                 .map(|uri| Location::Uri(uri.to_string()));

                let current_index = *index;
                *index += 1;

                let sub_entries = if child.children().count() > 2 {
                    self.walk_toc_ncx(child, toc_dir, index)
                } else {
                    Vec::new()
                };

                if let Some(location) = loc {
                    entries.push(TocEntry {
                        title,
                        location,
                        index: current_index,
                        children: sub_entries,
                    });
                }
            }
        }

        entries
    }

    fn walk_toc_nav(&mut self, node: NodeRef, toc_dir: &Path, index: &mut usize) -> Vec<TocEntry> {
        let mut entries = Vec::new();

        for child in node.children() {
            if child.tag_name() == Some("li") {
                let link = child.children()
                                .find(|child| child.tag_name() == Some("a"));
                let title = link.map(|link| {
                    decode_entities(&link.text()).into_owned()
                }).unwrap_or_default();
                let rel_uri = link.and_then(|link| {
                    link.attribute("href")
                        .map(|href| percent_decode_str(&decode_entities(href))
                                                      .decode_utf8_lossy()
                                                      .into_owned())
                }).unwrap_or_default();

                let loc = toc_dir.join(&rel_uri).normalize().to_str()
                                 .map(|uri| Location::Uri(uri.to_string()));

                let current_index = *index;
                *index += 1;

                let sub_entries = if let Some(sub_list) = child.find("ol") {
                    self.walk_toc_nav(sub_list, toc_dir, index)
                } else {
                    Vec::new()
                };

                if let Some(location) = loc {
                    entries.push(TocEntry {
                        title,
                        location,
                        index: current_index,
                        children: sub_entries,
                    });
                }
            }
        }

        entries
    }

    #[inline]
    fn page_index(&mut self, offset: usize, index: usize, start_offset: usize) -> Option<usize> {
        self.ensure_pages(index, start_offset);
        self.cache.get(&index).map(|display_list| {
            if display_list.len() < 2 || display_list[1].first().map(|dc| offset < dc.offset()) == Some(true) {
                return 0;
            } else if display_list[display_list.len() - 1].first().map(|dc| offset >= dc.offset()) == Some(true) {
                return display_list.len() - 1;
            } else {
                for i in 1..display_list.len()-1 {
                    if display_list[i].first().map(|dc| offset >= dc.offset()) == Some(true) &&
                       display_list[i+1].first().map(|dc| offset < dc.offset()) == Some(true) {
                        return i;
                    }
                }
            }
            0
        })
    }

    fn resolve_link(&mut self, uri: &str) -> Option<usize> {
        let (name, fragment) = match uri.split_once('#') {
            Some((name, fragment)) => (name, Some(fragment)),
            None => (uri, None),
        };
        let (index, start_offset) = self.vertebra_coordinates_from_name(name)?;

        if let Some(fragment) = fragment {
            if !self.chapter_anchors.contains_key(&index) {
                let mut text = String::new();
                self.archive.by_name(name).ok()?.read_to_string(&mut text).ok()?;
                let root = XmlParser::new(&text).parse();
                self.content_start_anchors.insert(index, Self::content_start_ids(&root));
                let mut anchors = AnchorOffsets::default();
                Self::collect_anchors(root.root(), start_offset, &mut anchors);
                // These are source offsets and remain valid when the book reflows.
                self.chapter_anchors.insert(index, anchors);
            }
            self.chapter_anchors.get(&index)?.get(fragment).copied()
        } else {
            let page_index = self.page_index(start_offset, index, start_offset)?;
            self.cache.get(&index)?.get(page_index)?.first().map(DrawCommand::offset)
        }
    }

    // TOC comparisons need stable source positions, not future page layouts.
    fn source_location(&mut self, location: &Location) -> Option<usize> {
        match location {
            Location::Exact(offset) => Some(*offset),
            Location::Uri(uri) if uri.split_once('#').map_or(true, |(_, fragment)| fragment.is_empty()) => {
                let (index, start) = self.vertebra_coordinates_from_name(uri.split('#').next()?)?;
                // Preserve page-zero chapter ownership when pagination exists,
                // without forcing layout for a future TOC target.
                Some(self.cache.get(&index).and_then(|pages| pages.first())
                    .and_then(|page| page.first()).map(DrawCommand::offset).unwrap_or(start))
            },
            Location::Uri(uri) => self.resolve_link(uri),
            _ => None,
        }
    }

    fn page_end_offset(&mut self, offset: usize) -> Option<usize> {
        let (index, start) = self.vertebra_coordinates(offset)?;
        let page = self.page_index(offset, index, start)?;
        Some(self.cache[&index].get(page + 1).and_then(|p| p.first())
            .map(DrawCommand::offset).unwrap_or(start + self.spine[index].size))
    }

    fn collect_anchors(node: NodeRef, start_offset: usize, anchors: &mut AnchorOffsets) {
        if let Some(id) = node.attribute("id") {
            anchors.insert(id.to_string(), start_offset + node.offset());
        }
        for child in node.children() {
            Self::collect_anchors(child, start_offset, anchors);
        }
    }

    // Only follow the leading element chain: even an empty preceding element
    // may have CSS height/borders, so it must stop the proof. Never skip images,
    // rules, tables, or text in search of a convenient heading.
    fn content_start_ids(root: &XmlTree) -> BTreeSet<String> {
        let mut ids = BTreeSet::new();
        let mut node = root.root().find("body");
        while let Some(current) = node {
            if !matches!(current.tag_name(), Some("body" | "div" | "section" | "article" |
                "main" | "header" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" |
                "p" | "span" | "a" | "strong" | "em" | "b" | "i")) { break; }
            if let Some(id) = current.attribute("id") { ids.insert(id.to_string()); }
            node = current.children().find(|child| !matches!(child.data(), NodeData::Whitespace(_)));
        }
        ids
    }

    fn is_content_start_anchor(&mut self, index: usize, fragment: &str) -> bool {
        if !self.content_start_anchors.contains_key(&index) {
            // Bound this optional foreground work. Cache failures/large files too;
            // a later normal layout can replace this result. No layout or fonts.
            let mut ids = BTreeSet::new();
            if let Ok(mut file) = self.archive.by_name(&self.spine[index].path) {
                const MAX_SOURCE_BYTES: u64 = 256 * 1024;
                if file.size() <= MAX_SOURCE_BYTES {
                    let mut text = String::new();
                    if (&mut file).take(MAX_SOURCE_BYTES + 1).read_to_string(&mut text).is_ok()
                        && text.len() as u64 <= MAX_SOURCE_BYTES {
                        ids = Self::content_start_ids(&XmlParser::new(&text).parse());
                    }
                }
            }
            self.content_start_anchors.insert(index, ids);
        }
        self.content_start_anchors[&index].contains(fragment)
    }

    fn build_display_list(&mut self, index: usize, start_offset: usize) -> Vec<Page> {
        #[cfg(feature = "layout-profiling")]
        let _span = tracing::trace_span!("epub_spine_layout", path = self.spine[index].path.as_str()).entered();
        #[cfg(feature = "page-profiling")]
        let _profile = crate::tap_profile::stage("EPUB spine layout");
        let mut text = String::new();
        let mut spine_dir = PathBuf::default();

        {
            #[cfg(feature = "page-profiling")]
            let _source_profile = crate::tap_profile::stage("EPUB source read and decompress");
            let path = &self.spine[index].path;
            if let Some(parent) = Path::new(path).parent() {
                spine_dir = parent.to_path_buf();
            }

            if let Ok(mut zf) = self.archive.by_name(path) {
                zf.read_to_string(&mut text).ok();
            }
        }

        #[cfg(feature = "page-profiling")]
        let parse_profile = crate::tap_profile::stage("EPUB source parse and anchors");
        let mut root = XmlParser::new(&text).parse();
        self.content_start_anchors.insert(index, Self::content_start_ids(&root));
        // Reuse the parse already needed for layout for source anchor metadata.
        let mut anchors = AnchorOffsets::default();
        Self::collect_anchors(root.root(), start_offset, &mut anchors);
        self.chapter_anchors.insert(index, anchors);

        #[cfg(feature = "page-profiling")]
        drop(parse_profile);
        #[cfg(feature = "page-profiling")]
        let styles_profile = crate::tap_profile::stage("EPUB stylesheet reads and parsing");
        let mut stylesheet = StyleSheet::new();

        if let Ok(text) = fs::read_to_string(VIEWER_STYLESHEET) {
            let mut css = CssParser::new(&text).parse();
            stylesheet.append(&mut css, true);
        }

        if let Ok(text) = fs::read_to_string(USER_STYLESHEET) {
            let mut css = CssParser::new(&text).parse();
            stylesheet.append(&mut css, true);
        }

        if !self.ignore_document_css {
            let mut inner_css = StyleSheet::new();
            if let Some(head) = root.root().find("head") {
                for child in head.children() {
                    if child.tag_name() == Some("link") && child.attribute("rel") == Some("stylesheet") {
                        if let Some(href) = child.attribute("href") {
                            if let Some(name) = spine_dir.join(href).normalize().to_str() {
                                let mut text = String::new();
                                if let Ok(mut zf) = self.archive.by_name(name) {
                                    zf.read_to_string(&mut text).ok();
                                    let mut css = CssParser::new(&text).parse();
                                    inner_css.append(&mut css, false);
                                }
                            }
                        }
                    } else if child.tag_name() == Some("style") && child.attribute("type") == Some("text/css") {
                        let mut css = CssParser::new(&child.text()).parse();
                        inner_css.append(&mut css, false);
                    }
                }
            }

            stylesheet.append(&mut inner_css, true);
        }

        if let Some(text) = self.resolved_css() {
            let mut css = CssParser::new(&text).parse();
            stylesheet.append(&mut css, true);
        }

        #[cfg(feature = "page-profiling")]
        drop(styles_profile);
        #[cfg(feature = "page-profiling")]
        let wrap_profile = crate::tap_profile::stage("EPUB block preparation");
        root.wrap_lost_inlines_with(|node| is_block_for_layout(node, &stylesheet));
        #[cfg(feature = "page-profiling")]
        drop(wrap_profile);
        let mut display_list = Vec::new();

        if let Some(body) = root.root().find("body") {
            let mut rect = self.engine.rect();
            rect.shrink(&self.engine.margin);

            let language = self.language().or_else(|| {
                root.root().find("html")
                    .and_then(|html| html.attribute("xml:lang"))
                    .map(String::from)
            });

            let style = StyleData {
                language,
                font_size: self.engine.font_size,
                line_height: pt_to_px(self.engine.line_height * self.engine.font_size, self.engine.dpi).round() as i32,
                line_height_ratio: Some(self.engine.line_height),
                definite_height: Some(rect.height() as i32),
                text_align: self.engine.text_align,
                start_x: rect.min.x,
                end_x: rect.max.x,
                width: rect.max.x - rect.min.x,
                .. Default::default()
            };

            let loop_context = LoopContext::default();
            let mut draw_state = DrawState {
                position: rect.min,
                .. Default::default()
            };

            let root_data = RootData {
                start_offset,
                spine_dir,
                rect,
            };

            display_list.push(Vec::new());

            #[cfg(feature = "page-profiling")]
            let _profile = crate::tap_profile::stage("EPUB page layout engine");
            {
                #[cfg(feature = "layout-profiling")]
                let _span = tracing::trace_span!("html_engine_layout").entered();
                self.engine.build_display_list(body, &style, &loop_context, &stylesheet, &root_data, &mut self.archive, &mut draw_state, &mut display_list);
            }

            display_list.retain(|page| !page.is_empty());

            if display_list.is_empty() {
                display_list.push(vec![DrawCommand::Marker(start_offset + body.offset())]);
            }
        } else {
            display_list.push(vec![DrawCommand::Marker(start_offset)]);
        }

        display_list
    }

    fn chapter_turns_impl(&mut self, offset: usize, toc: &[TocEntry], max_extra_files: usize, perform_layout: bool) -> Option<usize> {
        if self.layout_cancelled() { return None; }
        let (current_chunk, _) = self.vertebra_coordinates(offset)?;
        let pages = self.cache.get(&current_chunk)?;
        let current = cached_page_index(pages, offset)?;
        // A heading anywhere on the visible page belongs to the current chapter,
        // matching chapter(). The next heading page is excluded from the count.
        let mut boundary = (self.spine.len(), 0);
        let mut has_chapter = false;
        let mut pending: Vec<&TocEntry> = toc.iter().collect();
        let mut entries = Vec::new();
        while let Some(entry) = pending.pop() {
            pending.extend(entry.children.iter());
            // Targets outside the spine (including external links and empty TOC
            // container entries) cannot delimit the reading sequence.
            let Location::Uri(uri) = &entry.location else { continue };
            let name = uri.split('#').next()?;
            if let Some((chunk, _)) = self.vertebra_coordinates_from_name(name) {
                entries.push((chunk, entry));
            }
        }
        entries.sort_by_key(|(chunk, _)| *chunk);
        let mut boundary_needs_layout = false;
        let mut invalid = Vec::new();
        for (_, entry) in entries {
            let Location::Uri(uri) = &entry.location else { continue };
            let (name, fragment) = uri.split_once('#')
                .map_or((uri.as_str(), None), |(name, fragment)| (name, Some(fragment)));
            let (chunk, _) = self.vertebra_coordinates_from_name(name)?;
            if chunk < current_chunk {
                has_chapter = true;
                continue;
            }
            if chunk > boundary.0 || (chunk == boundary.0 && boundary.1 == 0) { continue; }
            if invalid.iter().any(|&bad| bad < chunk &&
                (bad < boundary.0 || (bad == boundary.0 && boundary.1 != 0))) { return None; }
            let page = if let Some(fragment) = fragment.filter(|f| !f.is_empty()) {
                let cached = self.chapter_anchors.get(&chunk).and_then(|anchors| anchors.get(fragment))
                    .and_then(|anchor| self.cache.get(&chunk).and_then(|pages| cached_page_index(pages, *anchor)));
                if let Some(page) = cached { page }
                else if chunk > current_chunk && self.is_content_start_anchor(chunk, fragment) { 0 }
                else if chunk > current_chunk && self.resolve_link(uri).is_some() {
                    // The anchor exists, but only pagination can locate its screen.
                    // Plan that file together with the entire continuation gap.
                    usize::MAX
                } else {
                    invalid.push(chunk);
                    continue;
                }
            } else { 0 };
            if (chunk, page) <= (current_chunk, current) {
                has_chapter = true;
            } else if (chunk, page) < boundary {
                boundary = (chunk, page);
                boundary_needs_layout = page == usize::MAX;
            }
        }
        if !has_chapter || invalid.iter().any(|&chunk| {
            chunk < boundary.0 || (chunk == boundary.0 && boundary.1 != 0)
        }) { return None; }
        // Preflight every missing continuation AND boundary file. Repeated
        // redraws cannot gradually exceed the configured allowance.
        let end = boundary.0 + usize::from(boundary.1 > 0);
        let missing: Vec<usize> = (current_chunk + 1..end)
            .filter(|index| !self.cache.contains_key(index)).collect();
        if missing.len() > max_extra_files { return None; }
        if !perform_layout {
            return Some(missing.iter().map(|&index| self.spine[index].size).sum());
        }
        if !missing.is_empty() {
            self.engine.load_fonts();
            for index in missing {
                if self.layout_cancelled() { return None; }
                self.ensure_pages(index, self.offset(index));
                if self.layout_cancelled() { return None; }
            }
        }
        if boundary_needs_layout {
            // Resolve all anchors in the newly cached boundary file using exactly
            // the same page ownership convention as ordinary chapter navigation.
            return self.chapter_turns(offset, toc, 0);
        }
        let mut remaining = 0;
        for chunk in current_chunk..=boundary.0.min(self.spine.len() - 1) {
            let start = if chunk == current_chunk { current + 1 } else { 0 };
            let end = if chunk == boundary.0 { boundary.1 }
                      else { self.cache.get(&chunk)?.len() };
            remaining += end.saturating_sub(start);
        }
        Some(remaining)
    }

    pub fn categories(&self) -> BTreeSet<String> {
        let mut result = BTreeSet::new();

        if let Some(md) = self.info.root().find("metadata") {
            for child in md.children() {
                if child.tag_qualified_name() == Some("dc:subject") {
                    let text = child.text();
                    let subject = decode_entities(&text);
                    // Pipe separated list of BISAC categories
                    if subject.contains(" / ") {
                        for categ in subject.split('|') {
                            let start_index = if let Some(index) = categ.find(" - ") { index+3 } else { 0 };
                            result.insert(categ[start_index..].trim().replace(" / ", "."));
                        }
                    } else {
                        result.insert(subject.into_owned());
                    }
                }
            }
        }

        result
    }

    fn chapter_aux<'a>(&mut self, toc: &'a [TocEntry], offset: usize, next_offset: usize, path: &str, end_offset: &mut usize,
                       chap_before: &mut Option<&'a TocEntry>, offset_before: &mut usize, chap_after: &mut Option<&'a TocEntry>, offset_after: &mut usize) {
        for entry in toc {
            if let Location::Uri(ref uri) = entry.location {
                if uri.starts_with(path) {
                    if let Some(entry_offset) = self.source_location(&entry.location) {
                        if entry_offset < offset && (chap_before.is_none() || entry_offset > *offset_before) {
                            *chap_before = Some(entry);
                            *offset_before = entry_offset;
                        }
                        if entry_offset >= offset && entry_offset < next_offset && (chap_after.is_none() || entry_offset < *offset_after) {
                            *chap_after = Some(entry);
                            *offset_after = entry_offset;
                        }
                        if entry_offset >= next_offset && entry_offset < *end_offset {
                            *end_offset = entry_offset;
                        }
                    }
                }
            }
            self.chapter_aux(&entry.children, offset, next_offset, path, end_offset,
                             chap_before, offset_before, chap_after, offset_after);
        }
    }

    fn previous_chapter<'a>(&mut self, chap: Option<&TocEntry>, start_offset: usize, end_offset: usize, toc: &'a [TocEntry]) -> Option<&'a TocEntry> {
        for entry in toc.iter().rev() {
            let result = self.previous_chapter(chap, start_offset, end_offset, &entry.children);
            if result.is_some() {
                return result;
            }

            if let Some(chap) = chap {
                if entry.index < chap.index {
                    let entry_offset = self.source_location(&entry.location)?;
                    if entry_offset < start_offset || entry_offset >= end_offset {
                        return Some(entry)
                    }
                }
            } else {
                let entry_offset = self.source_location(&entry.location)?;
                if entry_offset < start_offset {
                    return Some(entry);
                }
            }
        }
        None
    }

    fn next_chapter<'a>(&mut self, chap: Option<&TocEntry>, start_offset: usize, end_offset: usize, toc: &'a [TocEntry]) -> Option<&'a TocEntry> {
        for entry in toc {
            if let Some(chap) = chap {
                if entry.index > chap.index {
                    let entry_offset = self.source_location(&entry.location)?;
                    if entry_offset < start_offset || entry_offset >= end_offset {
                        return Some(entry)
                    }
                }
            } else {
                let entry_offset = self.source_location(&entry.location)?;
                if entry_offset >= end_offset {
                    return Some(entry);
                }
            }

            let result = self.next_chapter(chap, start_offset, end_offset, &entry.children);
            if result.is_some() {
                return result;
            }
        }
        None
    }

    pub fn series(&self) -> Option<(String, String)> {
        self.info.root().find("metadata")
            .and_then(|md| {
                let mut title = None;
                let mut index = None;

                for child in md.children() {
                    if child.tag_name() == Some("meta") {
                        if child.attribute("name") == Some("calibre:series") {
                            title = child.attribute("content").map(|s| decode_entities(s).into_owned());
                        } else if child.attribute("name") == Some("calibre:series_index") {
                            index = child.attribute("content").map(|s| decode_entities(s).into_owned());
                        } else if child.attribute("property") == Some("belongs-to-collection") {
                            title = Some(decode_entities(&child.text()).into_owned());
                        } else if child.attribute("property") == Some("group-position") {
                            index = Some(decode_entities(&child.text()).into_owned());
                        }
                    }

                    if title.is_some() && index.is_some() {
                        break;
                    }
                }

                title.into_iter().zip(index).next()
            })
    }

    pub fn cover_image(&self) -> Option<&str> {
        self.info.root().find("metadata")
            .and_then(|md| md.children().find(|child| {
                child.tag_name() == Some("meta") &&
                child.attribute("name") == Some("cover")
            }))
            .and_then(|entry| entry.attribute("content"))
            .and_then(|cover_id| {
                self.info.root().find("manifest")
                    .and_then(|entry| entry.find_by_id(cover_id))
                    .and_then(|entry| entry.attribute("href"))
            })
            .or_else(|| {
                self.info.root().find("manifest")
                    .and_then(|mf| mf.children().find(|child| {
                        (child.attribute("href").map_or(false, |hr| hr.contains("cover") || hr.contains("Cover")) ||
                         child.id().map_or(false, |id| id.contains("cover"))) &&
                        child.attribute("media-type").map_or(false, |mt| mt.starts_with("image/"))
                    }))
                    .and_then(|entry| entry.attribute("href"))
            })
    }

    pub fn description(&self) -> Option<String> {
        self.metadata("dc:description")
    }

    pub fn publisher(&self) -> Option<String> {
        self.metadata("dc:publisher")
    }

    pub fn language(&self) -> Option<String> {
        self.metadata("dc:language")
    }

    pub fn year(&self) -> Option<String> {
        self.metadata("dc:date").map(|s| s.chars().take(4).collect())
    }
}

impl Document for EpubDocument {
    fn set_layout_cancel_token(&mut self, token: Option<Arc<AtomicBool>>) {
        self.engine.set_cancel_token(token.clone());
        self.cancel_token = token;
    }
    fn preview_pixmap(&mut self, width: f32, height: f32, samples: usize) -> Option<Pixmap> {
        let opener = PdfOpener::new()?;
        self.cover_image()
            .map(|path| self.parent.join(path)
                            .to_string_lossy().into_owned())
            .and_then(|path| {
                self.archive.fetch(&path).ok()
                    .and_then(|buf| opener.open_memory(&path, &buf))
                    .and_then(|mut doc| {
                        doc.dims(0).and_then(|dims| {
                            let scale = (width / dims.0).min(height / dims.1);
                            doc.pixmap(Location::Exact(0), scale, samples)
                        })
                    })
            })
            .or_else(|| {
                self.dims(0).and_then(|dims| {
                    let scale = (width / dims.0).min(height / dims.1);
                    self.pixmap(Location::Exact(0), scale, samples)
                })
            })
            .map(|(pixmap, _)| pixmap)
    }

    #[inline]
    fn dims(&self, _index: usize) -> Option<(f32, f32)> {
        Some((self.engine.dims.0 as f32, self.engine.dims.1 as f32))
    }

    fn pages_count(&self) -> usize {
        self.spine.iter().map(|c| c.size).sum()
    }

    fn toc_offset(&mut self, location: &Location) -> Option<usize> {
        match location {
            Location::Uri(uri) => {
                let (name, fragment) = uri.split_once('#').unwrap_or((uri, ""));
                if fragment.is_empty() {
                    // Always use the start of the file, even if the first
                    // rendered page is available and starts further in.
                    self.vertebra_coordinates_from_name(name).map(|(_, start)| start)
                } else {
                    // Fragment lookups use source anchors, without page layout.
                    self.resolve_link(uri)
                }
            }
            Location::Exact(offset) => Some(*offset),
            _ => None,
        }
    }

    fn toc(&mut self) -> Option<Vec<TocEntry>> {
        #[cfg(feature = "page-profiling")]
        let _profile = crate::tap_profile::stage("EPUB TOC parse and resolution");
        let name = self.info.root().find("spine").and_then(|spine| {
            spine.attribute("toc")
        }).and_then(|toc_id| {
            self.info.root().find("manifest")
                .and_then(|manifest| manifest.find_by_id(toc_id))
                .and_then(|entry| entry.attribute("href"))
        }).or_else(|| {
            self.info.root().find("manifest")
                .and_then(|manifest| manifest.children().find(|child| {
                    child.attribute("properties").iter()
                         .any(|props| props.split_whitespace().any(|prop| prop == "nav"))
                }))
                .and_then(|entry| entry.attribute("href"))
        }).map(|href| {
            self.parent.join(href).normalize()
                .to_string_lossy().into_owned()
        })?;

        let toc_dir = Path::new(&name).parent()
                           .unwrap_or_else(|| Path::new(""));

        let mut text = String::new();
        if let Ok(mut zf) = self.archive.by_name(&name) {
            zf.read_to_string(&mut text).ok()?;
        } else {
            return None;
        }

        let root = XmlParser::new(&text).parse();

        if name.ends_with(".ncx") {
            root.root().find("navMap").map(|map| {
                self.walk_toc_ncx(map, toc_dir, &mut 0)
            })
        } else {
            root.root().descendants()
                .find(|desc| desc.tag_name() == Some("nav") &&
                             desc.attribute("epub:type") == Some("toc"))
                .and_then(|map| map.find("ol")).map(|map| {
                self.walk_toc_nav(map, toc_dir, &mut 0)
            })
        }
    }

    fn chapter<'a>(&mut self, offset: usize, toc: &'a [TocEntry]) -> Option<(&'a TocEntry, f32, f32)> {
        #[cfg(feature = "page-profiling")]
        let _profile = crate::tap_profile::stage("EPUB chapter lookup");
        let next_offset = self.page_end_offset(offset).unwrap_or(usize::MAX);
        let (index, start_offset) = self.vertebra_coordinates(offset)?;
        let path = self.spine[index].path.clone();
        let mut end_offset = start_offset + self.spine[index].size;
        let mut chap_before = None;
        let mut chap_after = None;
        let mut offset_before = 0;
        let mut offset_after = usize::MAX;

        #[cfg(feature = "page-profiling")]
        let anchors = crate::tap_profile::stage("EPUB chapter anchor lookup");
        self.chapter_aux(toc, offset, next_offset, &path, &mut end_offset,
                         &mut chap_before, &mut offset_before,
                         &mut chap_after, &mut offset_after);
        #[cfg(feature = "page-profiling")]
        drop(anchors);

        if chap_after.is_none() && chap_before.is_none() {
            for i in (0..index).rev() {
                let chap = chapter_from_uri(&self.spine[i].path, toc);
                if chap.is_some() {
                    end_offset = if let Some(j) = (index+1..self.spine.len()).find(|&j| chapter_from_uri(&self.spine[j].path, toc).is_some()) {
                        self.offset(j)
                    } else {
                        self.size()
                    };
                    let chap_offset = self.offset(i);
                    let progress = (offset - chap_offset) as f32 / (end_offset - chap_offset) as f32;
                    let remain = (end_offset - offset) as f32 / BYTES_PER_PAGE as f32;
                    return chap.and_then(|c| Some((c, progress, remain)))
                }
            }
            None
        } else {
            match (chap_after, chap_before) {
                (Some(..), _) => {
                    let remain = (end_offset - offset_after) as f32 / BYTES_PER_PAGE as f32;
                    chap_after.and_then(|c| Some((c, 0.0, remain)))
                },
                (None, Some(..)) => {
                    let progress = (offset - offset_before) as f32 / (end_offset - offset_before) as f32;
                    let remain = (end_offset - offset) as f32 / BYTES_PER_PAGE as f32;
                    chap_before.and_then(|c| Some((c, progress, remain)))
                },
                _ => None,
            }
        }
    }

    fn rendered_position(&self, offset: usize) -> Option<(usize, usize)> {
        let (index, _) = self.vertebra_coordinates(offset)?;
        Some((index, cached_page_index(self.cache.get(&index)?, offset)?))
    }

    fn cached_page_index(&mut self, toc: &[TocEntry]) -> Option<PageIndex> {
        let key = self.disk_key()?;
        self.disk_cache.as_ref()?.read_counts(&key, self.spine.len(), toc)
    }

    fn chapter_turns(&mut self, offset: usize, toc: &[TocEntry], max_extra_files: usize) -> Option<usize> {
        self.chapter_turns_impl(offset, toc, max_extra_files, true)
    }

    fn pending_layout_bytes(&mut self, loc: Location, toc: &[TocEntry], max_extra_files: usize) -> usize {
        if let Location::LocalUri(offset, uri) = &loc {
            let Some((index, _)) = self.vertebra_coordinates(*offset) else { return 0 };
            let path = &self.spine[index].path;
            let uri = if uri.starts_with('#') { format!("{path}{uri}") }
                else { Path::new(path).parent().unwrap_or_else(|| Path::new(""))
                    .join(uri).normalize().to_string_lossy().into_owned() };
            return self.pending_layout_bytes(Location::Uri(uri), toc, max_extra_files);
        }
        let coordinates = match loc {
            Location::Exact(offset) | Location::Next(offset) | Location::Previous(offset) => {
                self.vertebra_coordinates(offset)
            },
            Location::Uri(ref uri) => self.vertebra_coordinates_from_name(uri.split('#').next().unwrap_or("")),
            Location::LocalUri(offset, _) => self.vertebra_coordinates(offset),
        };
        let Some((mut index, start)) = coordinates else { return 0 };
        if !self.cache.contains_key(&index) && !self.load_cached_spine(index) { return self.spine[index].size; }
        let offset = match loc {
            Location::Exact(offset) => offset,
            Location::Next(offset) | Location::Previous(offset) => {
                let pages = &self.cache[&index];
                let page = cached_page_index(pages, offset).unwrap_or(0);
                let next = matches!(loc, Location::Next(_));
                if next && page + 1 < pages.len() { pages[page + 1][0].offset() }
                else if !next && page > 0 { pages[page - 1][0].offset() }
                else {
                    if next { index += 1; }
                    else if index > 0 { index -= 1; }
                    else { return 0; }
                    if index >= self.spine.len() { return 0; }
                    if !self.cache.contains_key(&index) && !self.load_cached_spine(index) { return self.spine[index].size; }
                    let pages = &self.cache[&index];
                    if next { pages[0][0].offset() } else { pages.last().unwrap()[0].offset() }
                }
            },
            Location::Uri(ref uri) => self.resolve_link(uri).unwrap_or(start),
            Location::LocalUri(_, _) => start,
        };
        self.chapter_turns_impl(offset, toc, max_extra_files, false).unwrap_or(0)
    }

    fn chapter_relative<'a>(&mut self, offset: usize, dir: CycleDir, toc: &'a [TocEntry]) -> Option<&'a TocEntry> {
        let next_offset = self.page_end_offset(offset).unwrap_or(usize::MAX);
        let chap = self.chapter(offset, toc).map(|(c, _, _)| c);

        match dir {
            CycleDir::Previous => self.previous_chapter(chap, offset, next_offset, toc),
            CycleDir::Next => self.next_chapter(chap, offset, next_offset, toc),
        }
    }

    fn resolve_location(&mut self, loc: Location) -> Option<usize> {
        self.engine.load_fonts();

        match loc {
            Location::Exact(offset) => {
                let (index, start_offset) = self.vertebra_coordinates(offset)?;
                let page_index = self.page_index(offset, index, start_offset)?;
                self.cache.get(&index)
                    .and_then(|display_list| display_list[page_index].first())
                    .map(DrawCommand::offset)
            },
            Location::Previous(offset) => {
                let (index, start_offset) = self.vertebra_coordinates(offset)?;
                let page_index = self.page_index(offset, index, start_offset)?;
                if page_index > 0 {
                    self.cache.get(&index)
                        .and_then(|display_list| display_list[page_index-1].first().map(DrawCommand::offset))
                } else {
                    if index == 0 {
                        return None;
                    }
                    let (index, start_offset) = (index - 1, start_offset - self.spine[index-1].size);
                    self.ensure_pages(index, start_offset);
                    self.cache.get(&index)
                        .and_then(|display_list| display_list.last().and_then(|page| page.first()).map(DrawCommand::offset))
                }
            },
            Location::Next(offset) => {
                let (index, start_offset) = self.vertebra_coordinates(offset)?;
                let page_index = self.page_index(offset, index, start_offset)?;
                if page_index < self.cache.get(&index).map(|pages| pages.len())? - 1 {
                    self.cache.get(&index).and_then(|display_list| display_list[page_index+1].first().map(DrawCommand::offset))
                } else {
                    if index == self.spine.len() - 1 {
                        return None;
                    }
                    let (index, start_offset) = (index + 1, start_offset + self.spine[index].size);
                    self.ensure_pages(index, start_offset);
                    self.cache.get(&index)
                        .and_then(|display_list| display_list.first().and_then(|page| page.first()).map(|dc| dc.offset()))
                }
            },
            Location::LocalUri(offset, ref uri) => {
                let normalized_uri: String = {
                    let (index, _) = self.vertebra_coordinates(offset)?;
                    let path = &self.spine[index].path;
                    if uri.starts_with('#') {
                        format!("{}{}", path, uri)
                    } else {
                        let parent = Path::new(path).parent()
                                          .unwrap_or_else(|| Path::new(""));
                        parent.join(uri).normalize()
                              .to_string_lossy().into_owned()
                    }
                };
                self.resolve_link(&normalized_uri)
            },
            Location::Uri(ref uri) => self.resolve_link(uri),
        }
    }

    fn prefetch_neighbor(&mut self, loc: Location) -> Option<usize> {
        let (offset, next) = match loc {
            Location::Next(offset) => (offset, true),
            Location::Previous(offset) => (offset, false),
            _ => return None,
        };
        let (index, _) = self.vertebra_coordinates(offset)?;
        let pages = self.cache.get(&index)?;
        let page = cached_page_index(pages, offset)?;
        let target = if next && page + 1 == pages.len() {
            index + 1
        } else if !next && page == 0 {
            index.checked_sub(1)?
        } else {
            index
        };
        // A missing spine can take seconds to paginate. The foreground path
        // will load it when needed; prefetch must not hold the shared mutex.
        self.cache.get(&target)?;
        self.resolve_location(loc)
    }

    fn has_neighbor(&mut self, loc: Location) -> bool {
        #[cfg(feature = "legacy-prefetch")]
        { self.resolve_location(loc).is_some() }
        #[cfg(not(feature = "legacy-prefetch"))]
        {
            let (offset, next) = match loc {
                Location::Next(offset) => (offset, true),
                Location::Previous(offset) => (offset, false),
                _ => return self.resolve_location(loc).is_some(),
            };
            let Some((index, _)) = self.vertebra_coordinates(offset) else { return false };
            let Some(pages) = self.cache.get(&index) else { return false };
            let Some(page) = cached_page_index(pages, offset) else { return false };
            if next { page + 1 < pages.len() || index + 1 < self.spine.len() }
            else { page > 0 || index > 0 }
        }
    }

    fn words(&mut self, loc: Location) -> Option<(Vec<BoundedText>, usize)> {
        if self.spine.is_empty() {
            return None;
        }

        let offset = self.resolve_location(loc)?;
        let (index, start_offset) = self.vertebra_coordinates(offset)?;
        let page_index = self.page_index(offset, index, start_offset)?;

        self.cache.get(&index).map(|display_list| {
            (display_list[page_index].iter().filter_map(|dc| {
                match dc {
                    DrawCommand::Text(TextCommand { text, rect, offset, .. }) => {
                        Some(BoundedText {
                            text: text.clone(),
                            rect: (*rect).into(),
                            location: TextLocation::Dynamic(*offset),
                        })
                    },
                    _ => None,
                }
            }).collect(), offset)
        })
    }

    fn lines(&mut self, _loc: Location) -> Option<(Vec<BoundedText>, usize)> {
        None
    }

    fn links(&mut self, loc: Location) -> Option<(Vec<BoundedText>, usize)> {
        if self.spine.is_empty() {
            return None;
        }

        let offset = self.resolve_location(loc)?;
        let (index, start_offset) = self.vertebra_coordinates(offset)?;
        let page_index = self.page_index(offset, index, start_offset)?;

        self.cache.get(&index).map(|display_list| {
            (display_list[page_index].iter().filter_map(|dc| {
                match dc {
                    DrawCommand::Text(TextCommand { uri, rect, offset, .. }) |
                    DrawCommand::Image(ImageCommand { uri, rect, offset, .. }) if uri.is_some() => {
                        Some(BoundedText {
                            text: uri.clone().unwrap(),
                            rect: (*rect).into(),
                            location: TextLocation::Dynamic(*offset),
                        })
                    },
                    _ => None,
                }
            }).collect(), offset)
        })
    }

    fn images(&mut self, loc: Location) -> Option<(Vec<Boundary>, usize)> {
        if self.spine.is_empty() {
            return None;
        }

        let offset = self.resolve_location(loc)?;
        let (index, start_offset) = self.vertebra_coordinates(offset)?;
        let page_index = self.page_index(offset, index, start_offset)?;

        self.cache.get(&index).map(|display_list| {
            (display_list[page_index].iter().filter_map(|dc| {
                match dc {
                    DrawCommand::Image(ImageCommand { rect, .. }) => Some((*rect).into()),
                    _ => None,
                }
            }).collect(), offset)
        })
    }

    fn pixmap(&mut self, loc: Location, scale: f32, samples: usize) -> Option<(Pixmap, usize)> {
        if self.spine.is_empty() {
            return None;
        }

        let offset = self.resolve_location(loc)?;
        let (index, start_offset) = self.vertebra_coordinates(offset)?;

        let page_index = self.page_index(offset, index, start_offset)?;
        let page = self.cache.get(&index)?.get(page_index)?.clone();

        #[cfg(feature = "page-profiling")]
        let _profile = crate::tap_profile::stage("EPUB page rasterization");
        let pixmap = self.engine.render_page(&page, scale, samples, &mut self.archive)?;

        Some((pixmap, offset))
    }

    fn set_layout_cache_root(&mut self, root: &Path) {
        self.disk_cache = DiskCache::new(root, &self.book_path).ok();
        self.layout_key = None;
    }

    fn record_layout_use(&mut self, opening: bool) {
        if let Some(key) = self.disk_key() {
            if let Some(disk) = &self.disk_cache {
                disk.record_use(&key, opening);
            }
        }
    }

    fn flush_layout_cache(&mut self) {
        for job in self.pending_writes.drain(..) {
            cache::queue_write(job, self.cancel_token.is_some());
        }
    }

    fn layout(&mut self, width: u32, height: u32, font_size: f32, dpi: u16) {
        self.engine.layout(width, height, font_size, dpi);
        self.clear_page_cache();
    }

    fn set_text_align(&mut self, text_align: TextAlign) {
        self.engine.set_text_align(text_align);
        self.clear_page_cache();
    }

    fn set_font_weight(&mut self, weight: f32) {
        self.engine.set_font_weight(weight);
    }

    fn set_font_family(&mut self, family_name: &str, search_path: &str) {
        if family_name == crate::settings::DEFAULT_FONT_FAMILY {
            // Opening the same layout in the reader, worker or search leaves
            // the built-in serif implicit. Use the identical fonts and key.
            self.engine.reset_font_family();
            self.font_family = None;
        } else {
            self.engine.set_font_family(family_name, search_path);
            self.font_family = Some((family_name.to_string(), search_path.to_string()));
        }
        self.clear_page_cache();
    }

    fn set_margin_width(&mut self, width: i32, with_progress_bar: bool) {
        self.engine.set_margin_width(width, with_progress_bar);
        self.clear_page_cache();
    }

    fn set_line_height(&mut self, line_height: f32) {
        self.engine.set_line_height(line_height);
        self.clear_page_cache();
    }

    fn set_hyphen_penalty(&mut self, hyphen_penalty: i32) {
        self.engine.set_hyphen_penalty(hyphen_penalty);
        self.clear_page_cache();
    }

    fn set_stretch_tolerance(&mut self, stretch_tolerance: f32) {
        self.engine.set_stretch_tolerance(stretch_tolerance);
        self.clear_page_cache();
    }

    fn set_ignore_document_css(&mut self, ignore: bool) {
        self.ignore_document_css = ignore;
        self.clear_page_cache();
    }

    fn set_extra_css(&mut self, text: &str) {
        let text = text.trim();
        self.extra_css = if !text.is_empty() {
            Some(text.to_string())
        } else {
            None
        };
        self.clear_page_cache();
    }

    /**
    return selector of block level element containing offset;
           selector of span level element with class attribute, if any;
           text of block containing given offset;
           snippet of raw html around given offset.
           e.g., given <p class="indent">hello, <span class="bold">world</span></p>
           and offset points at "world"
           return ("p.indent", "span.bold", "hello, world",  "llo, <span class=\"bold\">world</span></p>")
    */
    fn get_node_data_at(&mut self, offset: usize, chunk_size: usize) -> Option<(String, String, String, String)> {
        let (index, start_offset) = self.vertebra_coordinates(offset)?;
        let mut text = String::new();
        {
            let path = &self.spine[index].path;
            if let Ok(mut zf) = self.archive.by_name(path) {
                zf.read_to_string(&mut text).ok();
            }
        }
        if text.is_empty() {
            return None;
        }
        let root = XmlParser::new(&text).parse();
        let target = offset - start_offset;

        // find text node containing target
        let node = root.root().descendants()
                       .find(|n| !n.has_children() && n.offset() + n.text().len() > target)?;
        // find parent div or block-level element
        let div = node.ancestors().find(|n| n.is_block())?;
        // find parent wrapper with class attribute, if any
        let span = node.ancestors()
                       .take_while(|n| n.offset() > div.offset())
                       .find(|n| n.attribute("class").is_some());

        let div_tag = div.tag_name()?;
        let re = Regex::new(r" +").unwrap();
        let div_selector = if let Some(ref cls) = div.attribute("class") {
            // change "class1 class2 class3" to "class1.class2.class3"
            let cls = re.replace_all(cls.trim(), ".");
            format!("{}.{}", div_tag, cls)
        } else {
            div_tag.to_string()
        };

        let span_selector = if let Some(span) = span {
            let cls = span.attribute("class").unwrap();
            let cls = re.replace_all(cls.trim(), ".");
            let tag = span.tag_name().unwrap_or("");
            format!("{}.{}", tag, cls)
        } else {
            "".to_string()
        };

        if chunk_size > 0 {
            let offset = div.offset();
            let a = if offset > chunk_size / 2 { offset - chunk_size / 2 } else { 0 };
            let b = (offset + chunk_size).min(text.len());
            let html = safe_slice(&text, a, b).trim();
            Some((div_selector, span_selector, div.text(), html.to_string()))
        } else {
            Some((div_selector, span_selector, "".to_string(), "".to_string()))
        }
    }

    fn title(&self) -> Option<String> {
        self.metadata("dc:title")
    }

    fn author(&self) -> Option<String> {
        // TODO: Consider the opf:file-as attribute?
        self.metadata("dc:creator")
    }

    fn metadata(&self, key: &str) -> Option<String> {
        self.info.root().find("metadata")
            .and_then(|md| md.children().find(|child| child.tag_qualified_name() == Some(key)))
            .map(|child| decode_entities(&child.text()).into_owned())
    }

    fn is_reflowable(&self) -> bool {
        true
    }

    fn has_synthetic_page_numbers(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod persistent_cache_tests {
    use super::*;
    use crate::helpers::Fingerprint;
    use crate::library::Library;
    use crate::settings::LibraryMode;
    use std::io::Write;
    use std::time::{Duration, UNIX_EPOCH};

    fn save_pending(doc: &mut EpubDocument) {
        for job in doc.pending_writes.drain(..) {
            job.write().unwrap();
        }
    }

    #[test]
    fn cached_spine_survives_reopen_and_invalidates_on_changes_and_delete() {
        let root = std::env::temp_dir().join(format!("plato-layout-cache-{}-{}",
            std::process::id(), std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir_all(&root).unwrap();
        let book = root.join("book.epub");
        fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/../../contrib/unicode_test.epub"), &book).unwrap();

        let mut first = EpubDocument::new(&book).unwrap();
        first.engine.load_test_fonts();
        first.set_layout_cache_root(&root);
        first.layout(600, 800, 11.0, 300);
        let location = first.resolve_location(Location::Exact(0)).unwrap();
        let original = first.pixmap(Location::Exact(location), 1.0, 1).unwrap().0.data;
        first.flush_layout_cache();
        let directory = first.disk_cache.as_ref().unwrap().directory.clone();
        let epoch = UNIX_EPOCH + Duration::from_secs(315_532_800);
        let fingerprint = book.metadata().unwrap().fingerprint(epoch).unwrap();
        assert_eq!(directory.file_name().unwrap().to_str().unwrap(), fingerprint.to_string());
        let mut cached_file = None;
        for _ in 0..200 {
            cached_file = fs::read_dir(&directory).ok().and_then(|entries| entries
                .filter_map(Result::ok).map(|entry| entry.path())
                .find(|path| path.extension().and_then(|e| e.to_str()) == Some("zst")));
            if cached_file.is_some() { break; }
            std::thread::sleep(Duration::from_millis(10));
        }
        let cached_file = cached_file.unwrap();
        drop(first);

        // Simulate a cache written by the previous path-hash scheme.
        for entry in fs::read_dir(&directory).unwrap().filter_map(Result::ok) {
            if entry.file_name().to_string_lossy().starts_with(".path-") {
                fs::remove_file(entry.path()).unwrap();
            }
        }
        let legacy = cache::legacy_book_cache_dir(&root, &book);
        fs::rename(&directory, &legacy).unwrap();

        let mut reopened = EpubDocument::new(&book).unwrap();
        reopened.engine.load_test_fonts();
        reopened.set_layout_cache_root(&root);
        assert!(directory.exists());
        assert!(!legacy.exists());
        reopened.layout(600, 800, 11.0, 300);
        assert_eq!(reopened.pending_layout_bytes(Location::Exact(0), &[], 0), 0);
        assert!(reopened.cache.contains_key(&0));
        assert_eq!(reopened.pixmap(Location::Exact(location), 1.0, 1).unwrap().0.data, original);

        fs::write(&cached_file, b"broken").unwrap();
        reopened.layout(600, 800, 11.0, 300);
        assert!(reopened.pending_layout_bytes(Location::Exact(0), &[], 0) > 0);
        assert!(!cached_file.exists());
        reopened.resolve_location(Location::Exact(0)).unwrap();
        save_pending(&mut reopened);

        reopened.layout(600, 800, 12.0, 300);
        assert!(reopened.pending_layout_bytes(Location::Exact(0), &[], 0) > 0);
        reopened.layout(600, 800, 11.0, 300);
        assert_eq!(reopened.pending_layout_bytes(Location::Exact(0), &[], 0), 0);
        drop(reopened);

        let file = File::open(&book).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000)).unwrap();
        let mut modified = EpubDocument::new(&book).unwrap();
        modified.engine.load_test_fonts();
        modified.set_layout_cache_root(&root);
        modified.layout(600, 800, 11.0, 300);
        assert!(modified.pending_layout_bytes(Location::Exact(0), &[], 0) > 0);
        modified.resolve_location(Location::Exact(0)).unwrap();
        save_pending(&mut modified);
        drop(modified);

        let mut file = fs::OpenOptions::new().append(true).open(&book).unwrap();
        file.write_all(b"x").unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000)).unwrap();
        drop(file);
        let mut resized = EpubDocument::new(&book).unwrap();
        resized.engine.load_test_fonts();
        resized.set_layout_cache_root(&root);
        resized.layout(600, 800, 11.0, 300);
        assert!(resized.pending_layout_bytes(Location::Exact(0), &[], 0) > 0);
        drop(resized);

        let mut library = Library::new(&root, LibraryMode::Filesystem).unwrap();
        library.remove("book.epub").unwrap();
        assert!(!book.exists());
        assert!(!directory.exists());
        assert_eq!(fs::read_dir(root.join(".layout-cache")).unwrap().count(), 0);
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod chapter_turn_tests {
    use super::*;

    #[test]
    fn cancelled_layout_does_not_cache_partial_pages() {
        let mut doc = source_document("<html><body><p>Some text.</p></body></html>");
        doc.cache.clear();
        doc.chapter_anchors.clear();
        doc.content_start_anchors.clear();
        let cancel = Arc::new(AtomicBool::new(true));
        doc.set_layout_cancel_token(Some(cancel.clone()));
        assert_eq!(doc.resolve_location(Location::Exact(0)), None);
        assert!(doc.cache.is_empty());
        assert!(doc.pending_writes.is_empty());

        cancel.store(false, Ordering::Relaxed);
        assert!(doc.resolve_location(Location::Exact(0)).is_some());
        assert!(doc.cache.contains_key(&0));
    }

    fn document() -> EpubDocument {
        let mut doc = EpubDocument::new(concat!(env!("CARGO_MANIFEST_DIR"),
            "/../../contrib/unicode_test.epub")).unwrap();
        doc.spine = (0..3).map(|i| Chunk { path: format!("{i}.xhtml"), size: 100 }).collect();
        doc.cache.clear();
        doc.chapter_anchors.clear();
        doc.cache.insert(0, vec![vec![DrawCommand::Marker(10)],
            vec![DrawCommand::Marker(30)], vec![DrawCommand::Marker(60)]].into());
        doc
    }

    fn toc(uris: &[&str]) -> Vec<TocEntry> {
        uris.iter().enumerate().map(|(index, uri)| TocEntry {
            title: uri.to_string(), location: Location::Uri(uri.to_string()),
            index, children: Vec::new(),
        }).collect()
    }

    #[test]
    fn cached_chapter_counts_down_to_zero_without_loading_next_file() {
        let mut doc = document();
        let toc = toc(&["0.xhtml", "1.xhtml", "2.xhtml#uncached"]);
        assert_eq!(doc.chapter_turns(10, &toc, 0), Some(2));
        assert_eq!(doc.chapter_turns(30, &toc, 0), Some(1));
        assert_eq!(doc.chapter_turns(60, &toc, 0), Some(0));
        assert_eq!(doc.cache.len(), 1);
    }

    #[cfg(not(feature = "legacy-prefetch"))]
    #[test]
    fn neighbor_controls_and_prefetch_do_not_paginate_missing_spines() {
        let mut doc = document();
        assert!(doc.has_neighbor(Location::Next(60)));
        assert!(!doc.has_neighbor(Location::Previous(10)));
        assert_eq!(doc.prefetch_neighbor(Location::Next(10)), Some(30));
        assert_eq!(doc.prefetch_neighbor(Location::Next(60)), None);
        assert_eq!(doc.cache.len(), 1);

        doc.cache.insert(1, vec![vec![DrawCommand::Marker(110)]].into());
        assert_eq!(doc.prefetch_neighbor(Location::Next(60)), Some(110));
        assert_eq!(doc.prefetch_neighbor(Location::Previous(110)), Some(60));
        assert_eq!(doc.cache.len(), 2);
    }

    #[test]
    fn anchor_on_visible_page_starts_that_chapter() {
        let mut doc = document();
        doc.chapter_anchors.insert(0, [("heading".into(), 45)].into_iter().collect());
        let toc = toc(&["0.xhtml", "0.xhtml#heading", "1.xhtml"]);
        assert_eq!(doc.chapter_turns(10, &toc, 0), Some(0));
        assert_eq!(doc.chapter_turns(30, &toc, 0), Some(1));
    }

    #[test]
    fn missing_layout_or_anchor_stays_blank() {
        let mut doc = document();
        assert_eq!(doc.chapter_turns(10, &toc(&["0.xhtml", "1.xhtml#heading"]), 0), None);
        assert_eq!(doc.chapter_turns(10, &toc(&["0.xhtml", "2.xhtml"]), 0), None);
        assert_eq!(doc.chapter_turns(10, &[], 0), None);
        doc.cache.clear();
        assert_eq!(doc.chapter_turns(10, &toc(&["0.xhtml", "1.xhtml"]), 0), None);
    }

    #[test]
    fn cached_continuation_files_and_final_chapter() {
        let mut doc = document();
        doc.cache.insert(1, vec![vec![DrawCommand::Marker(110)], vec![DrawCommand::Marker(150)]].into());
        assert_eq!(doc.chapter_turns(10, &toc(&["0.xhtml", "2.xhtml"]), 0), Some(4));
        doc.cache.insert(2, vec![vec![DrawCommand::Marker(210)]].into());
        assert_eq!(doc.chapter_turns(150, &toc(&["0.xhtml"]), 0), Some(1));
        assert_eq!(doc.chapter_turns(210, &toc(&["0.xhtml"]), 0), Some(0));
        doc.chapter_anchors.insert(1, [("heading".into(), 160)].into_iter().collect());
        assert_eq!(doc.chapter_turns(10, &toc(&["0.xhtml", "1.xhtml#heading"]), 0), Some(3));
    }
    #[test]
    fn content_start_proof_does_not_skip_preceding_elements_or_text() {
        let ids = |body: &str| EpubDocument::content_start_ids(
            &XmlParser::new(&format!("<html><body>{body}</body></html>")).parse());
        assert!(ids("  <!-- comment --> <div><h1 id='start'>Title</h1></div>").contains("start"));
        for prefix in ["Preface", "<img src='cover.jpg'/>", "<hr/>", "<div/>", "<p>Earlier</p>", "<br/>"] {
            assert!(!ids(&format!("{prefix}<h1 id='later'>Title</h1>")).contains("later"));
        }
        assert!(!ids("<h1>Title <span id='later'>continued</span></h1>").contains("later"));
    }

    #[test]
    fn source_probe_reads_real_epub_without_pagination_and_survives_reflow() {
        let mut doc = EpubDocument::new(concat!(env!("CARGO_MANIFEST_DIR"),
            "/../../contrib/unicode_test.epub")).unwrap();
        let index = doc.spine.iter().position(|chunk| chunk.path == "OEBPS/text/ch001.xhtml").unwrap();
        assert!(doc.is_content_start_anchor(index, "unicode-test"));
        assert!(!doc.is_content_start_anchor(index, "missing"));
        assert!(doc.cache.is_empty());
        doc.layout(600, 800, 14.0, 167);
        assert!(doc.content_start_anchors[&index].contains("unicode-test"));
    }

    #[test]
    fn start_anchor_counts_without_loading_next_layout() {
        let mut doc = document();
        doc.content_start_anchors.insert(1, ["start".to_string()].into_iter().collect());
        assert_eq!(doc.chapter_turns(10, &toc(&["0.xhtml", "1.xhtml#start"]), 0), Some(2));
        assert_eq!(doc.cache.len(), 1);
        // Actual pagination, if available, takes precedence over the shortcut.
        doc.cache.insert(1, vec![vec![DrawCommand::Marker(110)], vec![DrawCommand::Marker(150)]].into());
        doc.chapter_anchors.insert(1, [("start".into(), 160)].into_iter().collect());
        assert_eq!(doc.chapter_turns(10, &toc(&["0.xhtml", "1.xhtml#start"]), 0), Some(3));
    }

    #[test]
    fn unrelated_bad_targets_do_not_hide_a_known_boundary() {
        let mut doc = document();
        assert_eq!(doc.chapter_turns(10, &toc(&["outside.xhtml#bad", "0.xhtml", "1.xhtml", "2.xhtml#bad"]), 0), Some(2));
        // Same-file unknown targets do not invalidate a known page-zero boundary.
        assert_eq!(doc.chapter_turns(10, &toc(&["0.xhtml", "1.xhtml#bad", "1.xhtml"]), 0), Some(2));
        // An ambiguous target inside the relevant file must still stay blank.
        assert_eq!(doc.chapter_turns(10, &toc(&["0.xhtml", "0.xhtml#bad", "1.xhtml"]), 0), None);
        assert_eq!(doc.cache.len(), 1);
    }

    #[test]
    fn ambiguous_boundary_does_not_probe_unrelated_later_files() {
        let mut doc = document();
        assert_eq!(doc.chapter_turns(10, &toc(&["0.xhtml", "1.xhtml#bad", "2.xhtml#bad"]), 0), None);
        assert!(doc.content_start_anchors.contains_key(&1));
        assert!(!doc.content_start_anchors.contains_key(&2));
        assert_eq!(doc.cache.len(), 1);
    }

    fn continuation_document() -> EpubDocument {
        source_document("<html><body><p>Continuation text.</p></body></html>")
    }

    fn source_document(markup: &str) -> EpubDocument {
        use std::io::Write;
        use zip::write::SimpleFileOptions;
        static NEXT_ID: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!("plato-chapter-budget-{}-{}.zip",
            std::process::id(), NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        let file = fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path).unwrap();
        let mut archive = zip::ZipWriter::new(file);
        for index in 0..3 {
            archive.start_file(format!("{index}.xhtml"), SimpleFileOptions::default()).unwrap();
            archive.write_all(markup.as_bytes()).unwrap();
        }
        let file = archive.finish().unwrap();
        let mut doc = document();
        doc.archive = ZipArchive::new(file).unwrap();
        fs::remove_file(path).unwrap();
        doc.engine.load_test_fonts();
        doc
    }

    #[test]
    fn toc_offsets_are_stable_and_only_parse_referenced_anchors() {
        let markup = r#"<html><body><p>Intro</p><h2 id="part">Title</h2></body></html>"#;
        let mut doc = source_document(markup);
        let loc = |s: &str| Location::Uri(s.into());
        assert_eq!(doc.toc_offset(&loc("0.xhtml")), Some(0));
        assert_eq!(doc.toc_offset(&loc("1.xhtml#")), Some(100));
        assert_eq!(doc.toc_offset(&loc("2.xhtml")), Some(200));
        assert!(doc.chapter_anchors.is_empty());
        assert_eq!(doc.toc_offset(&loc("1.xhtml#part")), Some(100 + markup.find("<h2").unwrap()));
        assert_eq!(doc.toc_offset(&loc("1.xhtml#unknown")), None);
        assert_eq!(doc.toc_offset(&loc("absent.xhtml")), None);
        assert_eq!(doc.chapter_anchors.len(), 1);
        assert_eq!(doc.cache.len(), 1);
        assert!(doc.pending_writes.is_empty());
        doc.clear_page_cache();
        assert_eq!(doc.toc_offset(&loc("0.xhtml")), Some(0));
        assert!(doc.cache.is_empty());
    }

    #[test]
    fn one_extra_file_is_laid_out_and_reused() {
        let mut doc = continuation_document();
        let toc = toc(&["0.xhtml", "2.xhtml"]);
        assert_eq!(doc.chapter_turns(10, &toc, 0), None);
        assert_eq!(doc.cache.len(), 1);
        assert_eq!(doc.chapter_turns(10, &toc, 1), Some(3));
        assert_eq!(doc.cache.len(), 2);
        assert!(!doc.cache.contains_key(&2));
        // Cached continuations are free, even with the feature disabled afterward.
        assert_eq!(doc.chapter_turns(10, &toc, 0), Some(3));
    }

    #[test]
    fn budget_is_all_or_nothing_and_resets_after_reflow() {
        let mut doc = continuation_document();
        let toc = toc(&["0.xhtml"]);
        for _ in 0..3 {
            assert_eq!(doc.chapter_turns(10, &toc, 1), None);
            assert_eq!(doc.cache.len(), 1);
        }
        assert_eq!(doc.chapter_turns(10, &toc, 2), Some(4));
        assert_eq!(doc.cache.len(), 3);
        doc.layout(600, 800, 18.0, 167);
        doc.engine.load_test_fonts();
        let pages = doc.build_display_list(0, 0);
        let offset = pages[0][0].offset();
        doc.cache.insert(0, pages.into());
        assert_eq!(doc.chapter_turns(offset, &toc, 1), None);
        assert_eq!(doc.cache.len(), 1);
        assert_eq!(doc.chapter_turns(offset, &toc, 2), Some(2));
    }

    #[test]
    fn ambiguous_end_anchor_does_not_spend_continuation_budget() {
        let mut doc = continuation_document();
        assert_eq!(doc.chapter_turns(10, &toc(&["0.xhtml", "2.xhtml#unknown"]), 5), None);
        assert_eq!(doc.cache.len(), 1);
    }

    #[test]
    fn non_start_boundary_uses_budget_and_counts_only_pages_before_heading() {
        let mut doc = source_document("<html><body><p>Before</p><p id='middle' style='page-break-before:always'>Boundary</p></body></html>");
        let toc = toc(&["0.xhtml", "1.xhtml#middle"]);
        let bytes = doc.spine[1].size;
        assert_eq!(doc.pending_layout_bytes(Location::Exact(10), &toc, 0), 0);
        assert_eq!(doc.pending_layout_bytes(Location::Exact(10), &toc, 1), bytes);
        assert_eq!(doc.cache.len(), 1);
        assert_eq!(doc.chapter_turns(10, &toc, 0), None);
        assert_eq!(doc.chapter_turns(10, &toc, 1), Some(3));
        assert_eq!(doc.cache[&1].len(), 2);
        assert!(!doc.cache.contains_key(&2));
        assert_eq!(doc.pending_layout_bytes(Location::Exact(10), &toc, 1), 0);
        assert_eq!(doc.chapter_turns(10, &toc, 0), Some(3));
    }

    #[test]
    fn continuation_and_boundary_share_one_atomic_budget() {
        let mut doc = source_document("<html><body><p>Before</p><p id='middle' style='page-break-before:always'>Boundary</p></body></html>");
        let toc = toc(&["0.xhtml", "2.xhtml#middle"]);
        for _ in 0..3 {
            assert_eq!(doc.pending_layout_bytes(Location::Exact(10), &toc, 1), 0);
            assert_eq!(doc.chapter_turns(10, &toc, 1), None);
            assert_eq!(doc.cache.len(), 1);
        }
        assert_eq!(doc.chapter_turns(10, &toc, 2), Some(5));
        assert_eq!(doc.cache.len(), 3);
    }

    #[test]
    fn predictor_follows_next_previous_and_links_without_layout() {
        let mut doc = document();
        assert_eq!(doc.pending_layout_bytes(Location::Next(10), &[], 0), 0);
        assert_eq!(doc.pending_layout_bytes(Location::Next(60), &[], 0), 100);
        assert_eq!(doc.pending_layout_bytes(Location::Uri("1.xhtml#heading".into()), &[], 0), 100);
        assert_eq!(doc.pending_layout_bytes(Location::LocalUri(10, "1.xhtml#heading".into()), &[], 0), 100);
        doc.cache.insert(1, vec![vec![DrawCommand::Marker(110)]].into());
        doc.cache.remove(&0);
        assert_eq!(doc.pending_layout_bytes(Location::Previous(110), &[], 0), 100);
        assert_eq!(doc.cache.len(), 1);
    }

    #[test]
    fn chapter_metadata_does_not_paginate_next_file() {
        let mut doc = continuation_document();
        let toc = toc(&["0.xhtml", "1.xhtml"]);
        assert_eq!(doc.chapter(10, &toc).unwrap().1, 0.0);
        assert!(doc.chapter(60, &toc).is_some());
        assert!(matches!(&doc.chapter_relative(60, CycleDir::Next, &toc).unwrap().location,
            Location::Uri(uri) if uri == "1.xhtml"));
        assert_eq!(doc.cache.len(), 1);
    }

}
