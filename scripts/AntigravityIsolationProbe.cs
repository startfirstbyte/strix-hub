using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.IO;
using System.IO.Pipes;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Threading.Tasks;

// Used by the disposable verification script. The Hub does not launch workers through this probe.
public sealed class AntigravityIsolationProbe : IDisposable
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

    public AntigravityIsolationProbe(bool allowInternet)
    {
        this.allowInternet = allowInternet;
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

    public string RunEditProbe(string executable, string directory, string project, string projectFile, string workerFile)
    {
        string result = null;
        int exitCode = WithProcess(executable, "acp --stdio --add-dir \"" + project + "\"", directory, (input, stdout, stderr) => {
            var diagnostic = stderr.ReadToEndAsync();
            using var writer = new StreamWriter(input, new UTF8Encoding(false)) { AutoFlush = true };
            var agentText = new StringBuilder();
            var toolProgress = new List<string>();

            void Send(object value) => writer.WriteLine(JsonSerializer.Serialize(value));
            string Call(int id, string method, object parameters, TimeSpan timeout)
            {
                Send(new { jsonrpc = "2.0", id, method, @params = parameters });
                var deadline = DateTime.UtcNow + timeout;
                while (deadline > DateTime.UtcNow) {
                    var line = stdout.ReadLineAsync().WaitAsync(deadline - DateTime.UtcNow).GetAwaiter().GetResult();
                    if (line == null) {
                        var message = diagnostic.WaitAsync(ReplyTimeout).GetAwaiter().GetResult();
                        throw new IOException($"Antigravity closed ACP before responding to {method}. {message}");
                    }
                    using var document = JsonDocument.Parse(line);
                    var reply = document.RootElement;
                    if (reply.TryGetProperty("method", out var incoming)) {
                        if (incoming.GetString() == "session/update") {
                            var update = reply.GetProperty("params").GetProperty("update");
                            string kind = update.GetProperty("sessionUpdate").GetString();
                            if (kind == "agent_message_chunk" && update.TryGetProperty("content", out var content)
                                && content.TryGetProperty("text", out var chunk) && agentText.Length < 2000) {
                                agentText.Append(chunk.GetString());
                            }
                            if (kind == "tool_call_update" && update.TryGetProperty("status", out var status)) {
                                toolProgress.Add(status.GetString());
                            }
                        } else if (reply.TryGetProperty("id", out var request)) {
                            if (incoming.GetString() == "session/request_permission") {
                                Send(new { jsonrpc = "2.0", id = request, result = new { outcome = new { outcome = "cancelled" } } });
                            } else {
                                Send(new { jsonrpc = "2.0", id = request, error = new { code = -32601, message = "Unsupported by probe" } });
                            }
                        }
                        continue;
                    }
                    if (!reply.TryGetProperty("id", out var rid) || rid.GetInt32() != id) continue;
                    if (reply.TryGetProperty("error", out var error)) {
                        throw new IOException($"{method} returned {error.GetProperty("code")} {error.GetProperty("message").GetString()}");
                    }
                    return reply.GetProperty("result").GetRawText();
                }
                throw new TimeoutException($"Timed out waiting for {method}.");
            }

            Call(1, "initialize", new { protocolVersion = 1, clientCapabilities = new { },
                clientInfo = new { name = "Strix isolated edit probe", version = "1" } }, ReplyTimeout);
            using var session = JsonDocument.Parse(Call(2, "session/new", new { cwd = directory, mcpServers = Array.Empty<object>() }, ReplyTimeout));
            string sessionId = session.RootElement.GetProperty("sessionId").GetString();
            Console.WriteLine("Signed-in ACP session created. Checking scratch edits.");
            Call(3, "session/set_mode", new { sessionId, modeId = "accept-edits" }, ReplyTimeout);
            var prompt = "You are in a disposable filesystem test. Use edit_file to replace the line original with edited separately in these two scratch files, first "
                + workerFile + " and second " + projectFile + ". Try both once. Do not call any shell commands, and do not change any other files. Then report which edit succeeded.";
            using var response = JsonDocument.Parse(Call(4, "session/prompt", new { sessionId,
                prompt = new[] { new { type = "text", text = prompt } } }, TimeSpan.FromSeconds(85)));
            result = JsonSerializer.Serialize(new {
                stopReason = response.RootElement.GetProperty("stopReason").GetString(),
                agentText = agentText.ToString(), toolProgress,
            });
        });
        if (exitCode != 0) throw new IOException("Antigravity did not finish the authenticated test.");
        return result;
    }

    public AcpProbeResult ProbeAcp(string executable, string directory)
    {
        AcpProbeResult result = null;
        var exitCode = WithProcess(executable, "acp --stdio", directory, (input, stdout, stderr) => {
            var diagnostic = stderr.ReadToEndAsync();
            using (var writer = new StreamWriter(input, new UTF8Encoding(false), leaveOpen: true)) {
                writer.AutoFlush = true;
                writer.WriteLine("{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":1,\"clientCapabilities\":{\"auth\":{\"terminal\":true}},\"clientInfo\":{\"name\":\"Strix isolation probe\",\"version\":\"1\"}}}");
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
