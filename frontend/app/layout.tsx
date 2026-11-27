import type { Metadata } from "next";
import "./globals.css";

export const metadata: Metadata = {
  title: "Atilla Arama",
  description:
    "Mini web arama motoru: dogal dil sorgusu, gercek web crawler, dusuk disk kullanimli search index.",
};

export default function RootLayout({ children }: LayoutProps<"/">) {
  return (
    <html lang="tr" className="h-full antialiased">
      <body className="min-h-full flex flex-col bg-white text-neutral-900">
        {children}
      </body>
    </html>
  );
}
