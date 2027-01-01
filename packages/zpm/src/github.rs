use std::sync::Arc;

use bytes::Bytes;
use reqwest::StatusCode;
use zpm_formats::iter_ext::IterExt;
use zpm_git::GitSource;
use zpm_utils::Path;

use crate::{
    error::Error,
    http::HttpClient,
};

pub fn public_tarball_url(owner: &str, repository: &str, commit: &str) -> String {
    format!("https://github.com/{}/{}/archive/{}.tar.gz", owner, repository, commit)
}

/// The files of a commit, as a tar archive having them all in a folder. None
/// if the repository isn't on GitHub, or if it isn't public.
pub async fn download_archive(source: &GitSource, commit: &str, http_client: &Arc<HttpClient>) -> Result<Option<Vec<u8>>, Error> {
    let Some(tgz_data) = download_tgz(source, commit, http_client).await? else {
        return Ok(None);
    };

    let tar_data
        = tokio::task::spawn_blocking(move || zpm_formats::tar::unpack_tgz(&tgz_data).map(|data| data.to_vec())).await??;

    Ok(Some(tar_data))
}

async fn download_tgz(source: &GitSource, commit: &str, http_client: &Arc<HttpClient>) -> Result<Option<Bytes>, Error> {
    let GitSource::GitHub {owner, repository} = source else {
        return Ok(None);
    };

    let response
        = http_client.get(public_tarball_url(owner, &repository, commit))?.send_bytes().await;

    match response {
        Ok((_, tgz_data)) => Ok(Some(tgz_data)),
        Err(err) if err.status() == Some(StatusCode::NOT_FOUND) => Ok(None),
        Err(err) => Err(Error::RemoteRegistryError(Arc::new(err))),
    }
}

pub async fn download_into(source: &GitSource, commit: &str, download_dir: &Path, http_client: &Arc<HttpClient>) -> Result<Option<()>, Error> {
    let Some(tgz_data) = download_tgz(source, commit, http_client).await? else {
        return Ok(None);
    };

    let download_dir: Path
        = download_dir.clone();

    tokio::task::spawn_blocking(move || -> Result<(), Error> {
        let tar_data
            = zpm_formats::tar::unpack_tgz(&tgz_data)?;

        let entries
            = zpm_formats::tar_iter::TarIterator::new(&tar_data)
                .filter_map(|entry| entry.ok())
                .strip_first_segment()
                .collect::<Vec<_>>();

        zpm_formats::entries_to_disk(&entries, &download_dir)?;

        Ok(())
    }).await??;

    Ok(Some(()))
}
