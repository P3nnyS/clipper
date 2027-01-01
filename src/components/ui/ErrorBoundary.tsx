import { Component, type ErrorInfo, type ReactNode } from "react";
import { AlertTriangle, Check, Copy, RotateCcw } from "lucide-react";

interface ErrorBoundaryProps {
  children: ReactNode;
}

interface ErrorBoundaryState {
  hasError: boolean;
  message: string;
  stack: string;
  copied: boolean;
}

export class ErrorBoundary extends Component<ErrorBoundaryProps, ErrorBoundaryState> {
  state: ErrorBoundaryState = {
    hasError: false,
    message: "",
    stack: "",
    copied: false,
  };

  static getDerivedStateFromError(error: Error): Partial<ErrorBoundaryState> {
    return {
      hasError: true,
      message: error?.message || "Unexpected rendering error",
      stack: error?.stack || "",
    };
  }

  componentDidCatch(error: Error, info: ErrorInfo): void {
    const detail = [error?.message, error?.stack, info?.componentStack]
      .filter(Boolean)
      .join("\n\n");
    this.setState({ stack: detail });
    console.error("[Clipper ErrorBoundary]", error, info);
  }

  private handleCopy = async () => {
    const payload = [
      "Clipper UI Error",
      this.state.message,
      this.state.stack,
    ]
      .filter(Boolean)
      .join("\n\n");
    try {
      await navigator.clipboard.writeText(payload);
      this.setState({ copied: true });
      window.setTimeout(() => this.setState({ copied: false }), 2000);
    } catch {
      // Clipboard API may be unavailable in restricted contexts.
    }
  };

  private handleReload = () => {
    window.location.reload();
  };

  render(): ReactNode {
    if (!this.state.hasError) {
      return this.props.children;
    }

    return (
      <div className="flex h-full min-h-screen w-full items-center justify-center bg-[#0b0d12] p-6 text-[#e9edf5]">
        <div className="w-full max-w-lg space-y-4 rounded-2xl border border-[#2a3140] bg-[#131720] p-6 shadow-2xl">
          <div className="flex items-start gap-3">
            <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl border border-[#ff4557]/35 bg-[#ff4557]/12 text-[#ff7b88]">
              <AlertTriangle className="h-5 w-5" />
            </div>
            <div className="min-w-0 flex-1">
              <h1 className="text-base font-semibold tracking-tight text-white">
                Clipper encountered an unexpected error
              </h1>
              <p className="mt-1 text-xs leading-relaxed text-[#9ca6b8]">
                Your background recorder is separate from the interface. Copy the details below or
                reload the window to continue.
              </p>
            </div>
          </div>

          <div className="max-h-48 overflow-auto rounded-xl border border-[#232936] bg-[#0b0d12] p-3 font-mono text-[11px] leading-relaxed text-[#ff9aa4]">
            <p className="font-semibold">{this.state.message}</p>
            {this.state.stack && (
              <pre className="mt-2 whitespace-pre-wrap break-words text-[10px] text-[#8d97a9]">
                {this.state.stack}
              </pre>
            )}
          </div>

          <div className="flex flex-wrap items-center justify-end gap-2">
            <button
              type="button"
              onClick={() => void this.handleCopy()}
              className="inline-flex h-9 items-center gap-1.5 rounded-lg border border-[#2d3546] bg-[#1a202c] px-3.5 text-xs font-medium text-[#e9edf5] transition-colors hover:bg-[#232a39]"
            >
              {this.state.copied ? (
                <>
                  <Check className="h-3.5 w-3.5 text-emerald-400" />
                  Copied
                </>
              ) : (
                <>
                  <Copy className="h-3.5 w-3.5" />
                  Copy Error Details
                </>
              )}
            </button>
            <button
              type="button"
              onClick={this.handleReload}
              className="inline-flex h-9 items-center gap-1.5 rounded-lg bg-[#f5a623] px-4 text-xs font-semibold text-[#141008] transition-colors hover:bg-[#ffb940]"
            >
              <RotateCcw className="h-3.5 w-3.5" />
              Reload
            </button>
          </div>
        </div>
      </div>
    );
  }
}
