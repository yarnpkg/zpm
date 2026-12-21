import {BrandIcon, OctIcon}                      from '../package/icons';

import {badgeForPath, isYarnFile, listDirectory} from './files';
import type {DirectoryEntry}                     from './files';
import type {PlaygroundIcons}                    from './icons';
import type {ProjectFs}                          from './runtime';

interface Props {
  activePath: string | null;
  expanded: ReadonlySet<string>;
  fs: ProjectFs;
  /** Only there to re-render the tree when the file system changes. */
  fsVersion: number;
  icons: PlaygroundIcons;
  /** Paths ignored by git; what's inside an ignored folder is ignored too. */
  ignoredPaths: ReadonlySet<string>;
  onOpenFile: (path: string) => void;
  onToggleDirectory: (path: string) => void;
}

export function FileIcon({icons, path}: {icons: PlaygroundIcons, path: string}) {
  if (isYarnFile(path)) {
    return (
      <span className={`pg-file-icon pg-file-icon-yarn`} aria-hidden={`true`}>
        <BrandIcon icon={icons.yarn} size={13} />
      </span>
    );
  }

  const badge = badgeForPath(path);

  if (badge) {
    return (
      <span className={`pg-file-icon pg-file-badge`} style={{color: badge.color}} aria-hidden={`true`}>
        {badge.label}
      </span>
    );
  }

  return (
    <span className={`pg-file-icon`} aria-hidden={`true`}>
      <OctIcon icon={icons.file} size={13} />
    </span>
  );
}

function resolveSymlink(fs: ProjectFs, path: string) {
  try {
    const segments = path.split(`/`).slice(0, -1);

    for (const segment of fs.readlink(`/${path}`).split(`/`)) {
      if (segment === `..`) {
        segments.pop();
      } else if (segment !== `` && segment !== `.`) {
        segments.push(segment);
      }
    }

    return segments.join(`/`);
  } catch {
    return null;
  }
}

// Git's own folder is of no use in the tree, as in most editors.
const HIDDEN_ENTRIES = new Set([`.git`]);

function ExplorerEntries({depth, directory, isIgnored, ...props}: Props & {depth: number, directory: string, isIgnored: boolean}) {
  const {activePath, expanded, fs, icons, ignoredPaths, onOpenFile, onToggleDirectory} = props;

  const entries = listDirectory(fs, directory).filter(entry => {
    return directory !== `` || !HIDDEN_ENTRIES.has(entry.name);
  });

  return entries.map((entry: DirectoryEntry) => {
    const isEntryIgnored = isIgnored || ignoredPaths.has(entry.path);

    // Folders show their chevron where files show their icon, so that both
    // line up and a file never looks nested in the folder above it.
    const style = {paddingLeft: 10 + depth * 14};

    if (entry.kind === `dir`) {
      const isExpanded = expanded.has(entry.path);

      return (
        <li key={entry.path} role={`none`}>
          <button
            type={`button`}
            role={`treeitem`}
            aria-expanded={isExpanded}
            className={`pg-tree-item`}
            data-ignored={isEntryIgnored || undefined}
            style={style}
            onClick={() => onToggleDirectory(entry.path)}
          >
            <span className={`pg-tree-chevron`} aria-hidden={`true`}>
              <OctIcon icon={isExpanded ? icons.chevronDown : icons.chevronRight} size={12} />
            </span>
            <span className={`pg-tree-label`}>{entry.name}</span>
          </button>

          {isExpanded && (
            <ul role={`group`}>
              <ExplorerEntries {...props} depth={depth + 1} directory={entry.path} isIgnored={isEntryIgnored} />
            </ul>
          )}
        </li>
      );
    }

    if (entry.kind === `symlink`) {
      const target = resolveSymlink(fs, entry.path);
      const targetIsFile = target !== null && fs.stat(`/${target}`)?.type === `file`;

      return (
        <li key={entry.path} role={`none`}>
          <button
            type={`button`}
            role={`treeitem`}
            className={`pg-tree-item`}
            data-ignored={isEntryIgnored || undefined}
            style={style}
            title={target === null ? undefined : `→ ${target || `.`}`}
            disabled={!targetIsFile}
            onClick={() => onOpenFile(target!)}
          >
            <span className={`pg-file-icon`} aria-hidden={`true`}>
              <OctIcon icon={icons.symlink} size={13} />
            </span>
            <span className={`pg-tree-label`}>{entry.name}</span>
          </button>
        </li>
      );
    }

    return (
      <li key={entry.path} role={`none`}>
        <button
          type={`button`}
          role={`treeitem`}
          aria-selected={activePath === entry.path}
          className={`pg-tree-item`}
          data-ignored={isEntryIgnored || undefined}
          style={style}
          onClick={() => onOpenFile(entry.path)}
        >
          <FileIcon icons={icons} path={entry.path} />
          <span className={`pg-tree-label`}>{entry.name}</span>
        </button>
      </li>
    );
  });
}

export function Explorer(props: Props) {
  return (
    <ul className={`pg-tree`} role={`tree`} aria-label={`Project files`}>
      <ExplorerEntries {...props} depth={0} directory={``} isIgnored={false} />
    </ul>
  );
}
