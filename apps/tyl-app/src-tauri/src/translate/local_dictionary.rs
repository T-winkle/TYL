mod forms;

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};

use dom_query::{Document, NodeRef};
use mdictlib::{Limits, MddFile, MdxFile, OpenOptions};
use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};

use super::dictionary::{DictEntry, SenseGroup};

const MAX_AUDIO_FILES: usize = 16;
const READER_BUDGET: usize = 40 * 1024 * 1024;
const MAX_AUDIO_BYTES: usize = 2_000_000;
const MAX_ARTICLE_BYTES: usize = 512 * 1024;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct LocalDictionary {
    pub path: PathBuf,
    pub title: String,
    pub audio_files: Vec<PathBuf>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct LocalEntry {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_form: Option<String>,
    pub examples: Vec<String>,
    pub recordings: Vec<Recording>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Recording {
    pub key: String,
    pub accent: String,
}

#[derive(Serialize)]
pub struct LocalAudio {
    mime: &'static str,
    bytes: Vec<u8>,
}

struct OpenFile<T> {
    path: PathBuf,
    size: u64,
    modified: Option<SystemTime>,
    reader: Arc<T>,
}

// Slot 0 for the MDX and one slot per configured MDD, in lookup order.
type Readers<T> = Mutex<BTreeMap<usize, OpenFile<T>>>;
static MDX: Readers<MdxFile> = Mutex::new(BTreeMap::new());
static MDD: Readers<MddFile> = Mutex::new(BTreeMap::new());

fn open_cached<T>(
    cache: &Readers<T>,
    slot: usize,
    path: &Path,
    open: impl FnOnce() -> mdictlib::Result<T>,
) -> Result<Arc<T>, ()> {
    let metadata = fs::metadata(path).map_err(|_| ())?;
    if !metadata.is_file() {
        return Err(());
    }
    let modified = metadata.modified().ok();
    let size = metadata.len();
    if let Some(file) = cache.lock().unwrap().get(&slot) {
        if file.path == path && file.size == size && file.modified == modified {
            return Ok(Arc::clone(&file.reader));
        }
    }
    // Don't hold the shared lock while opening a potentially large volume.
    let reader = Arc::new(open().map_err(|_| ())?);
    cache.lock().unwrap().insert(
        slot,
        OpenFile {
            path: path.to_owned(),
            size,
            modified,
            reader: Arc::clone(&reader),
        },
    );
    Ok(reader)
}

pub(crate) fn release_readers() {
    MDX.lock().unwrap().clear();
    MDD.lock().unwrap().clear();
}

fn options(record_bytes: usize) -> OpenOptions {
    OpenOptions::new().with_limits(
        Limits::new()
            .with_compressed_block_bytes(8 * 1024 * 1024)
            .with_decompressed_block_bytes(8 * 1024 * 1024)
            .with_materialized_record_bytes(record_bytes)
            .with_locator_bytes(24 * 1024 * 1024)
            .with_working_memory_bytes(READER_BUDGET),
    )
}

fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .is_some_and(|part| part.eq_ignore_ascii_case(extension))
}

pub(crate) fn inspect(path: PathBuf) -> Result<LocalDictionary, String> {
    if !has_extension(&path, "mdx") || !path.is_file() {
        return Err("请选择一个可读取的 MDX 文件".into());
    }
    let reader = MdxFile::open_with_options(&path, &options(MAX_ARTICLE_BYTES))
        .map_err(|e| format!("无法导入 MDX：{e}"))?;
    verify_lookup(&reader).map_err(|e| format!("MDX lookup check failed: {e}"))?;
    let title = reader
        .header()
        .title()
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| path.file_stem().and_then(|s| s.to_str()).unwrap_or("MDX"))
        .chars()
        .take(150)
        .collect();
    let audio_files = companion_files(&path);
    Ok(LocalDictionary {
        path,
        title,
        audio_files,
    })
}

fn verify_lookup(reader: &MdxFile) -> mdictlib::Result<()> {
    let first =
        reader
            .entry_at(mdictlib::KeyOrdinal::new(0))?
            .ok_or(mdictlib::Error::InvalidFormat(
                "the dictionary has no entries",
            ))?;
    reader
        .locate_page(first.key(), 0, 1)?
        .ok_or(mdictlib::Error::InvalidFormat(
            "the first entry is missing from the lookup index",
        ))?;
    Ok(())
}

