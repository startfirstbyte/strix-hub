import { useCallback, useEffect, useReducer, useRef, useState } from "react";
import type { CliInfo, LoginEvent, Provider } from "../../../lib/api";
import type { LoginTransport } from "../../../lib/login";
import { INITIAL_LOGIN, loginReducer } from "../providerLogin";

export interface LoginAttempt {
  provider: Provider;
  session: number;
  prompt: { submitted: string | null } | null;
}

export function useProviderLogin(
  options: LoginTransport & {
    onProviderRefreshed?: (cli: CliInfo) => void;
    onCheckClis?: (refresh: boolean) => Promise<unknown>;
  },
) {
  // Captured once: a new object on a later render must not cancel the running sign-in.
  const [transport] = useState(() => options);
  const [cliActionError, setCliActionError] = useState<string | null>(null);
  const [activeProvider, setActiveProvider] = useState<Provider | null>(null);
  const [login, dispatch] = useReducer(loginReducer, INITIAL_LOGIN);
  // Show optimistic "Signed in" only while waiting for the post-login probe; then follow real logged_in.
  const [postLoginCheck, setPostLoginCheck] = useState<LoginAttempt | null>(null);
  const [eventsReady, setEventsReady] = useState(false);
  const [eventsError, setEventsError] = useState<string | null>(null);
  const [showTerminal, setShowTerminal] = useState(false);
  const [codeInput, setCodeInput] = useState("");
  const [termInput, setTermInput] = useState("");

  const logRef = useRef<HTMLPreElement | null>(null);
  const activeAttempt = useRef<LoginAttempt | null>(null);
  const pendingCancel = useRef<Promise<void> | null>(null);
  const lastSessionRef = useRef(0);
  const cliCheckSeqRef = useRef(0);

  const checkClis = useCallback(
    (refresh: boolean) => {
      cliCheckSeqRef.current += 1;
      setCliActionError(null);
      void transport.onCheckClis?.(refresh).catch(() => {
        // The catalog query exposes refresh errors.
      });
    },
    [transport],
  );

  const refreshOne = useCallback(
    (attempt: LoginAttempt) => {
      const { provider } = attempt;
      const seq = ++cliCheckSeqRef.current;
      setCliActionError(null);
      transport
        .refreshProvider(provider)
        .then((c) => {
          if (cliCheckSeqRef.current !== seq) return;
          transport.onProviderRefreshed?.(c);
        })
        .catch((e) => {
          if (cliCheckSeqRef.current !== seq) return;
          setCliActionError(String(e));
        })
        .finally(() => setPostLoginCheck((current) => (current === attempt ? null : current)));
    },
    [transport],
  );

  const launchBrowser = useCallback(
    (url: string) => {
      const attempt = activeAttempt.current;
      const session = lastSessionRef.current;
      void transport.openBrowser(url).catch((e) => {
        if (activeAttempt.current !== attempt || lastSessionRef.current !== session) return;
        dispatch({ type: "notice", message: `Could not open browser: ${String(e)}` });
      });
    },
    [transport],
  );

  useEffect(() => () => {
    cliCheckSeqRef.current += 1;
  }, []);

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;

    void transport
      .listenLoginEvents((ev: LoginEvent) => {
        const attempt = activeAttempt.current;
        if (!active || !attempt || ev.session !== attempt.session || ev.provider !== attempt.provider) return;
        if (ev.kind === "output") {
          dispatch({ type: "output", text: ev.text });
        } else if (ev.kind === "url") {
          dispatch({ type: "url", url: ev.url });
          launchBrowser(ev.url);
        } else if (ev.kind === "needs_code") {
          const submitted = attempt.prompt?.submitted;
          if (submitted) setCodeInput((current) => (current.trim() === submitted ? "" : current));
          attempt.prompt = { submitted: null };
          dispatch({ type: "needs_code", optional: ev.optional });
        } else if (ev.kind === "needs_input") {
          attempt.prompt = null;
          setShowTerminal(true);
          dispatch({ type: "needs_input" });
        } else if (ev.kind === "done") {
          activeAttempt.current = null;
          dispatch({
            type: "done",
            success: ev.success,
            message: ev.success ? "Signed in successfully." : (ev.message ?? "Sign-in failed."),
          });
          if (ev.success) setPostLoginCheck(attempt);
          refreshOne(attempt);
        }
      })
      .then((stop) => {
        if (!active) {
          stop();
          return;
        }
        unlisten = stop;
        setEventsReady(true);
      })
      .catch((error) => {
        if (active) setEventsError(String(error));
      });

    return () => {
      active = false;
      unlisten?.();
      const attempt = activeAttempt.current;
      activeAttempt.current = null;
      // Unmounting: nothing is left to show a failed cancel to, and the CLI login times out on its own.
      if (attempt) void transport.cancelLogin(attempt.provider).catch(() => {});
    };
  }, [launchBrowser, refreshOne, transport]);

  useEffect(() => {
    if (showTerminal && logRef.current) {
      logRef.current.scrollTop = logRef.current.scrollHeight;
    }
  }, [login.logs, showTerminal]);

  const startSignIn = useCallback(
    (provider: Provider) => {
      if (!eventsReady || activeAttempt.current) return;
      setActiveProvider(provider);
      setShowTerminal(false);
      setCodeInput("");
      setTermInput("");
      dispatch({ type: "start" });
      const session = Math.max(Date.now(), lastSessionRef.current + 1);
      lastSessionRef.current = session;
      const attempt: LoginAttempt = { provider, session, prompt: null };
      activeAttempt.current = attempt;
      void (async () => {
        // The Tauri cancel command targets a provider, so finish it before starting again.
        await pendingCancel.current;
        if (activeAttempt.current === attempt) await transport.startLogin(provider, session);
      })().catch((e) => {
        if (activeAttempt.current !== attempt) return;
        activeAttempt.current = null;
        dispatch({ type: "done", success: false, message: String(e) });
      });
    },
    [eventsReady, transport],
  );

  const cancelSignIn = useCallback(() => {
    const attempt = activeAttempt.current;
    if (!attempt) return;
    activeAttempt.current = null;
    setCodeInput("");
    dispatch({ type: "cancel" });
    // A failed cancel is harmless: the sign-in state is already reset above and the CLI login times out on its own.
    const cancel = transport.cancelLogin(attempt.provider).catch(() => {});
    pendingCancel.current = cancel;
    void cancel.then(() => {
      if (pendingCancel.current === cancel) pendingCancel.current = null;
      if (lastSessionRef.current === attempt.session) checkClis(false);
    });
  }, [checkClis, transport]);

  const submitCode = useCallback(
    (e: React.FormEvent) => {
      e.preventDefault();
      const trimmed = codeInput.trim();
      const attempt = activeAttempt.current;
      const prompt = attempt?.prompt;
      if (!attempt || !prompt || prompt.submitted !== null || !trimmed || login.phase.kind !== "code") return;
      // eslint-disable-next-line react-hooks/immutability -- `prompt` is mutable attempt state held in a ref, not rendered.
      prompt.submitted = trimmed;
      const isCurrent = () => activeAttempt.current === attempt && attempt.prompt === prompt;
      dispatch({ type: "submit" });
      void transport
        .sendLoginInput(attempt.provider, trimmed + "\r")
        .then(() => {
          if (isCurrent()) setCodeInput("");
        })
        .catch((err) => {
          if (!isCurrent()) return;
          prompt.submitted = null;
          dispatch({ type: "submit_failed", message: String(err) });
        });
    },
    [codeInput, login.phase.kind, transport],
  );

  const sendInput = useCallback(
    (text: string) => {
      const attempt = activeAttempt.current;
      if (!attempt) return;
      void transport.sendLoginInput(attempt.provider, text).catch((e) => {
        if (activeAttempt.current === attempt) dispatch({ type: "notice", message: String(e) });
      });
    },
    [transport],
  );

  const submitInput = useCallback(
    (e: React.FormEvent) => {
      e.preventDefault();
      sendInput(termInput + "\r");
      setTermInput("");
    },
    [sendInput, termInput],
  );

  const dismissLogin = useCallback(() => {
    dispatch({ type: "dismiss" });
    setActiveProvider(null);
    setShowTerminal(false);
  }, []);

  const reportNotice = useCallback((message: string) => {
    dispatch({ type: "notice", message });
  }, []);

  return {
    login,
    activeProvider,
    postLoginCheck,
    eventsReady,
    eventsError,
    showTerminal,
    setShowTerminal,
    codeInput,
    setCodeInput,
    termInput,
    setTermInput,
    logRef,
    cliActionError,
    setCliActionError,
    checkClis,
    launchBrowser,
    startSignIn,
    cancelSignIn,
    submitCode,
    sendInput,
    submitInput,
    dismissLogin,
    reportNotice,
  };
}
