//! Small, asynchronous, URL-keyed portrait cache. Call `get` only in render scope.
use bmc_wasm_sdk::*;

struct Entry {
    url: String,
    tag: String,
    bitmap: Option<BitmapId>,
    request: Option<Fetch>,
    body: Option<Vec<u8>>,
    job: Option<ImageJobId>,
    retry_at: Option<i64>,
}

pub struct PortraitCache {
    me: PartHandle<PortraitCache>,
    entries: Vec<Entry>,
    on_change: Notify<()>,
}

pub type Portraits = Part<PortraitCache>;

impl PortraitCache {
    pub fn new(on_change: Notify<()>) -> Portraits {
        Part::new_cyclic(|me| Self {
            me: me.handle(),
            entries: Vec::new(),
            on_change,
        })
    }

    pub fn get(&mut self, path: &str) -> Option<BitmapId> {
        let url = crate::model::avatar_url(path)?;
        let index = if let Some(i) = self.entries.iter().position(|e| e.url == url) {
            i
        } else {
            // Bound decoded GPU/host memory, even if the upstream catalog grows.
            if self.entries.len() >= 32 {
                return None;
            }
            let tag = cache_tag(&url);
            self.entries.push(Entry {
                bitmap: register_bitmap_from_cache(&tag),
                tag,
                url,
                request: None,
                body: None,
                job: None,
                retry_at: None,
            });
            self.entries.len() - 1
        };
        self.decode_next();
        let entry = &mut self.entries[index];
        let now = SystemTime::now().unix_secs;
        if entry.bitmap.is_none()
            && entry.request.is_none()
            && entry.body.is_none()
            && entry.job.is_none()
            && entry.retry_at.is_none_or(|at| now >= at)
        {
            entry.retry_at = Some(now + 300);
            entry.request = FetchRequest::get(&entry.url)
                .timeout(std::time::Duration::from_secs(15))
                .send_on(&self.me, Self::on_photo)
                .ok();
        }
        entry.bitmap
    }

    fn on_photo(&mut self, response: &FetchResponse) {
        let Some(entry) = self.entries.iter_mut().find(|e| {
            e.request
                .as_ref()
                .is_some_and(|fetch| fetch.id() == response.request_id)
        }) else {
            return;
        };
        entry.request = None;
        if response.ok() && !response.body().is_empty() && response.body().len() <= 512_000 {
            entry.body = Some(response.body().to_vec());
        }
        self.decode_next();
        self.on_change.send(());
    }

    /// Start the oldest waiting decode unless one is already running.
    /// The host decodes one image per widget at a time and refuses the rest,
    /// so a refused body stays queued for the next frame.
    fn decode_next(&mut self) {
        if self.entries.iter().any(|e| e.job.is_some()) {
            return;
        }
        let Some(entry) = self.entries.iter_mut().find(|e| e.body.is_some()) else {
            return;
        };
        let body = entry
            .body
            .as_deref()
            .expect("BUG: the entry was found by its body");
        // Host performs the JPEG decode and square crop off the render thread.
        entry.job = set_bitmap_fit_on(
            &self.me,
            &entry.tag,
            body,
            Fit::Cover { w: 128, h: 128 },
            entry.url.as_bytes(),
            Self::on_decoded,
        )
        .ok();
        if entry.job.is_some() {
            entry.body = None;
        }
    }

    // A decode that ended while the widget slept leaves the entry without a bitmap,
    // so `get` fetches it again once `retry_at` passes.
    fn on_decoded(&mut self, job: ImageJobId, outcome: DecodeOutcome) {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.job == Some(job)) {
            entry.job = None;
            if let DecodeOutcome::Ready(bitmap) = outcome {
                entry.bitmap = Some(bitmap);
            }
        }
        self.on_change.send(());
    }
}

/// The host refuses a cache key that holds a path separator, and `avatar_url`
/// already limits the file name to characters a key may hold.
fn cache_tag(url: &str) -> String {
    let file = url
        .rsplit('/')
        .next()
        .expect("BUG: rsplit yields at least one piece");
    format!("kicom.portrait.{file}")
}

#[cfg(test)]
mod tests {
    use super::cache_tag;
    use bmc_wasm_sdk::wasm_test;

    #[wasm_test]
    fn cache_tag_has_no_path_separator() {
        let url = crate::model::avatar_url("/api/v1/data/kicomtracker/avatar/Kicom21-jpg.jpg")
            .expect("a valid avatar path");
        let tag = cache_tag(&url);
        assert!(!tag.contains('/'), "the host refuses {tag} as a cache key");
        assert_eq!(tag, "kicom.portrait.Kicom21-jpg.jpg");
    }
}