fn companion_files(path: &Path) -> Vec<PathBuf> {
    let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
        return vec![];
    };
    let Some(directory) = path.parent().and_then(|p| fs::read_dir(p).ok()) else {
        return vec![];
    };
    let stem = stem.to_lowercase();
    let mut files: Vec<_> = directory
        .flatten()
        .filter_map(|file| {
            let path = file.path();
            if !has_extension(&path, "mdd") || !path.is_file() {
                return None;
            }
            let name = path.file_stem()?.to_str()?.to_lowercase();
            let order = if name == stem {
                0
            } else {
                let suffix = name.strip_prefix(&stem)?.strip_prefix('.')?;
                suffix.parse::<u32>().ok().filter(|index| *index > 0)?
            };
            Some((order, path))
        })
        .collect();
    files.sort_unstable();
    files
        .into_iter()
        .take(MAX_AUDIO_FILES)
        .map(|(_, path)| path)
        .collect()
}

pub(crate) fn inspect_audio_files(mut paths: Vec<PathBuf>) -> Result<Vec<PathBuf>, String> {
    if paths.len() > MAX_AUDIO_FILES {
        return Err(format!("最多可选择 {MAX_AUDIO_FILES} 个 MDD 文件"));
    }
    // Match automatic discovery: base.mdd, base.2.mdd, base.10.mdd.
    paths.sort_by_cached_key(|path| {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let (base, order) = stem
            .rsplit_once('.')
            .and_then(|(base, suffix)| Some((base, suffix.parse::<u32>().ok()?)))
            .unwrap_or((stem, 0));
        (
            path.parent().map(Path::to_owned),
            base.to_lowercase(),
            order,
            path.clone(),
        )
    });
    paths.dedup();
    for path in &paths {
        if !has_extension(path, "mdd") || !path.is_file() {
            return Err("请选择可读取的 MDD 文件".into());
        }
        MddFile::open_with_options(path, &options(MAX_AUDIO_BYTES))
            .map_err(|e| format!("无法导入 MDD：{e}"))?;
    }
    Ok(paths)
}

pub(crate) fn selected_word(text: &str) -> Option<&str> {
    let word = text.trim_matches(|ch: char| {
        ch.is_whitespace() || ".,!?;:…。，！？；：'\"‘’“”()[]{}（）【】《》".contains(ch)
    });
    (word.chars().take(25).count() <= 24
        && word
            .split(['\'', '’', '-', '‐', '‑'])
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_alphabetic())))
    .then_some(word)
}

pub(crate) fn lookup(word: &str, dictionary: &LocalDictionary) -> Result<Option<DictEntry>, ()> {
    let reader = open_cached(&MDX, 0, &dictionary.path, || {
        MdxFile::open_with_options(&dictionary.path, &options(MAX_ARTICLE_BYTES))
    })?;
    if let Some(entry) = lookup_entry(&reader, word, dictionary)? {
        return Ok(Some(entry));
    }
    if reader.header().key_case_sensitive() && word.bytes().any(|b| b.is_ascii_uppercase()) {
        if let Some(entry) = lookup_entry(&reader, &word.to_ascii_lowercase(), dictionary)? {
            return Ok(Some(entry));
        }
    }
    for base in forms::base_forms(word) {
        if let Some(mut entry) = lookup_entry(&reader, &base, dictionary)? {
            if let Some(local) = &mut entry.local {
                local.selected_form = Some(word.to_owned());
            }
            return Ok(Some(entry));
        }
    }
    Ok(None)
}

