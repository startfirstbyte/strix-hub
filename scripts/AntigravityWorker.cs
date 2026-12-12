using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.IO;
using System.IO.Pipes;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading.Tasks;

public sealed partial class AntigravityWorker : IDisposable
{
    private const int SecurityCapabilitiesAttribute = 0x20009;
    private const int ChildProcessPolicyAttribute = 0x2000E;
    private const int HandleListAttribute = 0x20002;
    private const int PreventChildProcesses = 1;
    private const string InternetClientSid = "S-1-15-3-1";
    private const uint EnabledGroup = 4;
    private const uint DetachedProcess = 0x8;
    private const uint UnicodeEnvironment = 0x400;
    private const uint ExtendedStartupInfo = 0x80000;
    private const int UseStandardHandles = 0x100;
    private static readonly TimeSpan ReplyTimeout = TimeSpan.FromSeconds(12);

    private readonly string profile = "StrixProbe" + Guid.NewGuid().ToString("N");
    private readonly bool allowInternet;
    private IntPtr appContainerSid;

    public AntigravityWorker(bool allowInternet)
    {
        this.allowInternet = allowInternet;
        Marshal.ThrowExceptionForHR(CreateAppContainerProfile(profile, profile,
            "Disposable Strix Antigravity isolation test", IntPtr.Zero, 0, out appContainerSid));
    }

    private const string Account = "Strix.Antigravity.Review";

    public AntigravityWorker()
    {
        profile = Account;
        allowInternet = true;
        var status = CreateAppContainerProfile(profile, profile, "Strix isolated Antigravity",
            IntPtr.Zero, 0, out appContainerSid);
        if (status == unchecked((int)0x800700B7)) {
            status = DeriveAppContainerSidFromAppContainerName(profile, out appContainerSid);
        }
        Marshal.ThrowExceptionForHR(status);
    }

    [DllImport("userenv.dll", CharSet = CharSet.Unicode)]
    private static extern int DeriveAppContainerSidFromAppContainerName(string name, out IntPtr sid);

    public string GeminiApiKey { private get; set; }

    public void Serve(string executable, string directory)
    {
        var exit = WithProcess(executable, "acp --stdio --include-default-customizations=false",
            directory, (input, stdout, stderr) => {
                var errors = stderr.BaseStream.CopyToAsync(Stream.Null);
                var outgoing = stdout.BaseStream.CopyToAsync(Console.OpenStandardOutput());
                var incoming = Console.OpenStandardInput().CopyToAsync(input);
                Task.WhenAny(outgoing, incoming).GetAwaiter().GetResult().GetAwaiter().GetResult();
                input.Dispose();
                Task.WhenAll(outgoing, errors).WaitAsync(ReplyTimeout).GetAwaiter().GetResult();
            });
        if (exit != 0) throw new IOException($"Antigravity exited with code {exit}.");
    }

    public string Sid
    {
        get {
            Check(ConvertSidToStringSid(appContainerSid, out var text));
            try { return Marshal.PtrToStringUni(text); }
            finally { LocalFree(text); }
        }
    }

    public void Login(string executable, string directory)
    {
        int exitCode = WithProcess(executable, "acp --login", directory, (input, stdout, stderr) => {
            var printed = Task.WhenAll(Task.Run(() => ShowLoginOutput(stdout)), Task.Run(() => ShowLoginOutput(stderr)));
            var entered = Task.Run(() => Console.ReadLine());
            var first = Task.WhenAny(printed, entered).WaitAsync(TimeSpan.FromMinutes(5)).GetAwaiter().GetResult();
            if (first == entered) {
                using (var writer = new StreamWriter(input, new UTF8Encoding(false), leaveOpen: true)) {
                    writer.WriteLine(entered.Result);
                }
                input.Dispose();
            }
            printed.WaitAsync(TimeSpan.FromSeconds(40)).GetAwaiter().GetResult();
        });
        if (exitCode != 0) throw new IOException("Antigravity login did not complete.");
    }

    private static void ShowLoginOutput(StreamReader reader)
    {
        char[] buffer = new char[2048];
        int count;
        while ((count = reader.Read(buffer, 0, buffer.Length)) != 0) Console.Out.Write(buffer, 0, count);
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
        IntPtr internetSid = IntPtr.Zero, capabilities = IntPtr.Zero;
        bool initialized = false;
        try {
            const int attributeCount = 3;
            UIntPtr size = UIntPtr.Zero;
            InitializeProcThreadAttributeList(IntPtr.Zero, attributeCount, 0, ref size);
            attributes = Marshal.AllocHGlobal(checked((int)size.ToUInt64()));
            Check(InitializeProcThreadAttributeList(attributes, attributeCount, 0, ref size));
            initialized = true;

            var capability = new SecurityCapabilities { AppContainerSid = appContainerSid };
            if (allowInternet) {
                Check(ConvertStringSidToSid(InternetClientSid, out internetSid));
                capabilities = Marshal.AllocHGlobal(Marshal.SizeOf<SidAndAttributes>());
                Marshal.StructureToPtr(new SidAndAttributes { Sid = internetSid, Attributes = EnabledGroup }, capabilities, false);
                capability.Capabilities = capabilities;
                capability.CapabilityCount = 1;
            }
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
            Marshal.FreeHGlobal(capabilities);
            if (internetSid != IntPtr.Zero) LocalFree(internetSid);
        }

        void AddAttribute(int key, IntPtr value, int size) =>
            Check(UpdateProcThreadAttribute(attributes, 0, new IntPtr(key), value,
                new UIntPtr((uint)size), IntPtr.Zero, IntPtr.Zero));
    }

    private string WorkerEnvironment(string directory)
    {
        var systemRoot = Environment.GetEnvironmentVariable("SystemRoot");
        var environment = new SortedDictionary<string, string>(StringComparer.OrdinalIgnoreCase) {
            ["APPDATA"] = directory, ["HOME"] = directory, ["LOCALAPPDATA"] = directory,
            ["TEMP"] = directory, ["TMP"] = directory, ["USERPROFILE"] = directory,
            ["ComSpec"] = Path.Combine(systemRoot, "System32", "cmd.exe"),
            ["Path"] = Path.Combine(systemRoot, "System32"),
            ["SystemRoot"] = systemRoot, ["WINDIR"] = systemRoot,
        };
        if (!string.IsNullOrEmpty(GeminiApiKey)) environment["GEMINI_API_KEY"] = GeminiApiKey;
        return string.Join("\0", environment.Select(pair => $"{pair.Key}={pair.Value}")) + "\0";
    }

    public void Dispose()
    {
        if (appContainerSid == IntPtr.Zero) return;
        FreeSid(appContainerSid);
        appContainerSid = IntPtr.Zero;
        if (profile != Account) Marshal.ThrowExceptionForHR(DeleteAppContainerProfile(profile));
    }

    private static void Check(bool success)
    {
        if (!success) throw new Win32Exception(Marshal.GetLastWin32Error());
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct SidAndAttributes { public IntPtr Sid; public uint Attributes; }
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
    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool ConvertStringSidToSid(string sid, out IntPtr nativeSid);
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
