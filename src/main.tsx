import "@/i18n";
import "@/styles/fonts.css";
import "@/styles/globals.css";
import "flag-icons/css/flag-icons.min.css";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import Page from "@/app/page";
import { ClientProviders } from "@/components/client-providers";
import { ErrorBoundary } from "@/components/error-boundary";

const root = document.getElementById("root");
if (!root) throw new Error("index.html has no #root element");

// The WebView's own menu (Back, Reload, Print) means nothing in the app. Keep
// it only where it edits text or copies a selection; the app's own context
// menus call preventDefault themselves.
document.addEventListener("contextmenu", (event) => {
  const target = event.target as HTMLElement | null;
  const editable = target?.closest(
    "input, textarea, [contenteditable=''], [contenteditable='true']",
  );
  const selected = (window.getSelection()?.toString() ?? "").length > 0;
  if (!editable && !selected) event.preventDefault();
});

// The outer boundary catches a failure of the providers themselves; the inner
// one keeps a page error inside the themed, translated shell.
createRoot(root).render(
  <StrictMode>
    <ErrorBoundary fill>
      <ClientProviders>
        <ErrorBoundary fill>
          <Page />
        </ErrorBoundary>
      </ClientProviders>
    </ErrorBoundary>
  </StrictMode>,
);
