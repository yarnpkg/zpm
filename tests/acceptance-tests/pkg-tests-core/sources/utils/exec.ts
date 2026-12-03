import {PortablePath, npath, ppath, xfs} from '@yarnpkg/fslib';
import cp                                from 'child_process';
import {exec}                            from 'node:child_process';
import {promisify}                       from 'node:util';

export const execPromise = promisify(exec);

interface Options {
  cwd: PortablePath;
  env?: Record<string, string | undefined>;
  shell?: boolean;
  stdin?: string;
}

export type ExecResult = {
  stdout: string;
  stderr: string;
  code: number;
} | cp.ExecException & {
  stdout: string;
  stderr: string;
};

export const execFile = (
  path: string,
  args: Array<string>,
  options: Options,
): Promise<ExecResult> => {
  return new Promise((resolve, reject) => {
    const process = cp.execFile(path, args, {
      ...options,
      cwd: options.cwd ? npath.fromPortablePath(options.cwd) : undefined,
    }, (error, stdout, stderr) => {
      stdout = stdout.replace(/\r\n?/g, `\n`);
      stderr = stderr.replace(/\r\n?/g, `\n`);

      if (stdout.length > 0 && !stdout.endsWith(`\n`))
        stdout += `<no line return>\n`;
      if (stderr.length > 0 && !stderr.endsWith(`\n`))
        stderr += `<no line return>\n`;

      if (error)
        error.message += `\n\n===== stdout:\n\n\`\`\`\n${stdout}\`\`\`\n\n===== stderr:\n\n\`\`\`\n${stderr}\`\`\`\n\n`;

      if (error) {
        reject(Object.assign(error, {stdout, stderr}));
      } else {
        resolve({
          code: 0,
          stdout,
          stderr,
        });
      }
    });

    if (typeof options.stdin !== `undefined`) {
      process.stdin?.write(options.stdin);
      process.stdin?.end();
    }
  });
};

const windowsPrograms = new Map<string, PortablePath>();

/**
 * Builds a Windows executable out of the given C# source and returns its
 * path. Some tests need real executables (or system calls Node doesn't
 * expose) and we can't rely on a C or Rust toolchain being around, but the
 * .NET Framework and its compiler ship with every Windows version.
 */
export const compileWindowsProgram = (name: string, source: string): PortablePath => {
  let programPath = windowsPrograms.get(name);

  if (typeof programPath === `undefined`) {
    const frameworkDir = npath.join(process.env.SystemRoot ?? `C:\\Windows`, `Microsoft.NET`);

    const compiler = [`Framework64`, `Framework`]
      .map(arch => npath.join(frameworkDir, arch, `v4.0.30319`, `csc.exe`))
      .find(candidate => xfs.existsSync(npath.toPortablePath(candidate)));

    if (typeof compiler === `undefined`)
      throw new Error(`Building ${name} requires the .NET Framework compiler (csc.exe), which wasn't found in ${frameworkDir}`);

    const buildDir = xfs.mktempSync();
    const sourcePath = ppath.join(buildDir, `${name}.cs`);

    programPath = ppath.join(buildDir, `${name}.exe`);

    xfs.writeFileSync(sourcePath, source);
    cp.execFileSync(compiler, [`/nologo`, `/optimize`, `/out:${npath.fromPortablePath(programPath)}`, npath.fromPortablePath(sourcePath)], {stdio: `pipe`});

    windowsPrograms.set(name, programPath);
  }

  return programPath;
};

