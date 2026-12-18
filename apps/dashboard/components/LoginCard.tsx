"use client";

import { useId } from "react";
import { Lockup } from "@/components/Sidebar";

/** What someone is, beside their name. */
export const PILL: React.CSSProperties = {
  background: "var(--color-neutral-tint)",
  color: "var(--color-body)",
};

/** The page of someone who did not sign in yet: one card, and no sidebar. */
export function LoginCard({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <div className="flex min-h-screen items-center justify-center px-4 py-12">
      <section
        className="card w-full max-w-sm px-6 py-8"
        style={{ backgroundColor: "var(--color-surface-raised)" }}
        aria-labelledby="login-title"
      >
        <p className="mb-6 flex items-center">
          <Lockup height={28} />
        </p>
        <h1 id="login-title" className="display-h3 mb-4">
          {title}
        </h1>
        {children}
      </section>
    </div>
  );
}

/** A text or password field with its label. */
export function LoginField({
  label,
  value,
  onChange,
  type = "text",
  autoComplete,
  hint,
  autoFocus,
  readOnly,
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  type?: "text" | "password";
  autoComplete: "username" | "current-password" | "new-password" | "off";
  hint?: string;
  autoFocus?: boolean;
  readOnly?: boolean;
}) {
  const id = useId();
  return (
    <div className="grid gap-1 text-sm">
      <label htmlFor={id} style={{ color: "var(--color-label)" }}>
        {label}
      </label>
      <input
        id={id}
        type={type}
        className="input"
        value={value}
        onChange={(e) => onChange(e.target.value)}
        autoComplete={autoComplete}
        autoCapitalize="none"
        autoCorrect="off"
        spellCheck={false}
        autoFocus={autoFocus}
        readOnly={readOnly}
        aria-describedby={hint ? `${id}-hint` : undefined}
        required
      />
      {hint && (
        <p id={`${id}-hint`} className="text-xs" style={{ color: "var(--color-body)" }}>
          {hint}
        </p>
      )}
    </div>
  );
}

/** What went wrong, read out when it comes. */
export function LoginError({ children }: { children: React.ReactNode }) {
  return (
    <p role="alert" className="text-sm wrap-anywhere empty:hidden" style={{ color: "var(--color-danger)" }}>
      {children}
    </p>
  );
}
