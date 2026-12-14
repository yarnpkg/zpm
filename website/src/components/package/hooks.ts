import {useEffect, useState}                                                                from 'react';

import {PackageNotFoundError, fetchDownloads, fetchFileList, fetchFileText, fetchPackument} from './api';
import type {DownloadDay, FileEntry, RegistryData}                                          from './types';

export function useFileList(name: string | null, version: string | null) {
  const [state, setState] = useState<{key: string, files: Array<FileEntry> | null, error: string | null} | null>(null);
  const key = name && version ? `${name}@${version}` : null;

  useEffect(() => {
    if (!name || !version)
      return undefined;

    let cancelled = false;

    fetchFileList(name, version).then(files => {
      if (!cancelled) {
        setState({key: `${name}@${version}`, files, error: null});
      }
    }, error => {
      if (!cancelled) {
        setState({key: `${name}@${version}`, files: null, error: error.message});
      }
    });

    return () => {
      cancelled = true;
    };
  }, [name, version]);

  return state?.key === key ? state : null;
}

/** The text of a file, `null` while it loads; files that aren't there read as empty. */
export function useFileText(name: string | null, version: string | null, path: string | null, {skip = false}: {skip?: boolean} = {}) {
  const [state, setState] = useState<{key: string, text: string | null, error: string | null} | null>(null);
  const key = name && version && path ? `${name}@${version}/${path}` : null;

  useEffect(() => {
    if (!name || !version || !path || skip)
      return undefined;

    let cancelled = false;
    const key = `${name}@${version}/${path}`;

    fetchFileText(name, version, path).then(text => {
      if (!cancelled) {
        setState({key, text, error: null});
      }
    }, error => {
      if (!cancelled) {
        setState({key, text: null, error: error.message});
      }
    });

    return () => {
      cancelled = true;
    };
  }, [name, version, path, skip]);

  if (skip)
    return {text: ``, error: null, loading: false};

  const current = state?.key === key ? state : null;
  return {text: current?.text ?? null, error: current?.error ?? null, loading: key !== null && current === null};
}

export function usePackument(name: string | null) {
  const [state, setState] = useState<{name: string, registry: RegistryData | null, error: string | null, notFound: boolean} | null>(null);

  useEffect(() => {
    if (!name)
      return undefined;

    let cancelled = false;

    fetchPackument(name).then(registry => {
      if (!cancelled) {
        setState({name, registry, error: null, notFound: false});
      }
    }, error => {
      if (!cancelled) {
        setState({name, registry: null, error: error.message, notFound: error instanceof PackageNotFoundError});
      }
    });

    return () => {
      cancelled = true;
    };
  }, [name]);

  return state?.name === name ? state : null;
}

export function useDownloads(name: string) {
  const [state, setState] = useState<{name: string, downloads: Array<DownloadDay> | null} | null>(null);

  useEffect(() => {
    let cancelled = false;

    fetchDownloads(name).then(downloads => {
      if (!cancelled) {
        setState({name, downloads});
      }
    }, () => {
      if (!cancelled) {
        setState({name, downloads: null});
      }
    });

    return () => {
      cancelled = true;
    };
  }, [name]);

  return state?.name === name ? state.downloads : null;
}
