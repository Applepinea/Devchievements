import { Component, type ErrorInfo, type ReactNode } from "react";
import { t } from "../i18n";
import { uiError } from "../main";

interface Props {
  children: ReactNode;
}

interface State {
  failed: boolean;
}

/**
 * Keeps one broken page from taking the whole window with it.
 *
 * React unmounts the entire tree when a render throws, so without a boundary a single
 * bad value leaves a blank window. The shell keys this by page id, which is what clears
 * the failure when the user moves to another page.
 */
export default class ErrorBoundary extends Component<Props, State> {
  override state: State = { failed: false };

  static getDerivedStateFromError(): State {
    return { failed: true };
  }

  override componentDidCatch(error: unknown, info: ErrorInfo) {
    const detail = error instanceof Error ? (error.stack ?? error.message) : String(error);
    uiError(`UI CRASH ${detail}${info.componentStack ?? ""}`);
  }

  override render() {
    if (!this.state.failed) return this.props.children;
    return (
      <div role="alert">
        <h2>{t("This page could not be shown")}</h2>
        <p className="muted">
          {t("Your records are not affected. Try again, or open another page.")}
        </p>
        <button onClick={() => this.setState({ failed: false })}>{t("Try again")}</button>
      </div>
    );
  }
}
