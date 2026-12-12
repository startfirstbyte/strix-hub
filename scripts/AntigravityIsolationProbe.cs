using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.IO;
using System.IO.Pipes;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading.Tasks;

// Used by the disposable verification script. The Hub does not launch workers through this probe.
public sealed class AntigravityIsolationProbe : IDisposable
{
    private const int SecurityCapabilitiesAttribute = 0x20009;
    private const int ChildProcessPolicyAttribute = 0x2000E;
    private const int HandleListAttribute = 0x20002;
    private const int PreventChildProcesses = 1;
    private const uint DetachedProcess = 0x8;
    private const uint UnicodeEnvironment = 0x400;
    private const uint ExtendedStartupInfo = 0x80000;
    private const int UseStandardHandles = 0x100;
    private static readonly TimeSpan ReplyTimeout = TimeSpan.FromSeconds(12);

    private readonly string profile = "StrixProbe" + Guid.NewGuid().ToString("N");
    private IntPtr appContainerSid;

    public AntigravityIsolationProbe()
    {
        Marshal.ThrowExceptionForHR(CreateAppContainerProfile(profile, profile,
            "Disposable Strix Antigravity isolation test", IntPtr.Zero, 0, out appContainerSid));
    }

    public string Sid
    {
        get {
            Check(ConvertSidToStringSid(appContainerSid, out var text));
            try { return Marshal.PtrToStringUni(text); }
            finally { LocalFree(text); }
        }
    }

    public CommandResult Run(string executable, string arguments, string directory)
    {
        string output = null;
        var exitCode = WithProcess(executable, arguments, directory, (input, stdout, stderr) => {
            input.Dispose();
            var result = stdout.ReadToEndAsync();
            var diagnostic = stderr.ReadToEndAsync();
            Task.WhenAll(result, diagnostic).WaitAsync(ReplyTimeout).GetAwaiter().GetResult();
            output = result.Result + diagnostic.Result;
        });
        return new CommandResult(exitCode, output);
    }

    public AcpProbeResult ProbeAcp(string executable, string directory)
    {
        AcpProbeResult result = null;
        var exitCode = WithProcess(executable, "acp --stdio", directory, (input, stdout, stderr) => {
            var diagnostic = stderr.ReadToEndAsync();
            using (var writer = new StreamWriter(input, new UTF8Encoding(false), leaveOpen: true)) {
                writer.AutoFlush = true;
                writer.WriteLine("{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":1,\"clientCapabilities\":{},\"clientInfo\":{\"name\":\"Strix isolation probe\",\"version\":\"1\"}}}");
                var initialization = ReadReply();
                var session = System.Text.Json.JsonSerializer.Serialize(new {
                    jsonrpc = "2.0", id = 2, method = "session/new",
                    @params = new { cwd = directory, mcpServers = Array.Empty<object>() },
                });
                writer.WriteLine(session);
                result = new AcpProbeResult(initialization, ReadReply());
            }
            input.Dispose();

            string ReadReply()
            {
                var response = stdout.ReadLineAsync().WaitAsync(ReplyTimeout).GetAwaiter().GetResult();
                if (response != null) return response;
                var message = diagnostic.WaitAsync(ReplyTimeout).GetAwaiter().GetResult();
                throw new IOException("Antigravity closed stdout before replying. " + message);
            }
        });
        if (exitCode != 0) throw new IOException($"Antigravity exited with code {exitCode} after the ACP handshake.");
        return result;
    }

