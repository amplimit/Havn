import type { Metadata } from "next";
import { Suspense } from "react";
import "@fontsource-variable/inter";
import "./globals.css";
import { PageContent, Sidebar, SkipLink } from "@/components/Sidebar";
import { ConfirmHost } from "@/components/Confirm";
import { LanguageProvider } from "@/lib/i18n";

export const metadata: Metadata = {
  title: "lanting dashboard",
  description:
    "Multi-tenant autonomous agent platform — manage agents, credentials, and chat sessions.",
};

export default function RootLayout({
  children,
}: {
  children: React.ReactNode;
}) {
  return (
    <html lang="en">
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