fn lookup_entry(
    reader: &MdxFile,
    word: &str,
    dictionary: &LocalDictionary,
) -> Result<Option<DictEntry>, ()> {
    let mut query = word.to_owned();
    let mut alternate = word
        .contains(['’', '‐', '‑'])
        .then(|| word.replace('’', "'").replace(['‐', '‑'], "-"));
    let mut visited = Vec::new();
    for _ in 0..8 {
        if visited.contains(&query) {
            return Ok(None);
        }
        let matches = reader.locate_page(&query, 0, 4).map_err(|_| ())?;
        let Some(matches) = matches else {
            let Some(fallback) = alternate.take() else {
                return Ok(None);
            };
            query = fallback;
            continue;
        };
        alternate = None;
        let mut redirect = None;
        let mut entry = DictEntry::default();
        let mut local = LocalEntry {
            title: dictionary.title.clone(),
            selected_form: None,
            examples: vec![],
            recordings: vec![],
        };
        for ordinal in matches.iter() {
            let Some(article) = reader.entry_at(ordinal).map_err(|_| ())? else {
                continue;
            };
            let body = article.text().trim();
            if let Some(target) = body.strip_prefix("@@@LINK=") {
                redirect.get_or_insert_with(|| target.trim().to_owned());
                continue;
            }
            let text = extract_entry(body, &mut local, &mut entry);
            if !text.is_empty() {
                if entry.word.is_empty() {
                    entry.word = article.key().into();
                }
                entry.senses.push(SenseGroup {
                    pos: String::new(),
                    definitions: vec![text],
                });
            }
        }
        if !entry.senses.is_empty() || !local.examples.is_empty() {
            if entry.word.is_empty() {
                entry.word = query;
            }
            if dictionary.audio_files.is_empty() {
                local.recordings.clear();
            }
            entry.local = Some(local);
            return Ok(Some(entry));
        }
        let Some(target) = redirect.filter(|target| !target.is_empty() && target.len() <= 256)
        else {
            return Ok(None);
        };
        visited.push(query);
        query = target;
    }
    Ok(None)
}

fn extract_entry(body: &str, local: &mut LocalEntry, entry: &mut DictEntry) -> String {
    if !body.contains('<') && !body.contains('&') {
        return body.chars().take(16_000).collect();
    }
    let doc = Document::fragment(body);
    doc.select("script, style, template, noscript, iframe, object, svg, [hidden]")
        .remove();

    for node in doc.select("a[href], audio[src], audio source[src]").nodes() {
        let source = node.attr("href").or_else(|| node.attr("src"));
        let Some(key) = source.and_then(|src| audio_key(&src)) else {
            continue;
        };
        let accent = accent_of(node);
        if !local
            .recordings
            .iter()
            .any(|recording| recording.accent == accent)
        {
            local.recordings.push(Recording {
                key,
                accent: accent.into(),
            });
        }
        node.remove_from_parent();
    }
    for (selector, phonetic) in [
        (".phons_br .phon, .phon-uk", &mut entry.phonetic_uk),
        (".phons_n_am .phon, .phon-us", &mut entry.phonetic_us),
    ] {
        if let Some(node) = doc.select(selector).nodes().first() {
            let text = node.text();
            let text = text.trim().trim_matches('/');
            if !text.is_empty() && text.chars().count() <= 80 {
                phonetic.get_or_insert_with(|| text.into());
                node.remove_from_parent();
            }
        }
    }
    let examples = doc.select(".examples li, .example, [data-type=example]");
    let example_ids: std::collections::HashSet<_> =
        examples.nodes().iter().map(|node| node.id).collect();
    for node in examples.nodes() {
        if local.examples.len() >= 16 {
            break;
        }
        if node
            .ancestors_it(None)
            .any(|ancestor| example_ids.contains(&ancestor.id))
        {
            continue;
        }
        let text: String = node.formatted_text().chars().take(1200).collect();
        if !text.is_empty() {
            local.examples.push(text);
            node.remove_from_parent();
        }
    }
    doc.formatted_text().chars().take(16_000).collect()
}

fn accent_of(node: &NodeRef<'_>) -> &'static str {
    for element in std::iter::once(*node).chain(node.ancestors_it(Some(4))) {
        match element.attr("data-accent").as_deref() {
            Some("uk" | "gb" | "en-GB") => return "uk",
            Some("us" | "en-US") => return "us",
            _ => {}
        }
        if let Some(classes) = element.attr("class") {
            for class in classes.split_whitespace() {
                match class {
                    "pron-uk" | "phons_br" => return "uk",
                    "pron-us" | "phons_n_am" => return "us",
                    _ => {}
                }
            }
        }
    }
    "local"
}

fn audio_key(reference: &str) -> Option<String> {
    let reference = reference.trim();
    let reference = reference
        .strip_prefix("sound://")
        .or_else(|| reference.strip_prefix("mdx://mdict.cn/sound/"))
        .unwrap_or(reference);
    if reference.len() > 1024 {
        return None;
    }
    let decoded = percent_decode_str(reference).decode_utf8().ok()?;
    normalized_audio_key(&decoded)
}

fn normalized_audio_key(key: &str) -> Option<String> {
    if key.len() > 1024 || key.contains([':', '?', '#']) || key.chars().any(char::is_control) {
        return None;
    }
    let relative = key.trim_start_matches(['/', '\\']).replace('/', "\\");
    if relative
        .split('\\')
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return None;
    }
    let extension = relative.rsplit_once('.')?.1;
    (extension.eq_ignore_ascii_case("mp3") || extension.eq_ignore_ascii_case("wav"))
        .then(|| format!("\\{relative}"))
}

