import {PortablePath, npath, ppath, xfs} from '@yarnpkg/fslib';
import {parseSyml}                       from '@yarnpkg/parsers';
import {execFileSync}                    from 'child_process';
import {realpathSync}                    from 'fs';
import stream                            from 'stream';
import tarFs                             from 'tar-fs';
import zlib, {Gzip}                      from 'zlib';

import {execPromise}                     from './exec';

const IS_WIN32 = process.platform === `win32`;

export const packToStream = (
  source: PortablePath,
  {virtualPath = null}: {virtualPath?: PortablePath | null} = {},
): Gzip => {
  if (virtualPath) {
    if (!ppath.isAbsolute(virtualPath)) {
      throw new Error(`The virtual path has to be an absolute path`);
    } else {
      virtualPath = ppath.resolve(virtualPath);
    }
  }

  const packStream = tarFs.pack(npath.fromPortablePath(source), {
    map: (header: any) => {
      header.name = npath.toPortablePath(header.name);

      header.name = ppath.resolve(PortablePath.root, header.name);
      header.name = ppath.relative(PortablePath.root, header.name);

      if (virtualPath) {
        header.name = ppath.resolve(PortablePath.root, virtualPath, header.name);
        header.name = ppath.relative(PortablePath.root, header.name);
      }

      header.uid = 1;
      header.gid = 1;
      header.mtime = new Date(1589272747277);

      return header;
    },
  });

  return stream.pipeline(packStream, zlib.createGzip(), () => {});
};

export const packToFile = async (target: PortablePath, source: PortablePath, options: {virtualPath?: PortablePath | null}): Promise<void> => {
  await stream.promises.pipeline(
    packToStream(source, options),
    xfs.createWriteStream(target),
  );
};

export const unpackToDirectory = async (target: PortablePath, source: PortablePath): Promise<void> => {
  await stream.promises.pipeline(
    xfs.createReadStream(source),
    zlib.createUnzip(),
    tarFs.extract(npath.fromPortablePath(target)),
  );
};

export const writeFile = async (target: PortablePath, body: string | Buffer): Promise<void> => {
  await xfs.mkdirpPromise(ppath.dirname(target));
  await xfs.writeFilePromise(target, body);
};

export const writeJson = (target: PortablePath, object: any): Promise<void> => {
  return writeFile(target, JSON.stringify(object));
};

export const readSyml = async (source: PortablePath): Promise<any> => {
  const fileContent = await xfs.readFilePromise(source, `utf8`);

  try {
    return parseSyml(fileContent);
  } catch {
    throw new Error(`Invalid syml file (${source})`);
  }
};

/**
 * How Yarn prints the given path: in its native form, but with forward
 * slashes on every platform (`C:/foo/bar` on Windows).
 */
export const toYarnPath = (path: string): string => {
  return npath.fromPortablePath(path).replace(/\\/g, `/`);
};

const nativeRealpaths = new Map<string, string>();

/**
 * Only the native realpath resolves the Windows short names, but the PnP
 * runtime the tests run under replaces it by the JS implementation. We thus
 * have to ask a Node process running without it.
 */
const realpathNative = (nativePath: string): string => {
  if (!IS_WIN32)
    return realpathSync(nativePath);

  let realpath = nativeRealpaths.get(nativePath);

  if (typeof realpath === `undefined`) {
    realpath = execFileSync(process.execPath, [`-p`, `fs.realpathSync.native(process.argv[1])`, nativePath], {
      encoding: `utf8`,
      env: {...process.env, NODE_OPTIONS: ``},
    }).trim();

    nativeRealpaths.set(nativePath, realpath);
  }

  return realpath;
};

/**
 * Same as `toYarnPath`, but for paths Yarn canonicalizes first: symlinks and
 * Windows 8.3 short names (`RUNNER~1`) are resolved. The path must exist.
 */
export const toCanonicalYarnPath = (path: string): string => {
  return toYarnPath(realpathNative(npath.fromPortablePath(path)));
};

/**
 * What `pwd` is expected to print (followed by the optional suffix) when a
 * script runs in the given temporary folder.
 *
 * Scripts run through the MSYS bash on Windows, whose `pwd` prints POSIX
 * paths that depend on its mount table (`/tmp/xfs-1234/test`,
 * `/c/Users/foo/AppData/Local/Temp/xfs-1234/test`, ...), so we only check
 * the segments following the unique `xfs-*` temporary folder there.
 */
export const pwdOutput = (path: PortablePath, suffix: string = ``): any => {
  if (!IS_WIN32)
    return `${npath.fromPortablePath(path)}${suffix}\n`;

  const tailIndex = path.lastIndexOf(`/xfs-`);
  const tail = `${path.slice(tailIndex !== -1 ? tailIndex : path.lastIndexOf(`/`))}${suffix}`;

  return expect.stringMatching(new RegExp(`${tail.replace(/[.*+?^${}()|[\]\\]/g, `\\$&`)}\n$`));
};

/**
 * Bins are symlinks on POSIX systems, but shell shims on Windows. Either way,
 * the returned string contains the path of the script the bin runs.
 */
export const readBinTarget = async (binPath: PortablePath): Promise<string> => {
  return IS_WIN32
    ? await xfs.readFilePromise(binPath, `utf8`)
    : await xfs.readlinkPromise(binPath);
};

export const makeFakeBinary = async (
  target: PortablePath,
  {output = `Fake binary`, exitCode = 1}: {output?: string, exitCode?: number} = {},
): Promise<void> => {
  const realTarget = IS_WIN32 ? `${target}.cmd` as PortablePath : target;
  const header = IS_WIN32 ? `@echo off\n` : `#!/bin/sh\n`;

  await writeFile(realTarget, `${header}printf "%s" "${output}"\nexit ${exitCode}\n`);
  await xfs.chmodPromise(realTarget, 0o755);
};

export enum FsLinkType {
  SYMBOLIC,
  NTFS_JUNCTION,
  UNKNOWN,
}

export const determineLinkType = async function(path: PortablePath) {
  const stats = await xfs.lstatPromise(path);

  if (!stats.isSymbolicLink())
    return FsLinkType.UNKNOWN;
  if (!IS_WIN32)
    return FsLinkType.SYMBOLIC;

  // Must spawn a process to determine link type on Windows (or include native code)
  // `dir` the directory, toss lines that start with whitespace (header/footer), check for type of path passed in
  const {stdout: dirOutput} = (await execPromise(`dir /al /l`, {shell: `cmd.exe`, cwd: npath.fromPortablePath(ppath.dirname(path))}));
  const linkType = new RegExp(`^\\S.*<(?<linkType>.+)>.*\\s${ppath.basename(path)}(?:\\s|$)`, `gm`).exec(dirOutput)?.groups?.linkType;

  switch (linkType) {
    case `SYMLINK`:
    case `SYMLINKD`:
      return FsLinkType.SYMBOLIC;
    case `JUNCTION`:
      return FsLinkType.NTFS_JUNCTION;
    default:
      return FsLinkType.UNKNOWN;
  }
};
