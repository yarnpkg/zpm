import {Filename, PortablePath, npath, ppath, xfs} from '@yarnpkg/fslib';
import {yarn}                                      from 'pkg-tests-core';

import {Run, testIf}                               from '../../../pkg-tests-core/sources/utils/tests';

/**
 * Runs a command in a pseudo-terminal, and drives it like a user would: each
 * step waits for a text to show up on the screen, then types some keys. The
 * screen is rebuilt from what the command prints (cursor moves included),
 * since interfaces only redraw what changed.
 */
const PTY_DRIVER = `
import codecs, fcntl, json, os, pty, select, signal, struct, sys, termios, time

ROWS, COLUMNS = 30, 140

steps = json.loads(sys.argv[1])
command = sys.argv[2:]

pid, fd = pty.fork()

if pid == 0:
    fcntl.ioctl(sys.stdout.fileno(), termios.TIOCSWINSZ, struct.pack('HHHH', ROWS, COLUMNS, 0, 0))
    os.execvp(command[0], command)

grid = [[' '] * COLUMNS for _ in range(ROWS)]
x = y = 0
state, params = 'normal', ''
transcript = []
decoder = codecs.getincrementaldecoder('utf-8')(errors='replace')

def screen():
    return '\\n'.join(''.join(row).rstrip() for row in grid)

def csi(final, params):
    global grid, x, y
    args = [int(arg) if arg.isdigit() else 0 for arg in params.lstrip('?').split(';')]
    if final in 'Hf':
        y = max(args[0], 1) - 1
        x = max(args[1] if len(args) > 1 else 1, 1) - 1
    elif final == 'J' and args[0] in (2, 3):
        grid = [[' '] * COLUMNS for _ in range(ROWS)]

def process(text):
    global state, params, x, y
    for character in text:
        if state == 'normal':
            if character == '\\x1b':
                state = 'escape'
            elif character == '\\r':
                x = 0
            elif character == '\\n':
                y = min(y + 1, ROWS - 1)
                transcript.append(character)
            elif character >= ' ':
                if y < ROWS and x < COLUMNS:
                    grid[y][x] = character
                x += 1
                transcript.append(character)
        elif state == 'escape':
            state, params = {'[': 'csi', ']': 'osc'}.get(character, 'normal'), ''
        elif state == 'csi':
            if '@' <= character <= '~':
                state = 'normal'
                csi(character, params)
            else:
                params += character
        elif state == 'osc' and character in '\\x07\\x1b':
            state = 'normal'

def pump(timeout):
    if not select.select([fd], [], [], timeout)[0]:
        return True
    try:
        data = os.read(fd, 65536)
    except OSError:
        return False
    process(decoder.decode(data))
    return len(data) > 0

alive = True

for expected, keys in steps:
    deadline = time.time() + 60
    while alive and expected not in screen():
        if time.time() > deadline:
            os.kill(pid, signal.SIGKILL)
            sys.stderr.write('Timed out waiting for %r; the screen was:\\n%s\\n' % (expected, screen()))
            sys.exit(124)
        alive = pump(0.1)
    if not alive:
        sys.stderr.write('The command exited before showing %r:\\n%s\\n' % (expected, ''.join(transcript)))
        sys.exit(125)
    os.write(fd, keys.encode())

del transcript[:]

while alive:
    alive = pump(1)

_, status = os.waitpid(pid, 0)

sys.stdout.write(''.join(transcript))
sys.exit(os.waitstatus_to_exitcode(status))
`;

const DOWN = `\x1b[B`;
const RIGHT = `\x1b[C`;
const ENTER = `\r`;

/**
 * Runs `yarn upgrade-interactive` in a pseudo-terminal, through `yarn exec`
 * so that it gets the environment of the tests.
 */
async function runInTerminal(run: Run, path: PortablePath, yarnBinary: string, steps: Array<[string, string]>, args: Array<string> = []) {
  const driverPath = ppath.join(ppath.dirname(path), `pty-driver.py`);
  await xfs.writeFilePromise(driverPath, PTY_DRIVER);

  return await run(`exec`, `python3`, npath.fromPortablePath(driverPath), JSON.stringify(steps), yarnBinary, `upgrade-interactive`, ...args);
}

// Pseudo-terminals are a POSIX thing
const hasPty = process.platform !== `win32`;