pub(crate) fn audio(dictionary: &LocalDictionary, key: &str) -> Result<LocalAudio, String> {
    let key = normalized_audio_key(key).ok_or("不支持的词典音频格式")?;
    let relative = key.trim_start_matches('\\');
    let slash = key.replace('\\', "/");
    let keys = [
        key.as_str(),
        relative,
        &slash,
        slash.trim_start_matches('/'),
    ];
    let keys = if relative.contains('\\') {
        &keys[..]
    } else {
        &keys[..3]
    };
    // Preserve dictionary order even when two volumes contain the same key.
    for (slot, path) in dictionary
        .audio_files
        .iter()
        .take(MAX_AUDIO_FILES)
        .enumerate()
    {
        let Ok(reader) = open_cached(&MDD, slot, path, || {
            MddFile::open_with_options(path, &options(MAX_AUDIO_BYTES))
        }) else {
            continue;
        };
        let found = keys.iter().find_map(|name| {
            let resource = reader.lookup(name).ok()??;
            let mime = audio_mime(resource.bytes())?;
            Some(LocalAudio {
                mime,
                bytes: resource.into_parts().1,
            })
        });
        // mdictlib creates the locator lazily, so account for it after lookup.
        trim_volumes(&mut MDD.lock().unwrap(), READER_BUDGET);
        if let Some(audio) = found {
            return Ok(audio);
        }
    }
    Err("未找到可播放的词典录音".into())
}

fn trim_volumes(files: &mut BTreeMap<usize, OpenFile<MddFile>>, mut remaining: usize) {
    // Keep early volumes first: evicting them on each miss would rebuild every index on the next scan.
    files.retain(|_, file| {
        let Ok(usage) = file.reader.memory_usage() else {
            return false;
        };
        let Some(rest) = remaining.checked_sub(usage.current_bytes()) else {
            return false;
        };
        remaining = rest;
        true
    });
}

