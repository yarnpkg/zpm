import type {PlaygroundIcons} from '../playground/icons';
import type {PlaygroundYarn}  from '../playground/yarn';

export type License = string | {type: string, url?: string};

export interface VersionManifest {
  name: string;
  version: string;
  description?: string;
  license?: License;
  deprecated?: string;
  main?: string;
  module?: string;
  types?: string;
  typings?: string;
  type?: string;
  exports?: unknown;
  bin?: string | Record<string, string>;
  engines?: Record<string, string>;
  sideEffects?: unknown;
  dependencies?: Record<string, string>;
  peerDependencies?: Record<string, string>;
  optionalDependencies?: Record<string, string>;
  devDependencies?: Record<string, string>;
  dist: {
    tarball: string;
    shasum: string;
    unpackedSize?: number;
    fileCount?: number;
    integrity?: string;
  };
}

export interface RegistryData {
  name: string;
  description: string;
  'dist-tags': Record<string, string>;
  versions: Record<string, VersionManifest>;
  time: Record<string, string>;
  maintainers: Array<{name: string, email: string}>;
  keywords?: Array<string>;
  repository?: {type: string, url: string, directory?: string} | string;
  homepage?: string;
  license?: License;
  readme?: string;
  bugs?: {url: string} | string;
}

export interface FileEntry {
  name: string;
  hash: string;
  size: number;
}

export interface TreeNode {
  name: string;
  path: string;
  size?: number;
  children?: Array<TreeNode>;
}

export interface DownloadDay {
  downloads: number;
  day: string;
}

/** The views of a package; `files` and `playground` are the two faces of its workbench. */
export type Tab = `readme` | `versions` | `compare` | `files` | `playground`;
export type PmTab = `yarn` | `npm` | `pnpm` | `bun`;

/** What a package is compared with; a null name stands for the package being viewed. */
export interface CompareBase {
  name: string | null;
  version: string;
}

export interface IconData {
  body: string;
  width: number;
  height: number;
}

export interface BrandIcons {
  github: IconData;
  npm: IconData;
  yarn: IconData;
  pnpm: IconData;
  bun: IconData;
}

export type OcticonName =
  | `alert`
  | `arrow-left`
  | `arrow-switch`
  | `chevron-down`
  | `chevron-right`
  | `copy`
  | `diff`
  | `file`
  | `file-directory`
  | `fold`
  | `law`
  | `link-external`
  | `package`
  | `play`
  | `repo`
  | `search`
  | `terminal`
  | `unfold`
  | `versions`
  | `x`;

export type Octicons = Record<OcticonName, IconData>;

export interface PackageContext {
  brandIcons: BrandIcons;
  octicons: Octicons;
  /** The icons of the workbench the files view shares with the playground. */
  playgroundIcons: PlaygroundIcons;
  /** The Yarn the sandbox of the terminal runs. */
  yarn: PlaygroundYarn;
}

export interface ParsedUrl {
  name: string;
  version?: string;
  base?: CompareBase;
  tab?: Tab;
  filePath?: string;
}
