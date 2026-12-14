import type {FileEntry, RegistryData} from './types';

// What the package pages read, kept for as long as the page is open: moving
// between views or versions doesn't download anything twice. Failures are
// forgotten, for the next attempt to try again.
const requests = new Map<string, Promise<unknown>>();

function cached<T>(key: string, load: () => Promise<T>): Promise<T> {
  let request = requests.get(key) as Promise<T> | undefined;

  if (!request) {
    request = load();
    requests.set(key, request);

    request.catch(() => {
      requests.delete(key);
    });
  }

  return request;
}

export class PackageNotFoundError extends Error {}

export function fetchPackument(name: string): Promise<RegistryData> {
  return cached(`packument:${name}`, async () => {
    const response = await fetch(`https://registry.yarnpkg.com/${name}`);

    if (response.status === 404)
      throw new PackageNotFoundError(`Package "${name}" not found`);
    if (!response.ok)
      throw new Error(`Failed to fetch the package (HTTP ${response.status})`);

    return await response.json() as RegistryData;
  });
}

/** The files of a version; their names don't start with a slash. */
export function fetchFileList(name: string, version: string): Promise<Array<FileEntry>> {
  return cached(`files:${name}@${version}`, async () => {
    const response = await fetch(`https://data.jsdelivr.com/v1/package/npm/${name}@${version}/flat`);
    if (!response.ok)
      throw new Error(`Failed to list the files (HTTP ${response.status})`);

    const data = await response.json() as {files?: Array<FileEntry>};

    return (data.files ?? []).map(file => ({...file, name: file.name.replace(/^\//, ``)}));
  });
}

export function getFileUrl(name: string, version: string, path: string) {
  return `https://cdn.jsdelivr.net/npm/${name}@${version}/${path.split(`/`).map(encodeURIComponent).join(`/`)}`;
}

export function fetchFileText(name: string, version: string, path: string): Promise<string> {
  return cached(`file:${name}@${version}/${path}`, async () => {
    const response = await fetch(getFileUrl(name, version, path));
    if (!response.ok)
      throw new Error(`Failed to load the file (HTTP ${response.status})`);

    return await response.text();
  });
}

export function fetchDownloads(name: string) {
  return cached(`downloads:${name}`, async () => {
    const response = await fetch(`https://api.npmjs.org/downloads/range/last-month/${name}`);
    if (!response.ok)
      return null;

    const data = await response.json() as {downloads?: Array<{downloads: number, day: string}>};
    return data.downloads ?? null;
  });
}

const README_NAMES = /^readme(\.(md|markdown|mdown|txt))?$/i;

/** The readme at the root of a version, if it has one. */
export function findReadme(files: Array<FileEntry>) {
  const candidates = files.filter(file => !file.name.includes(`/`) && README_NAMES.test(file.name));

  // Markdown wins over plain text.
  return candidates.sort((a, b) => Number(/\.txt$|^readme$/i.test(a.name)) - Number(/\.txt$|^readme$/i.test(b.name)))[0]?.name ?? null;
}
