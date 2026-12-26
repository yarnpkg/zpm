//! The disk cache of the registry responses (npm packuments, Cargo index
//! files): what each entry holds, and how it's read and written. Entries
//! keep the validators of the response (`ETag`, `Last-Modified`) so that
//! the registry can be asked whether they're still current.

use std::sync::Mutex;

use bytes::Bytes;
use chrono::{DateTime, Utc};
use tokio::task::JoinHandle;
use zpm_utils::Path;

use crate::http::{HttpRequest, HttpResponse};

/// A disk cache entry: a registry response along with what's needed to ask
/// the registry whether it changed since. Its layout is part of the keys of
/// the caches using it (`METADATA_CACHE_LAYOUT` for npm, `INDEX_CACHE_LAYOUT`
/// for Cargo), which must change along with it.
#[derive(rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub struct CachedMetadataDisk {
    pub metadata: Vec<u8>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    /// When the registry produced the metadata, in milliseconds since the
    /// epoch, as told by the registry (see `get_response_time`).
    pub fetched_at: i64,
}

/// A disk cache entry, as read back.
pub struct StoredMetadata {
    pub metadata: Bytes,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub fetched_at: DateTime<Utc>,
}

/// Tracks `spawn_blocking` cache-write tasks so the install can await
/// them before returning. Without an explicit join, `tokio::main`
/// drops the runtime out from under the writes when the outer future
/// resolves.
#[derive(Default)]
pub struct BackgroundWrites {
    handles: Mutex<Vec<JoinHandle<()>>>,
}

impl BackgroundWrites {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn track<F>(&self, f: F)
    where
        F: FnOnce() + Send + 'static,
    {
        let handle = tokio::task::spawn_blocking(f);
        self.handles.lock().unwrap().push(handle);
    }

    pub async fn drain(&self) {
        let handles = std::mem::take(&mut *self.handles.lock().unwrap());
        for handle in handles {
            let _ = handle.await;
        }
    }
}

impl StoredMetadata {
    /// Makes the request ask the registry for the document only if it
    /// changed since this entry was stored.
    pub fn revalidate<'a>(&self, request: HttpRequest<'a>) -> HttpRequest<'a> {
        request
            .header("if-none-match", self.etag.as_deref())
            .header("if-modified-since", self.last_modified.as_deref())
    }
}

/// What a response is stored with for the registry to be asked later
/// whether it changed.
pub struct ResponseValidators {
    etag: Option<String>,
    last_modified: Option<String>,
    fetched_at: i64,
}

impl ResponseValidators {
    pub fn of(response: &HttpResponse, request_time: DateTime<Utc>) -> Self {
        let header = |name: &str| response.headers().get(name)
            .and_then(|value| value.to_str().ok())
            .map(|value| value.to_string());

        Self {
            etag: header("etag"),
            last_modified: header("last-modified"),
            fetched_at: get_response_time(response.headers(), request_time).timestamp_millis(),
        }
    }

    /// The validators of a response telling that the entry didn't change
    /// (`304`), which the registries don't have to repeat.
    pub fn or_stored(self, stored: &StoredMetadata) -> Self {
        Self {
            etag: self.etag.or_else(|| stored.etag.clone()),
            last_modified: self.last_modified.or_else(|| stored.last_modified.clone()),
            fetched_at: self.fetched_at,
        }
    }

    pub fn into_entry(self, metadata: Vec<u8>) -> CachedMetadataDisk {
        CachedMetadataDisk {
            metadata,
            etag: self.etag,
            last_modified: self.last_modified,
            fetched_at: self.fetched_at,
        }
    }
}

/// Writes a disk cache entry: in the background when the command tracks the
/// writes it has to wait for, right away otherwise (the one-shot commands have
/// nothing to wait for them).
pub fn write_cache<F: FnOnce() -> CachedMetadataDisk + Send + 'static>(background_writes: Option<&BackgroundWrites>, cache_file: Path, make_entry: F) {
    let write = move || {
        write_cache_to_disk(&cache_file, &make_entry());
    };

    match background_writes {
        Some(background_writes) => background_writes.track(write),
        None => write(),
    }
}

pub fn read_stored_metadata(cache_file: &Path) -> Option<StoredMetadata> {
    // Not going through `fs_read_prealloc`: the errors are discarded, and
    // the file is missing for every package of a cold install
    let data
        = std::fs::read(cache_file.to_path_buf()).ok()?;
    let entry
        = rkyv::from_bytes::<CachedMetadataDisk, rkyv::rancor::BoxedError>(&data).ok()?;

    Some(StoredMetadata {
        metadata: Bytes::from(entry.metadata),
        etag: entry.etag,
        last_modified: entry.last_modified,
        fetched_at: DateTime::from_timestamp_millis(entry.fetched_at)?,
    })
}

/// When the registry produced a response. Like the release dates of the
/// versions, this comes from the registry's clock rather than ours, and
/// accounts for the time the response spent in a cache (CDN) on the way.
pub fn get_response_time(headers: &reqwest::header::HeaderMap, request_time: DateTime<Utc>) -> DateTime<Utc> {
    let date = headers.get("date")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| DateTime::parse_from_rfc2822(value).ok())
        .map(|value| value.with_timezone(&Utc))
        .unwrap_or(request_time);

    let age = headers.get("age")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<i64>().ok())
        .unwrap_or(0);

    date - chrono::Duration::seconds(age.max(0))
}

pub fn write_cache_to_disk(cache_file: &Path, entry: &CachedMetadataDisk) {
    let Ok(encoded) = rkyv::to_bytes::<rkyv::rancor::BoxedError>(entry) else {
        return;
    };

    let _ = cache_file.fs_create_parent();

    let _ = cache_file.fs_write_atomic(|tmp| {
        tmp.fs_write(&encoded)?;
        Ok::<_, zpm_utils::PathError>(())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(entries: &[(&'static str, &'static str)]) -> reqwest::header::HeaderMap {
        entries.iter()
            .map(|(name, value)| (reqwest::header::HeaderName::from_static(name), reqwest::header::HeaderValue::from_static(value)))
            .collect()
    }

    #[test]
    fn response_time_uses_the_registry_clock() {
        let request_time
            = DateTime::parse_from_rfc3339("2026-12-04T10:00:00Z").unwrap().with_timezone(&Utc);

        assert_eq!(
            get_response_time(&headers(&[("date", "Fri, 04 Dec 2026 22:15:51 GMT")]), request_time),
            DateTime::parse_from_rfc3339("2026-12-04T22:15:51Z").unwrap(),
        );
    }

    #[test]
    fn response_time_accounts_for_the_time_spent_in_caches() {
        let request_time
            = DateTime::parse_from_rfc3339("2026-12-04T10:00:00Z").unwrap().with_timezone(&Utc);

        assert_eq!(
            get_response_time(&headers(&[("date", "Fri, 04 Dec 2026 22:15:51 GMT"), ("age", "268")]), request_time),
            DateTime::parse_from_rfc3339("2026-12-04T22:11:23Z").unwrap(),
        );

        assert_eq!(
            get_response_time(&headers(&[("age", "60")]), request_time),
            DateTime::parse_from_rfc3339("2026-12-04T09:59:00Z").unwrap(),
        );
    }

    #[test]
    fn response_time_defaults_to_the_request_time() {
        let request_time
            = DateTime::parse_from_rfc3339("2026-12-04T10:00:00Z").unwrap().with_timezone(&Utc);

        assert_eq!(get_response_time(&headers(&[]), request_time), request_time);
        assert_eq!(get_response_time(&headers(&[("date", "yesterday"), ("age", "soon")]), request_time), request_time);
    }
}
