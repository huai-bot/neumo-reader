//! Bounded, lazy downloads for Markdown images. The UI thread never opens a connection.
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{
    collections::{HashMap, VecDeque},
    io::Read,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{self, SyncSender},
        Arc, Mutex, OnceLock,
    },
    time::Duration,
};

const MAX_BYTES: usize = 8 * 1024 * 1024;
const CACHE_BUDGET: usize = 24 * 1024 * 1024;
const MAX_ITEMS: usize = 48;

#[derive(Clone)]
pub enum ImageBytes {
    Pending,
    Ready(Arc<[u8]>),
    Invalid,
}
struct Cache {
    entries: HashMap<String, ImageBytes>,
    completed: VecDeque<String>,
    bytes: usize,
}
struct Worker {
    send: SyncSender<String>,
    cache: Arc<Mutex<Cache>>,
}
static WORKER: OnceLock<Option<Worker>> = OnceLock::new();
static GENERATION: AtomicU64 = AtomicU64::new(0);

pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

pub fn is_embedded(src: &str) -> bool {
    src.get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case("data:"))
}
pub fn is_remote(src: &str) -> bool {
    src.split_once("://").is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    })
}

pub fn request(src: &str) -> ImageBytes {
    if is_embedded(src) {
        return embedded(src)
            .map(|b| ImageBytes::Ready(b.into()))
            .unwrap_or(ImageBytes::Invalid);
    }
    if !is_remote(src) || src.len() > 8192 {
        return ImageBytes::Invalid;
    }
    let Some(w) = WORKER.get_or_init(Worker::start) else {
        return ImageBytes::Invalid;
    };
    let Ok(mut c) = w.cache.lock() else {
        return ImageBytes::Invalid;
    };
    if let Some(found) = c.entries.get(src) {
        return found.clone();
    }
    if w.send.try_send(src.to_owned()).is_err() {
        return ImageBytes::Pending;
    }
    c.entries.insert(src.to_owned(), ImageBytes::Pending);
    ImageBytes::Pending
}

fn embedded(src: &str) -> Option<Vec<u8>> {
    let (header, payload) = src.split_once(',')?;
    if !header.to_ascii_lowercase().starts_with("data:image/")
        || !header.to_ascii_lowercase().ends_with(";base64")
        || payload.len() > MAX_BYTES * 4 / 3 + 4
    {
        return None;
    }
    STANDARD
        .decode(payload.as_bytes())
        .ok()
        .filter(|b| b.len() <= MAX_BYTES)
}

fn download(agent: &ureq::Agent, url: &str) -> Option<Arc<[u8]>> {
    let response = agent.get(url).set("Accept", "image/*").call().ok()?;
    if response
        .header("Content-Length")
        .and_then(|s| s.parse::<usize>().ok())
        .is_some_and(|n| n > MAX_BYTES)
    {
        return None;
    }
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= MAX_BYTES && !bytes.is_empty()).then(|| bytes.into())
}

impl Worker {
    fn start() -> Option<Self> {
        let tls = native_tls::TlsConnector::new().ok()?;
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(10))
            .redirects(4)
            .tls_connector(Arc::new(tls))
            .build();
        let (send, rx) = mpsc::sync_channel::<String>(20);
        let cache = Arc::new(Mutex::new(Cache {
            entries: HashMap::new(),
            completed: VecDeque::new(),
            bytes: 0,
        }));
        let output = Arc::clone(&cache);
        std::thread::Builder::new()
            .name("neumo-images".into())
            .spawn(move || {
                for url in rx {
                    let data = download(&agent, &url);
                    let Ok(mut c) = output.lock() else {
                        break;
                    };
                    if let Some(data) = &data {
                        c.bytes += data.len();
                    }
                    c.completed.push_back(url.clone());
                    c.entries.insert(
                        url,
                        data.map(ImageBytes::Ready).unwrap_or(ImageBytes::Invalid),
                    );
                    while c.bytes > CACHE_BUDGET || c.completed.len() > MAX_ITEMS {
                        let Some(old) = c.completed.pop_front() else {
                            break;
                        };
                        if let Some(ImageBytes::Ready(b)) = c.entries.remove(&old) {
                            c.bytes -= b.len();
                        }
                    }
                    GENERATION.fetch_add(1, Ordering::Release);
                }
            })
            .ok()?;
        Some(Self { send, cache })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn embedded_images_are_bounded_to_image_data() {
        assert_eq!(embedded("data:image/png;base64,AQID").unwrap(), [1, 2, 3]);
        assert!(embedded("data:text/plain;base64,AQID").is_none());
        assert!(!is_remote("file:///test.png"));
        assert!(is_remote("HTTPS://example.com/image.png"));
    }
}