// Runs the command it's given in a console where Ctrl-C works. Processes
// inherit from their parent whether they ignore Ctrl-C, and both CI systems
// and test runners tend to be started that way, unlike the terminals of
// actual users.
const CONSOLE_HOST_SOURCE = `
using System;
using System.Runtime.InteropServices;
using System.Text;

class ConsoleHost {
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
  struct STARTUPINFO {
    public int cb;
    public string lpReserved, lpDesktop, lpTitle;
    public int dwX, dwY, dwXSize, dwYSize, dwXCountChars, dwYCountChars, dwFillAttribute, dwFlags;
    public short wShowWindow, cbReserved2;
    public IntPtr lpReserved2, hStdInput, hStdOutput, hStdError;
  }

  [StructLayout(LayoutKind.Sequential)]
  struct STARTUPINFOEX {
    public STARTUPINFO StartupInfo;
    public IntPtr lpAttributeList;
  }

  [StructLayout(LayoutKind.Sequential)]
  struct PROCESS_INFORMATION {
    public IntPtr hProcess, hThread;
    public int dwProcessId, dwThreadId;
  }

  delegate bool ConsoleCtrlHandler(uint ctrlType);

  [DllImport("kernel32.dll")] static extern bool SetConsoleCtrlHandler(IntPtr handler, bool add);
  [DllImport("kernel32.dll")] static extern bool SetConsoleCtrlHandler(ConsoleCtrlHandler handler, bool add);
  [DllImport("kernel32.dll")] static extern IntPtr GetStdHandle(int stdHandle);
  [DllImport("kernel32.dll")] static extern uint WaitForSingleObject(IntPtr handle, uint milliseconds);
  [DllImport("kernel32.dll")] static extern bool GetExitCodeProcess(IntPtr process, out uint exitCode);

  [DllImport("kernel32.dll", SetLastError = true)]
  static extern bool InitializeProcThreadAttributeList(IntPtr attributeList, int attributeCount, int flags, ref IntPtr size);

  [DllImport("kernel32.dll", SetLastError = true)]
  static extern bool UpdateProcThreadAttribute(IntPtr attributeList, uint flags, IntPtr attribute, IntPtr value, IntPtr size, IntPtr previousValue, IntPtr returnSize);

  [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
  static extern bool CreateProcessW(string applicationName, StringBuilder commandLine, IntPtr processAttributes, IntPtr threadAttributes, bool inheritHandles, uint creationFlags, IntPtr environment, string currentDirectory, ref STARTUPINFOEX startupInfo, out PROCESS_INFORMATION processInformation);

  static string Quote(string arg) {
    if (arg.Length > 0 && arg.IndexOfAny(new char[] {' ', '\\t', '"'}) < 0)
      return arg;

    StringBuilder quoted = new StringBuilder("\\"");
    int backslashes = 0;

    foreach (char c in arg) {
      if (c == '\\\\') {
        backslashes += 1;
      } else if (c == '"') {
        quoted.Append('\\\\', backslashes * 2 + 1).Append('"');
        backslashes = 0;
      } else {
        quoted.Append('\\\\', backslashes).Append(c);
        backslashes = 0;
      }
    }

    return quoted.Append('\\\\', backslashes * 2).Append('"').ToString();
  }

  static bool IgnoreCtrlEvent(uint ctrlType) {
    return true;
  }

  // Delegates given to native code must be kept alive
  static ConsoleCtrlHandler ctrlHandler = new ConsoleCtrlHandler(IgnoreCtrlEvent);

  static int Main(string[] args) {
    // Stop ignoring Ctrl-C (which the command would inherit), but handle
    // it ourselves since we must outlive the command to report its exit code
    SetConsoleCtrlHandler(IntPtr.Zero, false);
    SetConsoleCtrlHandler(ctrlHandler, true);

    StringBuilder commandLine = new StringBuilder();
    foreach (string arg in args)
      commandLine.Append(commandLine.Length > 0 ? " " : "").Append(Quote(arg));

    // The command must get our streams as its standard handles and inherit
    // nothing else, like any process spawned by Node would. Any other handle
    // it'd inherit would be passed on to the background processes it starts
    // without it knowing, keeping the pipes of the test open.
    STARTUPINFOEX startupInfo = new STARTUPINFOEX();
    startupInfo.StartupInfo.cb = Marshal.SizeOf(typeof(STARTUPINFOEX));
    startupInfo.StartupInfo.dwFlags = 0x100; // STARTF_USESTDHANDLES
    startupInfo.StartupInfo.hStdInput = GetStdHandle(-10);
    startupInfo.StartupInfo.hStdOutput = GetStdHandle(-11);
    startupInfo.StartupInfo.hStdError = GetStdHandle(-12);

    // The list of inherited handles can't contain duplicates
    IntPtr[] stdHandles = new IntPtr[] {startupInfo.StartupInfo.hStdInput, startupInfo.StartupInfo.hStdOutput, startupInfo.StartupInfo.hStdError};
    IntPtr handleList = Marshal.AllocHGlobal(IntPtr.Size * stdHandles.Length);
    int handleCount = 0;

    foreach (IntPtr handle in stdHandles) {
      bool isListed = handle == IntPtr.Zero || handle == new IntPtr(-1);

      for (int t = 0; t < handleCount; ++t)
        isListed = isListed || Marshal.ReadIntPtr(handleList, t * IntPtr.Size) == handle;

      if (!isListed) {
        Marshal.WriteIntPtr(handleList, handleCount * IntPtr.Size, handle);
        handleCount += 1;
      }
    }

    IntPtr attributeListSize = IntPtr.Zero;
    InitializeProcThreadAttributeList(IntPtr.Zero, 1, 0, ref attributeListSize);

    startupInfo.lpAttributeList = Marshal.AllocHGlobal(attributeListSize);

    // 0x00020002 is PROC_THREAD_ATTRIBUTE_HANDLE_LIST
    if (!InitializeProcThreadAttributeList(startupInfo.lpAttributeList, 1, 0, ref attributeListSize) || !UpdateProcThreadAttribute(startupInfo.lpAttributeList, 0, new IntPtr(0x00020002), handleList, new IntPtr(IntPtr.Size * handleCount), IntPtr.Zero, IntPtr.Zero)) {
      Console.Error.WriteLine("Failed to prepare the handles of the command (error " + Marshal.GetLastWin32Error() + ")");
      return 127;
    }

    PROCESS_INFORMATION processInformation;

    // 0x00080000 is EXTENDED_STARTUPINFO_PRESENT
    if (!CreateProcessW(null, commandLine, IntPtr.Zero, IntPtr.Zero, true, 0x00080000, IntPtr.Zero, null, ref startupInfo, out processInformation)) {
      Console.Error.WriteLine("Failed to start the command (error " + Marshal.GetLastWin32Error() + ")");
      return 127;
    }

    WaitForSingleObject(processInformation.hProcess, 0xFFFFFFFF);

    uint exitCode;
    GetExitCodeProcess(processInformation.hProcess, out exitCode);

    return (int) exitCode;
  }
}
`;

