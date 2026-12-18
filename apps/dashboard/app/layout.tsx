import type { Metadata, Viewport } from "next";
import { Suspense } from "react";
import "@fontsource-variable/inter";
import "./globals.css";
import { PageContent, Sidebar, SkipLink } from "@/components/Sidebar";
import { ConfirmHost } from "@/components/Confirm";
import { LanguageProvider } from "@/lib/i18n";

export const metadata: Metadata = {
  title: "Lanting",
  description:
    "Multi-tenant autonomous agent platform — manage agents, credentials, and chat sessions.",
};

// The canvas takes the system's theme before the stylesheet arrives.
export const viewport: Viewport = { colorScheme: "light dark" };

// The theme the user chose (lib/theme.ts), set before the first paint, so a
// page never shows the other one first. Without a choice the CSS follows the
// system's.
const THEME_SCRIPT = `(function(){var t=null;try{t=localStorage.getItem("lanting.theme")}catch(e){}if(t==="light"||t==="dark")document.documentElement.dataset.theme=t})()`;

export default function RootLayout({
  children,
}: {
  children: React.ReactNode;
}) {
  return (
    // The script sets data-theme on <html> before React sees it.
    <html lang="en" suppressHydrationWarning>
      <head>
        <script dangerouslySetInnerHTML={{ __html: THEME_SCRIPT }} />
      </head>
      <body>
        {/* Pages read their agent or team from the address (`?id=`), which
            a static page only knows in the browser; the language too. */}
        <Suspense>
          <LanguageProvider>
            <SkipLink />
            <div className="flex min-h-screen flex-col md:flex-row">
              <Sidebar />
              <main id="main" tabIndex={-1} className="min-w-0 flex-1 overflow-x-clip focus:outline-none">
                <PageContent>{children}</PageContent>
              </main>
            </div>
            <ConfirmHost />
          </LanguageProvider>
        </Suspense>
      </body>
    </html>
  );
}
