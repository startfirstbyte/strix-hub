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

public sealed partial class AntigravityWorker
{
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

}