    private int WithProcess(string executable, string arguments, string directory,
        Action<Stream, StreamReader, StreamReader> exchange)
    {
        using var stdin = new AnonymousPipeServerStream(PipeDirection.Out, HandleInheritability.Inheritable);
        using var stdout = new AnonymousPipeServerStream(PipeDirection.In, HandleInheritability.Inheritable);
        using var stderr = new AnonymousPipeServerStream(PipeDirection.In, HandleInheritability.Inheritable);
        using var output = new StreamReader(stdout);
        using var diagnostic = new StreamReader(stderr);
        IntPtr attributes = IntPtr.Zero, security = IntPtr.Zero, childPolicy = IntPtr.Zero;
        IntPtr handles = IntPtr.Zero, environment = IntPtr.Zero;
        bool initialized = false;
        try {
            const int attributeCount = 3;
            UIntPtr size = UIntPtr.Zero;
            InitializeProcThreadAttributeList(IntPtr.Zero, attributeCount, 0, ref size);
            attributes = Marshal.AllocHGlobal(checked((int)size.ToUInt64()));
            Check(InitializeProcThreadAttributeList(attributes, attributeCount, 0, ref size));
            initialized = true;

            var capability = new SecurityCapabilities { AppContainerSid = appContainerSid };
            var capabilitySize = Marshal.SizeOf<SecurityCapabilities>();
            security = Marshal.AllocHGlobal(capabilitySize);
            Marshal.StructureToPtr(capability, security, false);
            AddAttribute(SecurityCapabilitiesAttribute, security, capabilitySize);
            childPolicy = Marshal.AllocHGlobal(sizeof(int));
            Marshal.WriteInt32(childPolicy, PreventChildProcesses);
            AddAttribute(ChildProcessPolicyAttribute, childPolicy, sizeof(int));

            var startup = new StartupEx {
                Startup = new StartupInfo {
                    Size = Marshal.SizeOf<StartupEx>(), Flags = UseStandardHandles,
                    Stdin = stdin.ClientSafePipeHandle.DangerousGetHandle(),
                    Stdout = stdout.ClientSafePipeHandle.DangerousGetHandle(),
                    Stderr = stderr.ClientSafePipeHandle.DangerousGetHandle(),
                },
                Attributes = attributes,
            };
            handles = Marshal.AllocHGlobal(3 * IntPtr.Size);
            Marshal.WriteIntPtr(handles, startup.Startup.Stdin);
            Marshal.WriteIntPtr(handles, IntPtr.Size, startup.Startup.Stdout);
            Marshal.WriteIntPtr(handles, 2 * IntPtr.Size, startup.Startup.Stderr);
            AddAttribute(HandleListAttribute, handles, 3 * IntPtr.Size);

            environment = Marshal.StringToHGlobalUni(WorkerEnvironment(directory));
            var command = new StringBuilder($"\"{executable}\" {arguments}");
            Check(CreateProcess(executable, command, IntPtr.Zero, IntPtr.Zero, true,
                DetachedProcess | ExtendedStartupInfo | UnicodeEnvironment,
                environment, directory, ref startup, out var process));
            try {
                stdin.DisposeLocalCopyOfClientHandle();
                stdout.DisposeLocalCopyOfClientHandle();
                stderr.DisposeLocalCopyOfClientHandle();
                exchange(stdin, output, diagnostic);
                var wait = WaitForSingleObject(process.Handle, (uint)ReplyTimeout.TotalMilliseconds);
                if (wait == 258) throw new TimeoutException("The isolated process did not exit.");
                Check(wait == 0);
                Check(GetExitCodeProcess(process.Handle, out var code));
                return unchecked((int)code);
            } finally {
                if (WaitForSingleObject(process.Handle, 0) == 258) {
                    TerminateProcess(process.Handle, 1);
                    WaitForSingleObject(process.Handle, 3000);
                }
                CloseHandle(process.Thread);
                CloseHandle(process.Handle);
            }
        } finally {
            if (initialized) DeleteProcThreadAttributeList(attributes);
            Marshal.FreeHGlobal(attributes);
            Marshal.FreeHGlobal(security);
            Marshal.FreeHGlobal(childPolicy);
            Marshal.FreeHGlobal(handles);
            Marshal.FreeHGlobal(environment);
        }

        void AddAttribute(int key, IntPtr value, int size) =>
            Check(UpdateProcThreadAttribute(attributes, 0, new IntPtr(key), value,
                new UIntPtr((uint)size), IntPtr.Zero, IntPtr.Zero));
    }

