import { listen } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import { hub, type CliInfo, type LoginEvent, type Provider } from "./api";

export interface LoginTransport {
  startLogin: (provider: Provider, session: number) => Promise<void>;
  cancelLogin: (provider: Provider) => Promise<void>;
  sendLoginInput: (provider: Provider, text: string) => Promise<void>;
  refreshProvider: (provider: Provider) => Promise<CliInfo>;
  listenLoginEvents: (onEvent: (event: LoginEvent) => void) => Promise<() => void>;
  openBrowser: (url: string) => Promise<void>;
}

export const defaultLoginTransport: LoginTransport = {
  startLogin: (provider, session) => hub.startLogin(provider, session),
  cancelLogin: (provider) => hub.cancelLogin(provider),
  sendLoginInput: (provider, text) => hub.sendLoginInput(provider, text),
  refreshProvider: (provider) => hub.refreshProvider(provider),
  listenLoginEvents: (onEvent) => listen<LoginEvent>("login-event", (event) => onEvent(event.payload)),
  openBrowser: (url) => openUrl(url),
};
