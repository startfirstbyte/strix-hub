import { Component, type ReactNode } from "react";
import { reportUiError } from "../../lib/uiErrors";

/**
 * Show a recovery screen instead of a blank window when rendering fails. It uses no app state.
 *
 * Errors caught here do not reach the window `error` event, so each one is reported once.
 */
export default class ErrorBoundary extends Component<{ children: ReactNode }, { failed: boolean }> {
  state = { failed: false };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  componentDidCatch(error: unknown) {
    reportUiError(error);
  }

  render() {
    if (!this.state.failed) return this.props.children;
    return (
      <div className="crash" role="alert">
        <h1>Something went wrong</h1>
        <p className="muted">Strix could not display this screen. Reload to try again.</p>
        <button type="button" className="pri" onClick={() => window.location.reload()}>Reload</button>
      </div>
    );
  }
}