describe(`Commands`, () => {
  describe(`upgrade-interactive`, () => {
    test(
      `it should require an interactive terminal`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `^1.0.0`,
        },
      }, async ({path, run}) => {
        await expect(run(`upgrade-interactive`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`The upgrade interface requires an interactive terminal`),
        });

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toEqual({
          dependencies: {
            [`no-deps`]: `^1.0.0`,
          },
        });
      }),
    );

    testIf(hasPty,
      `it should upgrade the dependencies to the versions picked in the interface`,
      makeTemporaryEnv({
        dependencies: {
          [`is-number`]: `^1.0.0`,
          [`no-deps`]: `^1.0.0`,
        },
      }, async ({path, run, yarnBinary}) => {
        await run(`install`);

        // The cursor starts on is-number; no-deps is the next row, and its
        // latest release is two columns to the right of its current range
        // (the newest version of its range comes first)
        await runInTerminal(run, path, yarnBinary, [
          [`2 dependencies to upgrade`, DOWN],
          [`▌ no-deps`, RIGHT + RIGHT],
          [`1 upgrade selected`, ENTER],
        ]);

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toEqual({
          dependencies: {
            [`is-number`]: `^1.0.0`,
            [`no-deps`]: `^2.0.0`,
          },
        });

        const lockfile = await xfs.readJsonPromise(ppath.join(path, Filename.lockfile));

        expect(lockfile.entries).toMatchObject({
          [`is-number@npm:^1.0.0`]: {resolution: {resolution: `is-number@npm:1.0.0`}},
          [`no-deps@npm:^2.0.0`]: {resolution: {resolution: `no-deps@npm:2.0.0`}},
        });

        expect(lockfile.entries).not.toHaveProperty([`no-deps@npm:^1.0.0`]);
      }),
    );

    testIf(hasPty,
      `it should keep the modifier of the current range`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `~1.0.0`,
        },
      }, async ({path, run, yarnBinary}) => {
        // Where `yarn up` would use the default modifier
        await runInTerminal(run, path, yarnBinary, [
          [`1 dependency to upgrade`, RIGHT + RIGHT],
          [`1 upgrade selected`, ENTER],
        ]);

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toEqual({
          dependencies: {
            [`no-deps`]: `~2.0.0`,
          },
        });
      }),
    );

    testIf(hasPty,
      `it should upgrade the entries of the catalogs on their own rows`,
      makeTemporaryEnv({
        dependencies: {
          [`no-deps`]: `catalog:`,
        },
      }, async ({path, run, yarnBinary}) => {
        await yarn.writeConfiguration(path, {
          catalog: {
            [`no-deps`]: `^1.0.0`,
          },
        });

        await run(`install`);

        // The entry is labeled with its catalog; picks its latest release,
        // by selecting it for every row once the versions are known
        await runInTerminal(run, path, yarnBinary, [
          [`▌ no-deps catalog`, ``],
          [`1 dependency to upgrade`, `l`],
          [`1 upgrade selected`, ENTER],
        ]);

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toEqual({
          dependencies: {
            [`no-deps`]: `catalog:`,
          },
        });

        await expect(yarn.readConfiguration(path)).resolves.toMatchObject({
          catalog: {
            [`no-deps`]: `^2.0.0`,
          },
        });
      }),
    );

    testIf(hasPty,
      `it should only offer the versions that are old enough for npmMinimalAgeGate`,
      makeTemporaryEnv({
        dependencies: {
          [`release-date`]: `^1.0.0`,
        },
      }, {
        npmMinimalAgeGate: `1d`,
      }, async ({path, run, yarnBinary}) => {
        // The latest release is too recent; the newest version of the range
        // that's old enough is the only upgrade
        await runInTerminal(run, path, yarnBinary, [
          [`1 dependency to upgrade`, RIGHT],
          [`1 upgrade selected`, ENTER],
        ]);

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toEqual({
          dependencies: {
            [`release-date`]: `^1.1.0`,
          },
        });

        const lockfile = await xfs.readJsonPromise(ppath.join(path, Filename.lockfile));

        expect(lockfile.entries).toMatchObject({
          [`release-date@npm:^1.1.0`]: {resolution: {resolution: `release-date@npm:1.1.0`}},
        });
      }),
    );

    testIf(hasPty,
      `it should offer the preapproved versions, whatever their age`,
      makeTemporaryEnv({
        dependencies: {
          [`release-date`]: `^1.0.0`,
        },
      }, {
        npmMinimalAgeGate: `1d`,
        npmPreapprovedPackages: [`release-date@^1.0.0`],
      }, async ({path, run, yarnBinary}) => {
        await runInTerminal(run, path, yarnBinary, [
          [`1 dependency to upgrade`, RIGHT],
          [`1 upgrade selected`, ENTER],
        ]);

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toEqual({
          dependencies: {
            [`release-date`]: `^1.1.1`,
          },
        });
      }),
    );

    testIf(hasPty,
      `it should only offer the versions that npmTrustPolicy accepts`,
      makeTemporaryEnv({
        dependencies: {
          [`trust-downgrade`]: `^1.0.0`,
        },
      }, {
        npmTrustPolicy: `no-downgrade`,
      }, async ({path, run, yarnBinary}) => {
        await run(`install`);

        // 1.1.0 and 1.2.0 were published with weaker trust evidence than 1.0.0
        await runInTerminal(run, path, yarnBinary, [
          [`No upgrades found.`, ENTER],
        ]);

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toEqual({
          dependencies: {
            [`trust-downgrade`]: `^1.0.0`,
          },
        });
      }),
    );

    testIf(hasPty,
      `it should offer the versions that npmTrustPolicy rejects with --no-trust-gate`,
      makeTemporaryEnv({
        dependencies: {
          [`trust-downgrade`]: `^1.0.0`,
        },
      }, {
        npmTrustPolicy: `no-downgrade`,
      }, async ({path, run, yarnBinary}) => {
        await run(`install`);

        await runInTerminal(run, path, yarnBinary, [
          [`1 dependency to upgrade`, RIGHT],
          [`1 upgrade selected`, ENTER],
        ], [`--no-trust-gate`]);

        await expect(xfs.readJsonPromise(ppath.join(path, Filename.manifest))).resolves.toEqual({
          dependencies: {
            [`trust-downgrade`]: `^1.2.0`,
          },
        });

        const lockfile = await xfs.readJsonPromise(ppath.join(path, Filename.lockfile));

        expect(lockfile.entries).toMatchObject({
          [`trust-downgrade@npm:^1.2.0`]: {resolution: {resolution: `trust-downgrade@npm:1.2.0`}},
        });
      }),
    );
  });
});