const CONSOLE_INTERRUPT_SOURCE = `
using System;
using System.Runtime.InteropServices;
using System.Threading;

class ConsoleInterrupt {
  [DllImport("kernel32.dll")] static extern bool FreeConsole();
  [DllImport("kernel32.dll")] static extern bool AttachConsole(uint processId);
  [DllImport("kernel32.dll")] static extern bool SetConsoleCtrlHandler(IntPtr handler, bool add);
  [DllImport("kernel32.dll")] static extern bool GenerateConsoleCtrlEvent(uint ctrlEvent, uint processGroupId);
  [DllImport("kernel32.dll")] static extern uint GetConsoleProcessList(uint[] processList, uint processCount);

  static int Main(string[] args) {
    uint target = uint.Parse(args[0]);

    // Ctrl-C reaches every process of a console; refuse to send it to the
    // one we were started in, since that would interrupt the test runner.
    uint[] siblings = new uint[4096];
    uint count = GetConsoleProcessList(siblings, (uint) siblings.Length);

    for (uint t = 0; t < count && t < siblings.Length; ++t) {
      if (siblings[t] == target) {
        Console.Error.WriteLine("The target process shares the console of the test runner");
        return 3;
      }
    }

    FreeConsole();

    if (!AttachConsole(target)) {
      Console.Error.WriteLine("Failed to attach to the console of the target process");
      return 1;
    }

    // Ignore the event ourselves
    SetConsoleCtrlHandler(IntPtr.Zero, true);

    if (!GenerateConsoleCtrlEvent(0, 0)) {
      Console.Error.WriteLine("Failed to generate the Ctrl-C event");
      return 2;
    }

    // The event is dispatched asynchronously
    Thread.Sleep(200);

    return 0;
  }
}
`;

/**
 * Spawns a process that `interrupt` can later send a Ctrl-C to. The streams
 * of the process must be pipes.
 *
 * This is a regular spawn on POSIX systems. On Windows, Ctrl-C is sent to
 * all the processes attached to a console, so the process is started within
 * a hidden console of its own (otherwise it'd share ours, and interrupting
 * it would interrupt the test runner as well). As a result, the returned
 * process is the host of that console rather than the program itself; it
 * exits with the same code.
 */
export const spawnInterruptible = (program: string, args: Array<string>, options: cp.SpawnOptions = {}): cp.ChildProcess => {
  if (process.platform !== `win32`)
    return cp.spawn(program, args, options);

  const consoleHost = compileWindowsProgram(`console-host`, CONSOLE_HOST_SOURCE);

  return cp.spawn(npath.fromPortablePath(consoleHost), [program, ...args], {
    ...options,
    // Hidden windows give the process its own console; detached processes
    // would have none at all
    detached: false,
    windowsHide: true,
  });
};

/**
 * Interrupts a process started by `spawnInterruptible` the way a terminal
 * does when its user presses Ctrl-C.
 *
 * On POSIX systems, that's a SIGINT, sent to the process alone, or to its
 * whole group (like terminals do) when `group` is set; the process must
 * have been spawned detached in that case.
 *
 * Windows has no signals: Node's `kill` terminates the process without
 * letting it react. Terminals instead send a Ctrl-C event to every process
 * attached to their console, so that's what we do there.
 */
export const interrupt = async (child: cp.ChildProcess, {group = false}: {group?: boolean} = {}): Promise<void> => {
  const pid = child.pid;
  if (typeof pid === `undefined`)
    throw new Error(`The process to interrupt isn't running`);

  if (process.platform !== `win32`) {
    process.kill(group ? -pid : pid, `SIGINT`);
    return;
  }

  const consoleInterrupt = compileWindowsProgram(`console-interrupt`, CONSOLE_INTERRUPT_SOURCE);

  await new Promise<void>((resolve, reject) => {
    cp.execFile(npath.fromPortablePath(consoleInterrupt), [`${pid}`], (error, stdout, stderr) => {
      if (error) {
        reject(new Error(`Failed to interrupt the process ${pid}: ${stderr.trim() || error.message}`));
      } else {
        resolve();
      }
    });
  });
};

export const execGitInit = async (
  options: Options,
) => {
  await execFile(`git`, [`init`, `--initial-branch=master`], options);
  await execFile(`git`, [`config`, `user.email`, `you@example.com`], options);
  await execFile(`git`, [`config`, `user.name`, `Your Name`], options);
  await execFile(`git`, [`config`, `commit.gpgSign`, `false`], options);
  await execFile(`git`, [`config`, `core.hooksPath`, `no-hooks`], options);
};