fn audio_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 4
        && (bytes.starts_with(b"ID3") || (bytes[0] == 0xff && bytes[1] & 0xe0 == 0xe0))
    {
        return Some("audio/mpeg");
    }
    if bytes.len() < 12 || !bytes.starts_with(b"RIFF") || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut remaining = &bytes[12..];
    while let Some(header) = remaining.get(..8) {
        let len = u32::from_le_bytes(header[4..8].try_into().ok()?) as usize;
        let body = remaining.get(8..8usize.checked_add(len)?)?;
        if &header[..4] == b"fmt " {
            return (body.len() >= 16 && body.starts_with(&[1, 0])).then_some("audio/wav");
        }
        remaining = remaining.get(8usize.checked_add(len)?.checked_add(len % 2)?..)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use mdictlib::{MddBuilder, MdxBuilder};

    // The file-backed tests share the same process-wide reader cache.
    static READERS: Mutex<()> = Mutex::new(());

    #[test]
    fn inflections_are_checked_against_the_mdx_after_exact_entries_and_links() {
        let _lock = READERS.lock().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("forms.mdx");
        let mut entries = MdxBuilder::new();
        for word in [
            "run", "study", "make", "stop", "play", "book", "box", "knife", "happy", "big",
            "child", "go", "good", "saw", "see", "new", "bus", "tie", "do", "doe", "write",
        ] {
            entries.add_entry(word, word).unwrap();
        }
        entries.add_entry("books", "@@@LINK=see").unwrap();
        entries.finish(fs::File::create(&path).unwrap()).unwrap();
        let dictionary = inspect(path).unwrap();
        for (selected, base) in [
            ("Running", "run"),
            ("studies", "study"),
            ("studied", "study"),
            ("making", "make"),
            ("stopped", "stop"),
            ("played", "play"),
            ("boxes", "box"),
            ("knives", "knife"),
            ("happier", "happy"),
            ("happiest", "happy"),
            ("bigger", "big"),
            ("children", "child"),
            ("went", "go"),
            ("better", "good"),
            ("book’s", "book"),
            ("buses", "bus"),
            ("ties", "tie"),
            ("doing", "do"),
            ("written", "write"),
        ] {
            let entry = lookup(selected, &dictionary)
                .unwrap()
                .unwrap_or_else(|| panic!("{selected}"));
            assert_eq!(entry.word, base, "{selected}");
            assert_eq!(
                entry.local.unwrap().selected_form.as_deref(),
                Some(selected)
            );
        }
        for (selected, expected) in [("saw", "saw"), ("books", "see")] {
            let entry = lookup(selected, &dictionary).unwrap().unwrap();
            assert_eq!(entry.word, expected);
            assert!(entry.local.unwrap().selected_form.is_none());
        }
        for word in ["news", "unknown", "re-running"] {
            assert!(lookup(word, &dictionary).unwrap().is_none());
        }
        release_readers();
    }

    #[test]
    fn split_audio_reuses_readers_in_volume_order_and_detects_replacements() {
        let _lock = READERS.lock().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("voice.mdx");
        let first = path.with_extension("mdd");
        let second = path.with_extension("2.mdd");
        let last = path.with_extension("10.mdd");
        let write = |path: &Path, key: &str, data: &[u8]| {
            let mut volume = MddBuilder::new();
            volume.add_resource(key, data).unwrap();
            volume.finish(fs::File::create(path).unwrap()).unwrap();
        };
        write(&first, r"\first.mp3", b"ID3first");
        write(&second, r"\shared.mp3", b"ID3second");
        write(&last, r"\shared.mp3", b"ID3last");
        let audio_files =
            inspect_audio_files(vec![last.clone(), second.clone(), first.clone()]).unwrap();
        assert_eq!(audio_files, [first.clone(), second.clone(), last.clone()]);
        assert_eq!(companion_files(&path), audio_files);
        let dictionary = LocalDictionary {
            path,
            title: String::new(),
            audio_files,
        };
        assert_eq!(
            audio(&dictionary, "shared.mp3").unwrap().bytes,
            b"ID3second"
        );
        let cached = |path: &Path| {
            let files = MDD.lock().unwrap();
            Arc::clone(
                &files
                    .values()
                    .find(|file| file.path == path)
                    .unwrap()
                    .reader,
            )
        };
        let reader = cached(&second);
        assert!(audio(&dictionary, "missing.mp3").is_err());
        assert_eq!(
            audio(&dictionary, "shared.mp3").unwrap().bytes,
            b"ID3second"
        );
        assert!(Arc::ptr_eq(&reader, &cached(&second)));
        drop(reader);
        write(&second, r"\replaced.mp3", b"ID3different-size");
        assert_eq!(audio(&dictionary, "shared.mp3").unwrap().bytes, b"ID3last");
        assert_eq!(
            audio(&dictionary, "replaced.mp3").unwrap().bytes,
            b"ID3different-size"
        );
        let budget = cached(&first).memory_usage().unwrap().current_bytes();
        {
            let mut files = MDD.lock().unwrap();
            trim_volumes(&mut files, budget);
            assert_eq!(files.len(), 1);
            assert_eq!(files[&0].path, first);
        }
        release_readers();
        assert!(MDD.lock().unwrap().is_empty());
    }

    #[test]
    fn imports_mdx_and_reads_only_the_referenced_mdd_recording() {
        let _lock = READERS.lock().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let mdx = directory.path().join("测试词库.mdx");
        let mdd = directory.path().join("测试词库.2.mdd");
        let mut entries = MdxBuilder::new();
        entries.header_attribute("Title", "离线测试").unwrap();
        entries
            .add_entry(
                "garden",
                r#"<p>花园 &amp; 园地</p>
                   <ul class="examples"><li><span class="example">The garden is quiet.</span></li></ul>
                   <div class="phons_br"><span class="phon">/ɡɑːdn/</span>
                     <a href="sound://Audio/garden%20uk.wav">Listen</a></div>
                   <a href="https://example.test/online.mp3">Online</a>
                   <script>networkCall()</script>"#,
            )
            .unwrap();
        entries.add_entry("gardens", "@@@LINK=garden").unwrap();
        entries.add_entry("loop", "@@@LINK=loop").unwrap();
        entries.add_entry("I", "我").unwrap();
        entries.add_entry("don't", "do not").unwrap();
        entries.add_entry("didn’t", "did not").unwrap();
        entries.add_entry("well-known", "著名的").unwrap();
        entries.finish(fs::File::create(&mdx).unwrap()).unwrap();

        let wav = b"RIFF\x26\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x02\0\0\0\0\0";
        let mut resources = MddBuilder::new();
        resources
            .add_resource(r"\Audio\garden uk.wav", wav)
            .unwrap();
        resources
            .add_resource(r"\image.png", b"other data")
            .unwrap();
        resources.finish(fs::File::create(&mdd).unwrap()).unwrap();

        let dictionary = inspect(mdx.clone()).unwrap();
        assert_eq!(dictionary.title, "离线测试");
        assert_eq!(dictionary.audio_files, std::slice::from_ref(&mdd));
        assert_eq!(inspect_audio_files(vec![mdd.clone()]).unwrap(), [mdd]);
        let entry = lookup("gardens", &dictionary).unwrap().unwrap();
        assert_eq!(entry.word, "garden");
        assert_eq!(entry.phonetic_uk.as_deref(), Some("ɡɑːdn"));
        let text = entry.senses[0].definitions[0].as_str();
        assert!(text.contains("花园 & 园地"));
        assert!(!text.contains("networkCall()"));
        assert!(!text.contains("The garden is quiet."));
        let local = entry.local.unwrap();
        assert_eq!(local.examples, ["The garden is quiet."]);
        assert_eq!(local.recordings.len(), 1);
        assert_eq!(local.recordings[0].accent, "uk");

        let audio_file = audio(&dictionary, &local.recordings[0].key).unwrap();
        assert_eq!(audio_file.mime, "audio/wav");
        assert_eq!(audio_file.bytes, wav);
        assert!(audio(&dictionary, r"\image.png").is_err());
        assert!(audio(&dictionary, r"\..\sound.wav").is_err());
        assert!(lookup("missing", &dictionary).unwrap().is_none());
        assert!(lookup("loop", &dictionary).unwrap().is_none());
        for (selection, expected) in [
            ("I", "我"),
            ("“don’t!”", "do not"),
            ("didn’t", "did not"),
            ("【well‑known。】", "著名的"),
        ] {
            let word = selected_word(selection).unwrap();
            let entry = lookup(word, &dictionary).unwrap().unwrap();
            assert_eq!(entry.senses[0].definitions, [expected]);
        }

        let mut without_audio = dictionary.clone();
        without_audio.audio_files.clear();
        assert!(lookup("garden", &without_audio)
            .unwrap()
            .unwrap()
            .local
            .unwrap()
            .recordings
            .is_empty());
        let invalid = directory.path().join("invalid.mdx");
        fs::write(&invalid, b"not a dictionary").unwrap();
        assert!(inspect(invalid).is_err());
        release_readers();
        fs::remove_file(mdx).unwrap();
        assert!(lookup("garden", &dictionary).is_err());
    }

    #[test]
    fn import_detects_an_index_limit_even_if_the_first_entry_is_readable() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("index-limit.mdx");
        let mut entries = MdxBuilder::new();
        for index in 0..32 {
            entries
                .add_entry(&format!("headword-{index}"), "定义")
                .unwrap();
        }
        entries.finish(fs::File::create(&path).unwrap()).unwrap();
        let options = OpenOptions::new().with_limits(Limits::new().with_locator_bytes(64));
        let reader = MdxFile::open_with_options(&path, &options).unwrap();
        assert!(reader
            .entry_at(mdictlib::KeyOrdinal::new(0))
            .unwrap()
            .is_some());
        assert!(matches!(
            verify_lookup(&reader),
            Err(mdictlib::Error::LimitExceeded {
                limit: "locator_bytes",
                ..
            })
        ));
    }
}