    private static string WorkerEnvironment(string directory)
    {
        var systemRoot = Environment.GetEnvironmentVariable("SystemRoot");
        var environment = new SortedDictionary<string, string>(StringComparer.OrdinalIgnoreCase) {
            ["APPDATA"] = directory, ["HOME"] = directory, ["LOCALAPPDATA"] = directory,
            ["TEMP"] = directory, ["TMP"] = directory, ["USERPROFILE"] = directory,
            ["ComSpec"] = Path.Combine(systemRoot, "System32", "cmd.exe"),
            ["Path"] = Path.Combine(systemRoot, "System32"),
            ["SystemRoot"] = systemRoot, ["WINDIR"] = systemRoot,
        };
        return string.Join("\0", environment.Select(pair => $"{pair.Key}={pair.Value}")) + "\0";
    }

    public void Dispose()
    {
        if (appContainerSid == IntPtr.Zero) return;
        FreeSid(appContainerSid);
        appContainerSid = IntPtr.Zero;
        Marshal.ThrowExceptionForHR(DeleteAppContainerProfile(profile));
    }

    private static void Check(bool success)
    {
        if (!success) throw new Win32Exception(Marshal.GetLastWin32Error());
    }

    public sealed class CommandResult
    {
        public int ExitCode { get; }
        public string Output { get; }

        internal CommandResult(int exitCode, string output)
        {
            ExitCode = exitCode;
            Output = output;
        }
    }

    public sealed class AcpProbeResult
    {
        public string Initialization { get; }
        public string Session { get; }

        internal AcpProbeResult(string initialization, string session)
        {
            Initialization = initialization;
            Session = session;
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct SecurityCapabilities
    {
        public IntPtr AppContainerSid, Capabilities;
        public uint CapabilityCount, Reserved;
    }
    [StructLayout(LayoutKind.Sequential)]
    private struct StartupInfo
    {
        public int Size;
        public IntPtr Reserved, Desktop, Title;
        public int X, Y, Width, Height, WidthChars, HeightChars, Fill, Flags;
        public ushort ShowWindow, ReservedSize;
        public IntPtr ReservedBytes, Stdin, Stdout, Stderr;
    }
    [StructLayout(LayoutKind.Sequential)]
    private struct StartupEx { public StartupInfo Startup; public IntPtr Attributes; }
    [StructLayout(LayoutKind.Sequential)]
    private struct ProcessInfo { public IntPtr Handle, Thread; public uint Id, ThreadId; }

    [DllImport("userenv.dll", CharSet = CharSet.Unicode)]
    private static extern int CreateAppContainerProfile(string name, string displayName, string description,
        IntPtr capabilities, uint count, out IntPtr sid);
    [DllImport("userenv.dll", CharSet = CharSet.Unicode)]
    private static extern int DeleteAppContainerProfile(string name);
    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool ConvertSidToStringSid(IntPtr sid, out IntPtr text);
    [DllImport("advapi32.dll")]
    private static extern IntPtr FreeSid(IntPtr sid);
    [DllImport("kernel32.dll")]
    private static extern IntPtr LocalFree(IntPtr ptr);
    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool InitializeProcThreadAttributeList(IntPtr list, int count, int flags, ref UIntPtr size);
    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool UpdateProcThreadAttribute(IntPtr list, int flags, IntPtr id, IntPtr value,
        UIntPtr size, IntPtr previous, IntPtr returned);
    [DllImport("kernel32.dll")]
    private static extern void DeleteProcThreadAttributeList(IntPtr list);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool CreateProcess(string application, StringBuilder command, IntPtr processAttributes,
        IntPtr threadAttributes, bool inherit, uint flags, IntPtr environment, string cwd,
        ref StartupEx startup, out ProcessInfo process);
    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool GetExitCodeProcess(IntPtr process, out uint code);
    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern uint WaitForSingleObject(IntPtr handle, uint millis);
    [DllImport("kernel32.dll")]
    private static extern bool TerminateProcess(IntPtr process, int code);
    [DllImport("kernel32.dll")]
    private static extern bool CloseHandle(IntPtr handle);
}
